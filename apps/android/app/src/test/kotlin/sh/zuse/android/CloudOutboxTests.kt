package sh.zuse.android

import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import java.io.InputStream
import java.io.OutputStream
import java.security.*
import java.security.cert.Certificate
import java.security.spec.AlgorithmParameterSpec
import java.util.*
import java.util.concurrent.CopyOnWriteArrayList
import javax.crypto.KeyGenerator
import javax.crypto.KeyGeneratorSpi
import javax.crypto.SecretKey
import kotlinx.coroutines.*
import kotlinx.serialization.json.*
import okhttp3.mockwebserver.*
import org.junit.*
import org.junit.Assert.*
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import sh.zuse.core.*

/**
 * What the open cloud chat does with messages this phone still holds, against a cloud API on this
 * device; needs `-PdeploymentProfile=staging`. Its computer is asleep throughout.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class CloudOutboxTests {
    private val app
        get() = ApplicationProvider.getApplicationContext<ZuseApplication>()

    private val server = MockWebServer()
    private val sent = CopyOnWriteArrayList<JsonObject>()
    @Volatile private var records = "[]"
    /** Whether the cloud takes messages; otherwise it is out of order. */
    @Volatile private var takes = true
    @Volatile private var reads = true

    private fun record(id: String, state: String, more: String = "") =
        """{"messageId":"$id","sessionId":"s","state":"$state","queueId":"$id","revision":4,"acceptedAt":1,"input":{"text":"$id"}$more}"""

    private val api =
        object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                val path = request.requestUrl!!.encodedPath
                if (path.endsWith("/task-history") && reads)
                    return MockResponse()
                        .setBody("""{"source":"admission","queuePaused":false,"messageRecordVersion":1,"messages":$records}""")
                if (path.endsWith("/task-commands") || path.endsWith("/commands")) {
                    val body = WireJson.parseToJsonElement(request.body.readUtf8()) as JsonObject
                    sent += body
                    if (!takes) return MockResponse().setResponseCode(503).setBody("{}")
                    return MockResponse().setBody("""{"durablyAdmitted":true,"commandId":${body["commandId"]}}""")
                }
                return MockResponse().setResponseCode(404).setBody("{}")
            }
        }

    private val chat = CloudChat("w", "p", "c", "s", title = "Chat", repositoryDisplayName = "acme/web", state = "paused", runtimeState = "paused")
    private val key = "${BuildConfig.API_URL}|user_test|personal|workspace:w|s"
    private lateinit var model: WorkspaceViewModel

    @Before
    fun signIn(): Unit = runBlocking {
        if (Security.getProvider("AndroidKeyStore") == null) Security.addProvider(MemoryKeys())
        server.dispatcher = api
        server.start(28700)
        val claims = """{"sub":"user_test","email":"ada@zuse.invalid","exp":4102444800}""".toByteArray().base64Url()
        app.vault.write("account", """{"access_token":"e30.$claims.test","refresh_token":"test","user":{"first_name":"Sam"}}""")
        AIConsent.allowed = true
    }

    @After fun stop() = server.shutdown()

    private fun until(what: String, condition: () -> Boolean) {
        repeat(1_500) {
            shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(50))
            if (condition()) return
            Thread.sleep(4)
        }
        fail("$what; error=${model.error}, pending=${model.pending.toList()}, sent=$sent")
    }

    /** The vault's lock may wait for something on the main thread, so that keeps going meanwhile. */
    private fun <T> vault(read: suspend Vault.() -> T): T {
        val answer = CoroutineScope(Dispatchers.IO).async { app.vault.read() }
        while (!answer.isCompleted) {
            shadowOf(Looper.getMainLooper()).idle()
            Thread.sleep(1)
        }
        return runBlocking { answer.await() }
    }

    private fun saved() = vault { readMetadata(key).pending }

    private fun open(vararg pending: PendingMessage) {
        vault { updateMetadata(key) { it.copy(pending = pending.toList()) } }
        model = WorkspaceViewModel(app)
        until("signs in") { model.signedIn }
        model.openCloud(chat)
        until("opens") { model.inputsReady && model.cloudTakesMessages }
        // The lists of this cloud answer nothing, which isn't what is tested.
        model.error = null
    }

    private fun message(id: String) = PendingMessage("p-$id", id, "s", id)

    private fun attempted(id: String) = message(id).let { it.copy(attempted = true, request = it.cloudRequest(null)) }

    @Test
    fun aMessageTheServerHasLeavesTheOutbox() {
        records = "[${record("m1", "held", ""","heldReason":"turn-running"""")}]"
        open(attempted("m1"))
        until("shows the queue") { model.queue.rows.map { it.id } == listOf("m1") }
        until("forgets its copy") { model.pending.isEmpty() && saved().isEmpty() }
        assertTrue(sent.isEmpty())
    }

    @Test
    fun aMessageThatNeverLandedGoesAgainByItselfAsTheSameRequest() {
        val lost = attempted("m1")
        open(lost)
        until("sends it") { sent.isNotEmpty() }
        assertEquals(listOf(lost.request), sent.toList())
        until("keeps nothing") { saved().isEmpty() }
    }

    @Test
    fun anUnansweredMessageKeepsTryingWithoutAnAlert() {
        takes = false
        open(message("m1"))
        until("gives up a round of attempts and starts another") { sent.size > 13 }
        assertEquals(1, sent.toSet().size)
<<<<<<< HEAD
        assertNull(model.error, model.error)
=======
        // Its row says so. (The lists of this cloud answer nothing, which is another matter.)
        assertNotEquals("Couldn’t reach the cloud. Try again.", model.error)
>>>>>>> swarajbachu/foundation-web-phones-submit
        records = "[${record("m1", "accepted")}]"
        until("learns that one landed") { model.pending.isEmpty() && model.recordedMessages.size == 1 }
        assertTrue(saved().isEmpty())
    }

    @Test
    fun removingAMessageThatLandedStopsItOnTheServer() {
        // It went out through the computer, so there is no request to repeat.
        open(message("m1").copy(attempted = true))
        records = "[${record("m1", "held", ""","heldReason":"turn-running"""")}]"
        model.removePending("p-m1")
        until("removes it there") { sent.any { it.field("action").text("type") == "delete" } }
        assertEquals("m1", sent.last().field("action").text("queueId"))
        until("and here") { saved().isEmpty() }
    }

    @Test
    fun aMessageIsKeptWhenNobodyCanSayWhetherItLanded() {
        open(message("m1").copy(attempted = true))
        reads = false
        model.removePending("p-m1")
        until("says so") { model.error?.contains("Couldn’t check") == true }
        assertEquals(1, saved().size)
    }

    @Test
    fun aMessageWithAFileTheComputerDoesNotHaveSaysSoWhileItSleeps() {
        open(message("m1").copy(attachments = listOf(obj("path" to "photo.png".json()))))
        until("says why") { model.pending.singleOrNull()?.rejected != null }
        assertFalse(model.pending.single().attempted)
        assertTrue(sent.isEmpty())
    }

    @Test
    fun switchingChatsDoesNotStopASend() {
        takes = false
        open(message("m1"))
        until("is trying") { sent.isNotEmpty() }
        model.selectSession(Session("other", "p", "Other", providerId = "", model = ""))
        takes = true
        until("sends it") { saved().isEmpty() }
        assertEquals(1, sent.toSet().size)
    }
}

/** The key store of a device, which plain Java has none of. */
class MemoryKeys : Provider("AndroidKeyStore", 1.0, "Keys in memory") {
    init {
        put("KeyStore.AndroidKeyStore", Store::class.java.name)
        put("KeyGenerator.AES", Generator::class.java.name)
    }

    class Generator : KeyGeneratorSpi() {
        override fun engineInit(random: SecureRandom?) {}

        override fun engineInit(params: AlgorithmParameterSpec?, random: SecureRandom?) {}

        override fun engineInit(size: Int, random: SecureRandom?) {}

        override fun engineGenerateKey(): SecretKey =
            KeyGenerator.getInstance("AES", Security.getProviders("KeyGenerator.AES").first { it !is MemoryKeys })
                .apply { init(256) }
                .generateKey()
                .also { keys["zuse.native.storage"] = it }
    }

    class Store : KeyStoreSpi() {
        override fun engineGetKey(alias: String, password: CharArray?): Key? = keys[alias]

        override fun engineLoad(stream: InputStream?, password: CharArray?) {}

        override fun engineLoad(param: KeyStore.LoadStoreParameter?) {}

        override fun engineGetCertificateChain(alias: String?): Array<Certificate>? = null

        override fun engineGetCertificate(alias: String?): Certificate? = null

        override fun engineGetCreationDate(alias: String?) = Date(0)

        override fun engineSetKeyEntry(alias: String, key: Key, password: CharArray?, chain: Array<out Certificate>?) {}

        override fun engineSetKeyEntry(alias: String?, key: ByteArray?, chain: Array<out Certificate>?) {}

        override fun engineSetCertificateEntry(alias: String?, cert: Certificate?) {}

        override fun engineDeleteEntry(alias: String) {
            keys.remove(alias)
        }

        override fun engineAliases(): Enumeration<String> = Collections.enumeration(keys.keys)

        override fun engineContainsAlias(alias: String) = alias in keys

        override fun engineSize() = keys.size

        override fun engineIsKeyEntry(alias: String) = alias in keys

        override fun engineIsCertificateEntry(alias: String?) = false

        override fun engineGetCertificateAlias(cert: Certificate?): String? = null

        override fun engineStore(stream: OutputStream?, password: CharArray?) {}
    }

    private companion object {
        val keys = Hashtable<String, Key>()
    }
}
