package sh.zuse.core

import kotlin.test.*
import kotlinx.serialization.json.*

class MessageQueueTests {
    private val run =
        obj(
            "kind" to "run".json(),
            "messageId" to "m1".json(),
            "request" to
                obj(
                    "prompt" to ("Then the docs" + MessageQueue.ATTACHMENT_NOTE + "- /uploads/a.png").json(),
                    "attachments" to JsonArray(listOf("/uploads/a.png".json())),
                    "harness" to "claude-code".json(),
                    "cwd" to "/repo".json(),
                    "model" to "opus".json(),
                    "reasoning" to JsonNull,
                    "modelOptions" to obj(),
                    "sandbox" to "workspace-write".json(),
                ),
        )

    @Test
    fun `a computer's queue shows what was written`() {
        val queue =
            MessageQueue.parse(
                obj(
                    "paused" to true.json(),
                    "items" to
                        JsonArray(
                            listOf(
                                obj("id" to "a".json(), "text" to "First".json(), "attachments" to JsonArray(emptyList())),
                                obj(
                                    "id" to "b".json(),
                                    "text" to run.field("request").field("prompt"),
                                    "attachments" to JsonArray(listOf("/uploads/a.png".json())),
                                    "deliveryGate" to obj("kind" to "editing".json()),
                                ),
                            )
                        ),
                )
            )
        assertTrue(queue.paused)
        assertEquals(listOf("First", "Then the docs"), queue.rows.map { it.text })
        assertEquals(listOf("a", "b"), queue.rows.map { it.messageId })
        assertEquals(listOf(0, 1), queue.rows.map { it.files })
        assertEquals(listOf(false, true), queue.rows.map { it.editing })
        // Files can't go into a running turn, and a message being rewritten waits.
        assertEquals(QueueAction.Steer, QueueAction.promotion(queue.rows[0], running = true))
        assertEquals(QueueAction.Send, QueueAction.promotion(queue.rows[0], running = false))
        assertNull(QueueAction.promotion(queue.rows[1], running = false))
        assertNull(QueueAction.promotion(queue.rows[1].copy(editing = false), running = true))
    }

    @Test
    fun `a cloud follow-up waits with its run's choices`() {
        val request = CloudTaskCommands.queue("send-m1", "s1", run)
        assertEquals("send-m1", request.text("commandId"))
        val action = request.field("action")
        assertEquals("queue", action.text("type"))
        assertEquals("m1", action.text("queueId"))
        assertEquals("m1", action.text("messageId"))
        assertTrue(action.flag("holdForTurnEnd"))
        assertEquals(run.field("request").field("attachments"), action.field("input").field("computerFiles"))
        assertEquals(
            obj(
                "harness" to "claude-code".json(),
                "model" to "opus".json(),
                "reasoning" to JsonNull,
                "modelOptions" to obj(),
                "sandbox" to "workspace-write".json(),
            ),
            action.field("input").field("runSelection"),
        )
    }

    @Test
    fun `a cloud queue change names the version it saw`() {
        val row =
            MessageQueue.parse(
                    obj(
                        "items" to
                            JsonArray(
                                listOf(
                                    obj(
                                        "id" to "q".json(),
                                        "messageId" to "m".json(),
                                        "revision" to 3.json(),
                                        "text" to "Later".json(),
                                        "editing" to JsonNull,
                                    )
                                )
                            )
                    )
                )
                .rows
                .single()
        assertEquals("m", row.messageId)
        assertFalse(row.editing)
        val steer = CloudTaskCommands.act(QueueAction.Steer, row, "c", "s")
        assertEquals("steer-now", steer.field("action").text("type"))
        assertEquals(3L, steer.field("action").long("revision"))
        assertEquals("preserve-sleep", steer.text("wake"))
        assertEquals("delete", CloudTaskCommands.act(QueueAction.Remove, row, "c", "s").field("action").text("type"))
        assertEquals("explicit-resume", CloudTaskCommands.act(QueueAction.Send, row, "c", "s").text("wake"))
    }

    @Test
    fun `cloud runs are sent as task-relative server-admitted submits`() {
        val command =
            run.setting(
                "request",
                run.field("request")
                    .setting("plan", false.json())
                    .setting("resume", "harness-session-on-another-computer".json()),
            )
        val request = CloudTaskCommands.request("send-m1", "s1", command)
        assertEquals("send-m1", request.text("commandId"))
        assertEquals("s1", request.text("sessionId"))
        assertEquals("explicit-resume", request.text("wake"))
        val action = request.field("action")
        assertEquals("submit", action.text("type"))
        assertEquals("m1", action.text("messageId"))
        val sent = action.field("payload").field("request")
        assertEquals(".", sent.text("cwd"))
        assertEquals(JsonNull, sent.field("resume"))
        assertEquals(JsonNull, sent.field("plan"))
        val planned = run.setting("request", run.field("request").setting("plan", true.json()))
        assertEquals(
            true.json(),
            CloudTaskCommands.request("c", "s1", planned).field("action").field("payload").field("request").field("plan"),
        )
    }

    @Test
    fun `stopping a cloud chat never wakes its computer`() {
        val request = CloudTaskCommands.request("stop-1", "s1", CanonicalWorkspace.interruptCommand)
        assertEquals("preserve-sleep", request.text("wake"))
        assertEquals("message:stop-1", request.field("action").text("messageId"))
        assertEquals("interrupt", request.field("action").field("payload").text("kind"))
        assertTrue(CloudTaskCommands.requiresAdmission(RpcRequestFailure(CloudTaskCommands.ADMISSION_REQUIRED, "no")))
        assertTrue(CloudTaskCommands.requiresAdmission(ClientException("refused: cloud_server_command_admission_required")))
        assertFalse(CloudTaskCommands.requiresAdmission(ClientException("other")))
    }
}
