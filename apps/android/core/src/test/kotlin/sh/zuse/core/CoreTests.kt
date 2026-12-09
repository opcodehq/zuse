package sh.zuse.core

import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import kotlin.test.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.take
import kotlinx.coroutines.flow.toList
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.mockwebserver.*

class CoreTests {
    private fun frame(kind: String, vararg fields: Pair<String, JsonElement?>) =
        obj("kind" to kind.json(), "sessionId" to "s".json(), *fields)

    private fun message(id: String, text: String = id) =
        Message(id, "s", "assistant", obj("_tag" to "text".json(), "text" to text.json()))

    private fun snapshot(messages: List<Message> = emptyList()) =
        frame(
            "snapshot",
            "throughVersion" to 4.json(),
            "cursor" to obj("epoch" to "a".json()),
            "projection" to obj("messages" to WireJson.encodeToJsonElement(messages)),
        )

    @Test
    fun `gaps restart epochs and cross session frames fail closed`() {
        val transcript = Transcript()
        transcript.apply(snapshot(), "s")
        assertFails { transcript.apply(frame("event", "streamVersion" to 6.json()), "s") }
        assertFails {
            transcript.apply(
                frame(
                    "synchronized",
                    "throughVersion" to 4.json(),
                    "cursor" to obj("epoch" to "b".json()),
                ),
                "s",
            )
        }
        assertFails { transcript.apply(snapshot(), "other") }
        transcript.apply(frame("event", "streamVersion" to 4.json()), "s")
        assertEquals(4, transcript.version)
    }

    @Test
    fun `cleartext permits local and tailscale but rejects public and credentials`() {
        listOf(
                "ws://192.168.1.5:8080/rpc",
                "ws://100.64.0.2/rpc",
                "ws://mac.tail123.ts.net/rpc",
                "ws://[fd7a:115c:a1e0::1]/rpc",
            )
            .forEach { Endpoint.validate(it) }
        listOf(
                "ws://example.com/rpc",
                "ws://100.128.1.1/rpc",
                "wss://user:password@example.com/rpc",
                "file:///tmp/token",
                "wss://example.com/rpc#secret",
            )
            .forEach { assertFails(it) { Endpoint.validate(it) } }
        val pairing = Endpoint.pairing("http://192.168.1.4:8080/#pair=one-time-code")
        assertEquals("ws://192.168.1.4:8080/rpc", pairing.websocket)
        assertEquals("one-time-code", pairing.code)
        assertFails { Endpoint.pairing("https://example.com/#pair=") }
        assertFails { Endpoint.pairing("https://user:password@example.com/#pair=code") }
        assertEquals(
            "wss://example.com/rpc",
            Endpoint.pairing("zuse:///connect/pair?pairingUrl=wss%3A%2F%2Fexample.com#token=code")
                .websocket,
        )
    }

}

class CloudSecretTests {
    @Test
    fun `cloud credentials are RSA OAEP SHA256 sealed with SHA256 MGF1`() {
        val pair =
            java.security.KeyPairGenerator.getInstance("RSA")
                .apply { initialize(2048) }
                .generateKeyPair()
        val public = pair.public as java.security.interfaces.RSAPublicKey
        val encode = java.util.Base64.getUrlEncoder().withoutPadding()
        val jwk =
            obj(
                "kty" to "RSA".json(),
                "n" to
                    encode
                        .encodeToString(
                            public.modulus
                                .toByteArray()
                                .dropWhile { it == 0.toByte() }
                                .toByteArray()
                        )
                        .json(),
                "e" to encode.encodeToString(public.publicExponent.toByteArray()).json(),
            )
        val sealed = CloudSecret.seal("private-api-key", jwk.toString())
        assertFalse(sealed.contains("private-api-key"))
        val cipher = javax.crypto.Cipher.getInstance("RSA/ECB/OAEPPadding")
        cipher.init(
            javax.crypto.Cipher.DECRYPT_MODE,
            pair.private,
            javax.crypto.spec.OAEPParameterSpec(
                "SHA-256",
                "MGF1",
                java.security.spec.MGF1ParameterSpec.SHA256,
                javax.crypto.spec.PSource.PSpecified.DEFAULT,
            ),
        )
        assertEquals(
            "private-api-key",
            cipher.doFinal(java.util.Base64.getUrlDecoder().decode(sealed)).toString(Charsets.UTF_8),
        )
        assertFails { CloudSecret.seal("secret", obj("kty" to "EC".json()).toString()) }
    }
}

class MarkdownBlockTests {
}

class UiTreeTests {
}

class RpcCancellationTests {
}

class ArchiveMetadataTests {
    @Test
    fun `legacy history and pending work remain recoverable while metadata becomes small`() {
        val messages =
            (0 until 10_000).map {
                Message(
                    "m$it",
                    "s",
                    "assistant",
                    obj("_tag" to "assistant".json(), "text" to "Cached history $it".json()),
                )
            }
        val pending = PendingMessage("command", "message", "s", "Keep this draft")
        val legacy =
            obj(
                "messages" to WireJson.encodeToJsonElement(messages),
                "draft" to "Unsent text".json(),
                "pending" to WireJson.encodeToJsonElement(listOf(pending)),
            )
        val decoded = decodeSessionMetadata(legacy.toString())
        assertEquals(10_000, decoded.legacyMessages!!.size)
        assertEquals("Unsent text", decoded.metadata.draft)
        assertEquals(listOf(pending), decoded.metadata.pending)
        val updated =
            decoded.metadata.copy(
                draft = "Changed",
                uiDrafts = mapOf("visual" to mapOf("name" to "Native".json())),
            )
        val encoded = WireJson.encodeToJsonElement(updated)
        assertEquals(JsonNull, encoded.field("messages"))
        assertTrue(encoded.toString().length < 1000)
        assertEquals("Native", encoded.field("uiDrafts").field("visual").text("name"))
        assertFails { decodeSessionMetadata("{\"messages\":\"damaged\"}") }
    }
}

class InputRevisionTests {
    @Test
    fun `late saves cannot resurrect submitted drafts or erase independent form edits`() {
        val initial =
            SessionMetadata(
                draftRevision = 1,
                formRevision = 1,
                draft = "Submit me",
                uiDrafts = mapOf("f" to mapOf("name" to "First".json())),
            )
        val sent = initial.withInputs(SessionInputs(2, "", 1, initial.uiDrafts))
        val editedForm =
            sent.withInputs(
                SessionInputs(2, "Submit me", 2, mapOf("f" to mapOf("name" to "Changed".json())))
            )
        assertEquals("", editedForm.draft)
        assertEquals("Changed", (editedForm.uiDrafts["f"]?.get("name") as JsonPrimitive).content)
        val newer = editedForm.withInputs(SessionInputs(3, "Next prompt", 2, editedForm.uiDrafts))
        assertEquals("Next prompt", newer.withInputs(SessionInputs(2, "Old", 1, emptyMap())).draft)
        val responded = newer.copy(responses = mapOf("f" to "command"))
        assertFalse(
            responded
                .withInputs(SessionInputs(3, "", 3, editedForm.uiDrafts))
                .uiDrafts
                .containsKey("f")
        )
        val legacy = decodeSessionMetadata("{\"inputRevision\":17,\"draft\":\"Keep me\"}").metadata
        assertEquals(17L, legacy.draftRevision)
        assertEquals(17L, legacy.formRevision)
    }
}
