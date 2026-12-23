package sh.zuse.core

import kotlin.test.*
import kotlinx.serialization.json.*

/** The wire shapes of the three message routes (crates/protocol/src/messages.rs), all of which CloudMessages owns. */
class CloudMessageTests {
    private fun json(text: String) = WireJson.parseToJsonElement(text)

    private fun record(vararg fields: Pair<String, JsonElement?>): MessageRecord =
        assertNotNull(
            MessageRecord.parse(
                JsonObject(obj("messageId" to "m".json(), "sessionId" to "s".json(), "input" to obj("text" to "Hi".json())) + obj(*fields))
            )
        )

    private fun held(reason: String) = record("state" to "held".json(), "heldReason" to reason.json())

    /** The contract's own examples: crates/protocol/fixtures/messages, of the tag this app is built for. */
    private fun fixture(name: String): Map<String, JsonElement> {
        val directory = java.io.File(System.getenv("ZUSE_CONTRACT") ?: "../../../crates/protocol/fixtures/messages")
        return json(directory.resolve("$name.json").readText()).jsonObject.filterKeys { it != "_about" }
    }

    private val settings =
        obj(
            "harness" to "codex".json(),
            "model" to "gpt-6.3-astra".json(),
            "reasoning" to "high".json(),
            "sandbox" to "workspace-write".json(),
            "plan" to true.json(),
            // Not a setting: never sent.
            "title" to "x".json(),
        )

    @Test
    fun `every request is the contract's own example of it`() {
        val requests = fixture("requests")
        fun body(name: String) = requests.getValue(name).field("body")
        fun path(name: String) = requests.getValue(name).text("path")
        val content = CloudMessages.content("Fix the build")
        for ((name, intent) in mapOf("submit-run" to CloudMessages.Intent.Run, "submit-queue" to CloudMessages.Intent.Queue, "submit-join-turn" to CloudMessages.Intent.JoinTurn)) {
            assertEquals(body(name), json(CloudMessages.submit("message-1", content, settings, intent)), name)
            assertEquals(path(name), CloudMessages.path("ws-1", "session-1"), name)
        }
        assertEquals(body("submit-on-conversation-settings"), json(CloudMessages.submit("message-1", content, null, CloudMessages.Intent.Run)))
        // A phone's files are on the computer already: it names their paths and uploads nothing to the server.
        val files = body("submit-with-files")
        val paths = files.field("content").array("computerFiles").map { it.jsonPrimitive.content }
        val ours = json(CloudMessages.submit("message-1", CloudMessages.content("Look at this", paths), settings, CloudMessages.Intent.Run))
        assertEquals(JsonObject(files.jsonObject + ("content" to JsonObject(files.field("content").jsonObject + ("attachments" to JsonArray(emptyList()))))), ours)
        assertEquals("Please review the attached files.", CloudMessages.content("", paths).text("text"))

        val edited = CloudMessages.Verb.Edit(CloudMessages.content("Fix the build and the tests"))
        val acts =
            mapOf(
                "act-cancel" to CloudMessages.Verb.Cancel,
                "act-retry" to CloudMessages.Verb.Retry,
                "act-dismiss" to CloudMessages.Verb.Dismiss,
                "act-edit" to edited,
                "act-move" to CloudMessages.Verb.Move(0),
                "act-send-now" to CloudMessages.Verb.SendNow,
                "act-join-turn" to CloudMessages.Verb.JoinTurn,
            )
        assertEquals(requests.keys.filter { it.startsWith("act-") }.toSet(), acts.keys)
        for ((name, verb) in acts) {
            // Only an edit and a move name the revision they saw.
            assertEquals(body(name), json(CloudMessages.act(verb, 3)), name)
            assertEquals(path(name), CloudMessages.actPath("ws-1", "session-1", "message-1"), name)
        }

        assertEquals(path("read-first"), CloudMessages.readPath("ws-1", "session-1"))
        assertEquals(path("read-since"), CloudMessages.readPath("ws-1", "session-1", 41))
        assertEquals(path("read-ids")!!.substringBefore("&limit"), CloudMessages.readPath("ws-1", "session-1", ids = listOf("message-1", "message-2")))
        assertEquals("/v1/cloud/workspaces/w%201/conversations/s/messages/m%2F1/act", CloudMessages.actPath("w 1", "s", "m/1"))
    }

    @Test
    fun `only a receipt or a refusal is an answer`() {
        val replies = fixture("replies")
        assertTrue(replies.values.map { it.text("answer") }.toSet().containsAll(listOf("receipt", "refused", "none")))
        for ((name, reply) in replies) {
            val status = reply.long("status")!!.toInt()
            val body = when (val sent = reply.field("body")) { JsonNull -> ""; is JsonPrimitive -> sent.content; else -> sent.toString() }
            val receipt = CloudMessages.receipt(status, body)
            val refusal = CloudMessages.refusal(status, body)
            when (reply.text("answer")) {
                "receipt" -> {
                    assertNull(refusal, name)
                    assertEquals(reply.field("body").text("messageId"), assertNotNull(receipt, name).messageId)
                    assertEquals(reply.field("body").long("revision"), receipt.revision, name)
                    assertEquals(reply.field("body").long("attempt"), receipt.attempt, name)
                    assertEquals(reply.field("body").text("heldReason"), receipt.heldReason, name)
                    val state = reply.field("body").text("state")
                    assertEquals(if (name == "from-a-newer-server") "" else state, receipt.state.raw, name)
                }
                "refused" -> {
                    assertNull(receipt, name)
                    assertEquals(reply.field("body").text("reason"), assertNotNull(refusal, name).reason)
                }
                // Everything else is no answer: the same bytes go again.
                else -> assertTrue(receipt == null && refusal == null, name)
            }
        }
        // A receipt says all four of these, or it is none.
        for (body in listOf("""{"state":"accepted","attempt":1,"revision":1}""", """{"messageId":"m","attempt":1,"revision":1}""", """{"messageId":"m","state":"accepted","revision":1}""", """{"messageId":"m","state":"accepted","attempt":1}"""))
            assertNull(CloudMessages.receipt(200, body), body)
        for (body in listOf("""{"reason":"invalid"}""", """{"code":"x"}""")) assertNull(CloudMessages.refusal(402, body), body)
        assertNull(CloudMessages.refusal(200, """{"reason":"invalid","code":"x"}"""))
    }

    @Test
    fun `every refusal is final and says why`() {
        val words = HashSet<String>()
        for ((name, refused) in fixture("refusals")) {
            val refusal = assertNotNull(CloudMessages.refusal(refused.long("status")!!.toInt(), refused.field("body").toString()), name)
            assertEquals(refused.field("body").text("code"), refusal.code, name)
            words += refusal.words
        }
        // Each reason has its own sentence; one this app doesn't know has the general one.
        assertEquals(fixture("refusals").size, words.size)
        assertTrue("The cloud refused this message" in words)
    }

    @Test
    fun `every read of the records is taken in as the contract writes it`() {
        var known = CloudConversation()
        for ((name, sent) in fixture("records")) {
            val page = CloudRecords.parse(sent)
            assertEquals(sent.long("revision"), page.revision, name)
            assertEquals(sent.flag("more"), page.more, name)
            assertEquals(sent.field("settings").long("revision"), page.settings?.revision, name)
            assertEquals(sent.field("settings").field("settings").takeIf { it != JsonNull }, page.settings?.settings, name)
            assertEquals(sent.array("records").size, page.records.size, name)
            for ((wire, record) in sent.array("records").zip(page.records)) {
                assertEquals(wire.text("messageId"), record.messageId, name)
                assertEquals(wire.text("state"), record.state.raw, name)
                assertEquals(wire.text("heldReason"), record.heldReason, name)
                assertEquals(wire.text("outcomeCode"), record.outcomeCode, name)
                assertEquals(wire.long("position"), record.position, name)
                assertEquals(wire.long("revision"), record.revision, name)
                assertEquals(wire.field("input").text("text"), record.text, name)
                assertEquals(wire.flag("noticeOpen") to wire.flag("canRetry"), record.noticeOpen to record.canRetry, name)
            }
            if (name == "first" || name == "since") known = known.merged(page)
        }
        // What the first read and the one since it leave to show: nothing finished or cancelled that nobody has to deal with.
        assertEquals(46L, known.revision)
        assertEquals(listOf("access"), known.settings?.fixed)
        assertTrue(known.records.none { !it.noticeOpen && it.state in listOf(MessageRecord.State.Finished, MessageRecord.State.Cancelled) })
        assertEquals("interrupted", known.notice?.messageId)
    }

    @Test
    fun `a message's reference is the one every log names it by`() {
        // crates/message-trace/fixtures/references.json
        val references =
            mapOf(
                "m-1" to "MHGV8WPB",
                "turn:workspace_52ded5c0a5b14eae8e68ac1033280f7f" to "D9Y341TC",
                "cloud-slack-922af2ed5629cc0d7f102c808e1b84cdcca2474e23d1b2cd8f5d83392ac94bb0-message" to "0BTFXFBJ",
                "0193e2a4-7b1c-7d3e-9f00-5a6b7c8d9e0f" to "S1WYFADV",
                "" to "WERC8GMR",
                "héllo ✓" to "ASBWVVWA",
            )
        for ((id, reference) in references) assertEquals(reference, CloudMessages.reference(id), id)
        val refused = OutboxRow("m-1", "w", "s", "{}", "Hi", refusal = OutboxRow.Refusal("file-missing", "cloud_asset_not_found"))
        assertEquals("cloud_asset_not_found · Reference: MHGV8WPB", refused.detail)
        assertEquals("Reference: MHGV8WPB", refused.copy(refusal = null).detail)
    }

    @Test
    fun `unknown strings and missing fields never crash`() {
        val receipt = assertNotNull(CloudMessages.receipt(200, """{"messageId":"m","state":"teleporting","heldReason":"solar-flare","mood":"calm","attempt":2,"revision":9}"""))
        assertEquals(MessageRecord.State.Other, receipt.state)
        assertEquals("The cloud refused this message", assertNotNull(CloudMessages.refusal(418, """{"reason":"mercury-retrograde","code":"x"}""")).words)
        val bare = assertNotNull(MessageRecord.parse(json("""{"messageId":"m"}""")))
        assertEquals(MessageRecord.State.Other, bare.state)
        assertFalse(bare.onItsWay)
        assertEquals("", bare.text)
        assertNull(MessageRecord.parse(json("""{"state":"accepted"}""")))
        assertEquals(MessageRecord.Wait.Turn, held("solar-flare").wait)
        val empty = CloudRecords.parse(json("{}"))
        assertTrue(empty.records.isEmpty() && !empty.more)
        assertNull(empty.revision)
        assertNull(empty.settings)
        val odd = CloudRecords.parse(json("""{"records":[{"messageId":"a","state":"new-state"},{"nothing":1},7],"revision":2,"more":true,"settings":{"fixed":["access"]}}"""))
        assertEquals(listOf("a"), odd.records.map { it.messageId })
        assertNull(odd.settings)
        assertEquals("Not sent · The cloud refused this message", OutboxRow("m", "w", "s", "{}", "Hi", refusal = OutboxRow.Refusal("new-reason", "c")).notSent)
    }

    @Test
    fun `what a message waits for decides where it shows`() {
        assertTrue(held("computer-asleep").onItsWay && held("computer-updating").onItsWay)
        assertEquals(MessageRecord.Wait.Turn, held("turn-running").wait)
        assertEquals(MessageRecord.Wait.Person, held("plan-or-credits-needed").wait)
        assertNotNull(held("plan-or-credits-needed").waitText)
        assertNull(held("turn-running").waitText)
        assertTrue(record("state" to "accepted".json()).onItsWay)
        assertFalse(record("state" to "finished".json()).onItsWay)
    }

    private fun page(text: String) = CloudRecords.parse(json(text))

    @Test
    fun `records come read by read, each changing only what it names`() {
        var known =
            CloudConversation()
                .merged(
                    page(
                        """{"records":[{"messageId":"a","state":"started","acceptedAt":1},{"messageId":"b","state":"held","heldReason":"turn-running","queueId":"q-b","acceptedAt":2},{"messageId":"old","state":"finished"}],"revision":5,"more":false,"settings":{"settings":{"model":"opus"},"revision":41,"fixed":["access"]}}"""
                    )
                )
        assertEquals(listOf("a", "b"), known.records.map { it.messageId })
        assertEquals(listOf("q-b"), known.queue.rows.map { it.id })
        assertEquals(5L, known.revision)
        assertEquals(listOf("access"), known.settings?.fixed)
        known =
            known.merged(
                page(
                    """{"records":[{"messageId":"a","state":"interrupted","noticeOpen":true,"canRetry":true,"acceptedAt":1},{"messageId":"c","state":"accepted","acceptedAt":3}],"revision":9,"settings":{"settings":{"model":"haiku"},"revision":40}}"""
                )
            )
        assertEquals(listOf("a", "b", "c"), known.records.map { it.messageId })
        assertEquals("a", known.notice?.messageId)
        assertEquals(true, known.notice?.canRetry)
        assertEquals(9L, known.revision)
        // An older view of the settings never replaces a newer one.
        assertEquals(41L, known.settings?.revision)
        known = known.merged(page("""{"records":[{"messageId":"b","state":"cancelled"},{"messageId":"a","state":"finished"}],"revision":12}"""))
        assertEquals(listOf("c"), known.records.map { it.messageId })
        assertTrue(known.queue.rows.isEmpty())
        // A read that says nothing changes nothing.
        assertEquals(known, known.merged(page("""{"records":[]}""")))
    }
}
