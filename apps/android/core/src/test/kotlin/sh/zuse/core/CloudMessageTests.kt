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

    private val settings =
        obj("harness" to "claude-code".json(), "model" to "opus".json(), "sandbox" to "workspace-write".json(), "title" to "x".json())

    @Test
    fun `a message is one request with what it runs on`() {
        val body =
            json(CloudMessages.submit("m1", CloudMessages.content("Fix the build", listOf("/up/a.png")), settings, CloudMessages.Intent.Queue))
        assertEquals("m1", body.text("messageId"))
        assertEquals("queue", body.text("intent"))
        val content = body.field("content")
        assertEquals("Fix the build", content.text("text"))
        assertEquals(listOf("/up/a.png"), content.array("computerFiles").map { it.jsonPrimitive.content })
        for (key in listOf("attachments", "fileRefs", "skillRefs", "annotations")) assertEquals(JsonArray(emptyList()), content.field(key), key)
        assertEquals(false.json(), content.field("asGoal"))
        assertEquals("opus", body.field("settings").text("model"))
        // Only what is a setting is sent.
        assertEquals(JsonNull, body.field("settings").field("title"))
        val bare = json(CloudMessages.submit("m1", CloudMessages.content("", listOf("/up/a.png")), null, CloudMessages.Intent.Run))
        assertFalse("settings" in bare.jsonObject)
        assertEquals("Please review the attached files.", bare.field("content").text("text"))
        assertEquals("join-turn", CloudMessages.Intent.JoinTurn.raw)
    }

    @Test
    fun `an act names its verb, and the revision it saw only where that matters`() {
        assertEquals(json("""{"verb":{"type":"cancel"}}"""), json(CloudMessages.act(CloudMessages.Verb.Cancel, 4)))
        for ((name, verb) in mapOf("retry" to CloudMessages.Verb.Retry, "dismiss" to CloudMessages.Verb.Dismiss, "send-now" to CloudMessages.Verb.SendNow, "join-turn" to CloudMessages.Verb.JoinTurn))
            assertEquals(json("""{"verb":{"type":"$name"}}"""), json(CloudMessages.act(verb)), name)
        assertEquals(json("""{"verb":{"type":"move","toIndex":0},"revision":4}"""), json(CloudMessages.act(CloudMessages.Verb.Move(0), 4)))
        val edit = json(CloudMessages.act(CloudMessages.Verb.Edit(CloudMessages.content("New")), 4))
        assertEquals("New", edit.field("verb").field("content").text("text"))
        assertEquals(4L, edit.long("revision"))
    }

    @Test
    fun `the three routes of a conversation`() {
        assertEquals("/v1/cloud/workspaces/w%201/conversations/s/messages", CloudMessages.path("w 1", "s"))
        assertEquals("/v1/cloud/workspaces/w/conversations/s/messages/m%2F1/act", CloudMessages.actPath("w", "s", "m/1"))
        assertEquals("/v1/cloud/workspaces/w/conversations/s/messages?limit=200", CloudMessages.readPath("w", "s"))
        assertEquals(
            "/v1/cloud/workspaces/w/conversations/s/messages?since=7&ids=a,b&limit=200",
            CloudMessages.readPath("w", "s", 7, listOf("a", "b")),
        )
    }

    @Test
    fun `only a receipt or a refusal is an answer`() {
        val receipt = assertNotNull(CloudMessages.receipt(200, """{"messageId":"m","state":"held","heldReason":"computer-asleep","attempt":1,"revision":3}"""))
        assertEquals(MessageRecord.State.Held, receipt.state)
        assertEquals("computer-asleep", receipt.heldReason)
        val refusal = assertNotNull(CloudMessages.refusal(402, """{"reason":"plan-or-credits-needed","code":"workspace_plan_required"}"""))
        assertEquals("Needs a paid plan or credits", refusal.words)
        // Everything else is no answer: the same bytes go again.
        for ((status, body) in listOf(500 to "{}", 404 to "Not Found", 404 to "{}", 401 to """{"error":"x"}""", 200 to "<html>", 200 to "", 200 to """{"state":"accepted"}""", 200 to """{"messageId":"m"}""", 402 to """{"reason":"invalid"}""", 402 to """{"code":"x"}""", 200 to """{"reason":"invalid","code":"x"}""", 500 to """{"reason":"invalid","code":"x"}""")) {
            assertNull(CloudMessages.receipt(status, body), "$status $body")
            assertNull(CloudMessages.refusal(status, body), "$status $body")
        }
    }

    @Test
    fun `unknown strings and missing fields never crash`() {
        val receipt = assertNotNull(CloudMessages.receipt(200, """{"messageId":"m","state":"teleporting","heldReason":"solar-flare","mood":"calm"}"""))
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
