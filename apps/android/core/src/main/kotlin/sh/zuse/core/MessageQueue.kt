package sh.zuse.core

import kotlinx.serialization.json.*

/**
 * Messages waiting for the agent to finish its turn, as the chat's computer or the cloud keeps them.
 * Both send the first one by themselves when the turn ends.
 */
data class MessageQueue(val rows: List<Row> = emptyList(), val paused: Boolean = false) {
    data class Row(
        val id: String,
        /** The message this becomes in the chat. */
        val messageId: String,
        val text: String,
        val files: Int,
        /** Being rewritten on another device. */
        val editing: Boolean,
        /** The version a cloud change must name. */
        val revision: Long,
        /** What it needs a person for, when it does. */
        val waitText: String? = null,
        /** Its files as the composer holds them, when they can come back with its text. */
        val attachments: List<kotlinx.serialization.json.JsonElement> = emptyList(),
    )

    companion object {
        const val ATTACHMENT_NOTE = "\n\nAttached images (local files — open them to view):\n"

        /** A `WatchQueue` frame or the cloud's queue page. */
        fun parse(value: JsonElement): MessageQueue =
            MessageQueue(
                value.array("items").mapNotNull { item ->
                    val id = item.text("id") ?: return@mapNotNull null
                    Row(
                        id,
                        item.text("messageId") ?: id,
                        written(item.text("text").orEmpty()),
                        item.array("attachments").size + item.array("computerFiles").size,
                        listOf("deliveryGate", "editing").any { item.field(it) is JsonObject },
                        item.long("revision") ?: 0,
                    )
                },
                value.flag("paused"),
            )

        /** What the person wrote, without the note that tells the agent where its files are. */
        fun written(text: String): String = text.substringBefore(ATTACHMENT_NOTE)
    }
}

/** What can be done with a waiting message. */
enum class QueueAction {
    /** Into the turn that is running. */
    Steer,
    /** As the next turn, now. */
    Send,
    Remove;

    val method
        get() =
            when (this) {
                Steer -> "SteerQueuedMessageNow"
                Send -> "SendQueuedMessageNow"
                Remove -> "RemoveQueuedMessage"
            }

    companion object {
        /**
         * How a message can skip the wait: into a running turn, or as the next one when none runs.
         * Files can't go into a turn that is already running.
         */
        fun promotion(row: MessageQueue.Row, running: Boolean): QueueAction? =
            when {
                row.editing -> null
                !running -> Send
                row.files == 0 -> Steer
                else -> null
            }
    }
}

/**
 * What a cloud chat asks of its computer that isn't a message: stopping, answering, a new session.
 * The cloud API admits each durably and hands it to the computer.
 */
object CloudTaskCommands {
    /**
     * The admission request for one session command (what `QueueCommand` carries in `command`).
     * Answering or stopping never wakes a sleeping cloud computer.
     */
    fun request(commandId: String, sessionId: String, command: JsonElement): JsonObject =
        obj(
            "commandId" to commandId.json(),
            "sessionId" to sessionId.json(),
            "action" to
                obj(
                    "type" to "submit".json(),
                    "messageId" to "message:$commandId".json(),
                    "payload" to command,
                ),
            "wake" to "preserve-sleep".json(),
        )

    /** Adds a session to a cloud chat. Its computer needn't be awake. */
    fun createSession(commandId: String, sessionId: String): JsonObject =
        obj(
            "commandId" to commandId.json(),
            "sessionId" to sessionId.json(),
            "action" to obj("type" to "create-session".json(), "title" to JsonNull),
            "wake" to "preserve-sleep".json(),
        )
}

private fun encodedSegment(value: String): String =
    java.net.URLEncoder.encode(value, "UTF-8").replace("+", "%20")

/**
 * Posts one admission request. It succeeds only once the server confirms it durably admitted this
 * very command, so a lost response can be retried under the same command id.
 */
suspend fun CloudClient.submitTaskCommand(workspaceId: String, body: JsonObject) {
    // A run whose computer is still waking is queued for it instead of refused.
    val response =
        request(
            "/v1/cloud/workspaces/${encodedSegment(workspaceId)}/task-commands?queueWhileWaiting=true",
            "POST",
            body,
        )
    if (!response.flag("durablyAdmitted") || response.field("commandId") != body.field("commandId"))
        throw ClientException(
            "The cloud didn’t confirm this message. Check the chat before sending it again."
        )
}
