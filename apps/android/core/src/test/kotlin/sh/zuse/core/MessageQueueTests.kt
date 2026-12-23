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
    fun `stopping a cloud chat never wakes its computer`() {
        val request = CloudTaskCommands.request("stop-1", "s1", CanonicalWorkspace.interruptCommand)
        assertEquals("preserve-sleep", request.text("wake"))
        assertEquals("message:stop-1", request.field("action").text("messageId"))
        assertEquals("submit", request.field("action").text("type"))
        assertEquals("interrupt", request.field("action").field("payload").text("kind"))
    }
}
