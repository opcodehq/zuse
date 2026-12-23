package sh.zuse.core

import java.io.File
import java.io.IOException
import java.net.UnknownHostException
import kotlin.test.*
import kotlinx.serialization.json.*

/** The files the Rust contract is held to (crates/protocol/tests/message_contract.rs), so the two can't drift. */
class CloudMessageTests {
    private fun fixture(name: String): JsonElement {
        var folder: File? = File("").absoluteFile
        while (folder != null) {
            val file = File(folder, "crates/protocol/fixtures/messages/$name.json")
            if (file.exists()) return WireJson.parseToJsonElement(file.readText())
            folder = folder.parentFile
        }
        error("No fixture $name")
    }

    private val requests = fixture("requests")
    private val page = fixture("history")
    private val input =
        CloudMessages.input("Fix the build", settings = requests.field("run").field("action").field("input").field("runSelection"))

    private fun record(vararg fields: Pair<String, JsonElement?>): MessageRecord =
        assertNotNull(
            MessageRecord.parse(
                JsonObject(obj("messageId" to "m".json(), "sessionId" to "s".json(), "input" to obj("text" to "Hi".json())) + obj(*fields))
            )
        )

    private fun held(reason: String) = record("state" to "held".json(), "heldReason" to reason.json())

    @Test
    fun `a message is one request whatever was asked for`() {
        for (intent in CloudMessages.Intent.entries)
            assertEquals(
                requests.field(intent.raw),
                CloudMessages.request("session-1", "message-1", input, intent),
                intent.raw,
            )
    }

    @Test
    fun `an act names its message as the server knows it`() {
        val waiting = assertNotNull(MessageRecord.parse(page.array("messages")[3].setting("messageId", "message-1".json())))
        val verbs =
            mapOf(
                "retry" to CloudMessages.Verb.Retry,
                "dismiss" to CloudMessages.Verb.Dismiss,
                "remove" to CloudMessages.Verb.Remove,
                "move" to CloudMessages.Verb.Move(0),
                "send-now" to CloudMessages.Verb.SendNow,
                "steer-now" to CloudMessages.Verb.JoinTurn,
                "edit" to CloudMessages.Verb.Edit(input),
            )
        for ((name, verb) in verbs)
            assertEquals(requests.field(name), CloudMessages.act(verb, waiting, "click-1"), name)
    }

    @Test
    fun `a read carries records and settings each on its own switch`() {
        val read = CloudConversation.parse(page)
        assertEquals(
            listOf("finished", "interrupted", "started", "held"),
            read.records?.map { it.state.raw },
        )
        assertEquals("interrupted", read.notice?.messageId)
        assertEquals(true, read.notice?.canRetry)
        assertEquals(listOf("queue-1"), read.queue.rows.map { it.id })
        assertEquals(41L, read.settings?.revision)
        assertEquals(listOf("access"), read.settings?.fixed)
        assertEquals<JsonElement?>(page.field("conversationSettings").field("settings"), read.settings?.settings)
        val noRecords = CloudConversation.parse(page.setting("messageRecordVersion", JsonNull))
        assertNull(noRecords.records)
        assertEquals(41L, noRecords.settings?.revision)
        val noSettings = CloudConversation.parse(page.setting("conversationSettingsVersion", JsonNull))
        assertEquals(4, noSettings.records?.size)
        assertNull(noSettings.after(read).settings)
    }

    @Test
    fun `an older view of the settings never replaces a newer one`() {
        val older = page.field("conversationSettings").setting("revision", 40.json())
        val read = CloudConversation.parse(page)
        assertEquals(41L, read.with(assertNotNull(CloudSettings.parse(older))).settings?.revision)
        assertEquals(41L, CloudConversation.parse(page.setting("conversationSettings", older)).after(read).settings?.revision)
    }

    @Test
    fun `what a message waits for decides where it shows`() {
        assertTrue(held("computer-asleep").onItsWay && held("computer-updating").onItsWay)
        assertEquals(MessageRecord.Wait.Turn, held("turn-running").wait)
        assertEquals(MessageRecord.Wait.Turn, held("solar-flare").wait)
        assertEquals(MessageRecord.Wait.Person, held("plan-or-credits-needed").wait)
        assertNotNull(held("plan-or-credits-needed").waitText)
        assertNull(held("turn-running").waitText)
        assertTrue(record("state" to "accepted".json()).onItsWay)
        assertEquals(MessageRecord.State.Other, record("state" to "teleporting".json()).state)
        assertFalse(record("state" to "finished".json()).onItsWay)
    }

    @Test
    fun `a pick names only what changed`() {
        val picks = fixture("picks")
        val before =
            obj(
                "harness" to "claude-code".json(),
                "model" to "claude-opus-5-6".json(),
                "reasoning" to "low".json(),
                "modelOptions" to obj(),
                "sandbox" to "workspace-write".json(),
                "plan" to false.json(),
                "payer" to obj("kind" to "credits".json()),
            )
        fun pick(key: String, value: JsonElement) = CloudMessages.pick(before, before.setting(key, value))
        assertEquals(picks.field("model"), pick("reasoning", "high".json()))
        assertEquals(picks.field("access"), pick("sandbox", "auto".json()))
        assertEquals(picks.field("plan"), pick("plan", true.json()))
        assertEquals(picks.field("nothing"), CloudMessages.pick(before, before))
        assertEquals(JsonNull, pick("model", "other".json()).field("model").field("payer"))
    }

    @Test
    fun `an accepted message shows until the next read has it`() {
        val read = CloudConversation.parse(page)
        val run = PendingMessage("c", "new", "s", "Now")
        assertTrue(read.accepted(run).records.orEmpty().last().onItsWay)
        assertEquals("new", read.accepted(run.copy(followUp = true)).queue.rows.last().messageId)
        assertEquals(read, read.accepted(run.copy(messageId = "waiting")))
        val old = CloudConversation.parse(page.setting("messageRecordVersion", JsonNull))
        assertEquals(old, old.accepted(run))
    }

    @Test
    fun `only a clear refusal is final`() {
        val refused = CloudSendFailure.of(HttpRequestFailure(402, "Needs a plan", "workspace_plan_required"))
        assertIs<CloudSendFailure.Refused>(refused)
        assertEquals("Needs a plan", refused.message)
        for (status in listOf(401, 408, 429, 500, 503))
            assertIs<CloudSendFailure.NoAnswer>(CloudSendFailure.of(HttpRequestFailure(status, "x")))
        assertIs<CloudSendFailure.NoAnswer>(
            CloudSendFailure.of(HttpRequestFailure(404, "x", "access-unavailable", "cloud_task_session_not_registered"))
        )
        assertIs<CloudSendFailure.NoAnswer>(CloudSendFailure.of(IOException("reset")))
        assertIs<CloudSendFailure.Offline>(CloudSendFailure.of(UnknownHostException("x")))
    }

    @Test
    fun `a pending message becomes one request and keeps it when saved`() {
        val message = PendingMessage("c", "m", "s", "", attachments = listOf(obj("path" to "/uploads/a.png".json())), followUp = true)
        val request = message.cloudRequest(null)
        val action = request.field("action")
        assertEquals("m", request.text("commandId"))
        assertTrue(action.flag("holdForTurnEnd"))
        assertEquals("Please review the attached files.", action.field("input").text("text"))
        assertEquals(1, action.field("input").array("computerFiles").size)
        assertEquals(JsonNull, action.field("input").field("runSelection"))
        val saved = WireJson.encodeToJsonElement(message.copy(request = request)).decode<PendingMessage>()
        assertEquals(request, saved.request)
    }
}
