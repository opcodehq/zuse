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
 * Delivery for cloud chats whose runtime only takes server-admitted commands. Such a runtime refuses
 * a direct `QueueCommand` with `cloud_server_command_admission_required`; the same command is posted
 * to the cloud API instead, which admits it durably and hands it to the runtime.
 */
object CloudTaskCommands {
    const val ADMISSION_REQUIRED = "cloud_server_command_admission_required"

    /** True for a runtime's refusal of a direct session command. */
    fun requiresAdmission(error: Throwable): Boolean =
        (error is RpcRequestFailure && error.tag == ADMISSION_REQUIRED) ||
            error.message?.contains(ADMISSION_REQUIRED) == true

    /**
     * The admission request for one session command (what `QueueCommand` carries in `command`). A
     * run is made task-relative: a cloud run starts in its task's folder and never resumes a harness
     * session from another computer. A new message may wake a sleeping cloud computer; answering or
     * stopping never does.
     */
    fun request(commandId: String, sessionId: String, command: JsonElement): JsonObject {
        var payload = command
        val run = command.field("request")
        if (command.text("kind") == "run" && run is JsonObject) {
            var request: JsonElement = run.setting("cwd", ".".json()).setting("resume", JsonNull)
            if (!run.flag("plan")) request = JsonObject(request.jsonObject - "plan")
            payload = payload.setting("request", request)
        }
        val messageId = payload.text("messageId") ?: "message:$commandId"
        val wakes = payload.text("kind") == "run"
        return obj(
            "commandId" to commandId.json(),
            "sessionId" to sessionId.json(),
            "action" to
                obj(
                    "type" to "submit".json(),
                    "messageId" to messageId.json(),
                    "payload" to payload,
                ),
            "wake" to (if (wakes) "explicit-resume" else "preserve-sleep").json(),
        )
    }

    /** A follow-up for the cloud's queue, from the run it would have started. */
    fun queue(commandId: String, sessionId: String, run: JsonElement): JsonObject {
        val request = run.field("request")
        val message = run.field("messageId")
        return obj(
            "commandId" to commandId.json(),
            "sessionId" to sessionId.json(),
            "action" to
                obj(
                    "type" to "queue".json(),
                    "queueId" to message,
                    "messageId" to message,
                    "holdForTurnEnd" to true.json(),
                    "input" to
                        obj(
                            "text" to request.field("prompt"),
                            "computerFiles" to request.field("attachments"),
                            "runSelection" to
                                obj(
                                    "harness" to request.field("harness"),
                                    "model" to request.field("model"),
                                    "reasoning" to request.field("reasoning"),
                                    "modelOptions" to request.field("modelOptions"),
                                    "sandbox" to request.field("sandbox"),
                                ),
                        ),
                ),
            "wake" to "explicit-resume".json(),
        )
    }

    fun act(action: QueueAction, row: MessageQueue.Row, commandId: String, sessionId: String): JsonObject =
        obj(
            "commandId" to commandId.json(),
            "sessionId" to sessionId.json(),
            "action" to
                obj(
                    "type" to
                        when (action) {
                            QueueAction.Steer -> "steer-now"
                            QueueAction.Send -> "send-now"
                            QueueAction.Remove -> "delete"
                        }.json(),
                    "queueId" to row.id.json(),
                    "revision" to row.revision.json(),
                ),
            "wake" to (if (action == QueueAction.Send) "explicit-resume" else "preserve-sleep").json(),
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

suspend fun CloudClient.messageQueue(workspaceId: String, sessionId: String): MessageQueue =
    MessageQueue.parse(
        request(
            "/v1/cloud/workspaces/${encodedSegment(workspaceId)}/task-commands/queue?sessionId=${encodedSegment(sessionId)}"
        )
    )
