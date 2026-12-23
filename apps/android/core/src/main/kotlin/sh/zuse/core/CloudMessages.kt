package sh.zuse.core

import java.net.ConnectException
import java.net.NoRouteToHostException
import java.net.UnknownHostException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.serialization.json.*

/**
 * The message contract (crates/protocol/src/messages.rs), held to the same fixtures by
 * CloudMessageTests (crates/protocol/fixtures/messages). Every set of strings here can grow: an
 * unknown held reason reads as waiting, an unknown state as sent.
 */
object CloudMessages {
    const val RECORD_VERSION = 1L
    const val SETTINGS_VERSION = 1L

    enum class Intent(val raw: String) {
        Run("run"),
        Queue("queue"),
        JoinTurn("join-turn"),
    }

    /** What a person can do with a message that exists. */
    sealed interface Verb {
        data object Retry : Verb

        data object Dismiss : Verb

        data object Remove : Verb

        data object SendNow : Verb

        data object JoinTurn : Verb

        data class Edit(val input: JsonObject) : Verb

        data class Move(val index: Int) : Verb
    }

    /** What a message carries. Without [settings] it runs on the chat's own. */
    fun input(text: String, files: List<String> = emptyList(), settings: JsonElement? = null): JsonObject =
        obj(
            "text" to text.json(),
            "attachments" to JsonArray(emptyList()),
            "fileRefs" to JsonArray(emptyList()),
            "skillRefs" to JsonArray(emptyList()),
            "annotations" to JsonArray(emptyList()),
            "asGoal" to false.json(),
            "computerFiles" to files.takeIf { it.isNotEmpty() }?.let { all -> JsonArray(all.map { it.json() }) },
            "runSelection" to settings?.let(::selection),
        )

    /** A chat's config as a message names it: the server refuses what isn't a setting. */
    private fun selection(config: JsonElement): JsonObject? {
        if (config.text("harness") == null || config.text("model").isNullOrEmpty()) return null
        return obj(
            "harness" to config.field("harness"),
            "model" to config.field("model"),
            "modelOptions" to (config.field("modelOptions") as? JsonObject ?: obj()),
            "sandbox" to AccessLevel.sandbox(config.text("sandbox") ?: AccessLevel.ASK).json(),
            "plan" to config.flag("plan").json(),
            "reasoning" to config.text("reasoning")?.json(),
            "payer" to (config.field("payer") as? JsonObject),
        )
    }

    /** The one request a message is sent as. */
    fun request(sessionId: String, messageId: String, input: JsonObject, intent: Intent): JsonObject =
        obj(
            "commandId" to messageId.json(),
            "sessionId" to sessionId.json(),
            "wake" to "explicit-resume".json(),
            "action" to
                obj(
                    "type" to "queue".json(),
                    "queueId" to messageId.json(),
                    "messageId" to messageId.json(),
                    "input" to input,
                    "holdForTurnEnd" to (intent == Intent.Queue).json(),
                    "joinTurn" to if (intent == Intent.JoinTurn) true.json() else null,
                ),
        )

    /**
     * The one request an act is sent as. [commandId] is minted once per tap and kept while the
     * request is sent again.
     */
    fun act(verb: Verb, on: MessageRecord, commandId: String): JsonObject {
        val message = obj("messageId" to on.messageId.json())
        val row = obj("queueId" to (on.queueId ?: on.messageId).json(), "revision" to on.revision.json())
        val (type, fields) =
            when (verb) {
                Verb.Retry -> "retry" to message
                Verb.Dismiss -> "dismiss" to message
                Verb.Remove -> "delete" to row
                is Verb.Edit -> "edit" to row.setting("input", verb.input)
                is Verb.Move -> "move" to row.setting("toIndex", verb.index.json())
                Verb.SendNow -> "send-now" to row
                Verb.JoinTurn -> "steer-now" to row.setting("explicit", true.json())
            }
        val wakes = verb == Verb.Retry || verb == Verb.SendNow
        return obj(
            "commandId" to commandId.json(),
            "sessionId" to on.sessionId.json(),
            "wake" to (if (wakes) "explicit-resume" else "preserve-sleep").json(),
            "action" to fields.setting("type", type.json()),
        )
    }

    /** What changed between two configs of a chat, naming only that. */
    fun pick(before: JsonElement, after: JsonElement): JsonObject {
        val keys = listOf("harness", "model", "reasoning", "modelOptions")
        val chosen = if (keys.any { before.field(it) != after.field(it) }) selection(after) else null
        // Who pays stays as it is for as long as the model does.
        val sameModel = listOf("harness", "model").all { before.field(it) == after.field(it) }
        val model =
            chosen?.let { all -> JsonObject(all.filterKeys { it in keys || (it == "payer" && sameModel) }) }
        return obj(
            "model" to model,
            "access" to
                after.text("sandbox")?.takeIf { before.field("sandbox") != after.field("sandbox") }?.json(),
            "plan" to after.flag("plan").takeIf { it != before.flag("plan") }?.json(),
        )
    }
}

/** One message, from the moment the server accepted it. The server is its only writer. */
data class MessageRecord(
    val messageId: String,
    val sessionId: String,
    val state: State,
    val heldReason: String?,
    val outcomeCode: String?,
    /** It ended failed or interrupted, and nobody has retried or dismissed it. */
    val noticeOpen: Boolean,
    val canRetry: Boolean,
    val revision: Long,
    val position: Long?,
    val queueId: String?,
    val acceptedAt: Long,
    val text: String,
    val files: Int,
) {
    enum class State(val raw: String) {
        Accepted("accepted"),
        Held("held"),
        Delivered("delivered"),
        Started("started"),
        Finished("finished"),
        Failed("failed"),
        Cancelled("cancelled"),
        Interrupted("interrupted"),
        Other(""),
    }

    /** What an accepted message waits for. None of it is ever a refusal. */
    enum class Wait {
        /** Its computer: nothing to show but the thinking indicator. */
        Computer,
        /** The turn before it. */
        Turn,
        Person,
    }

    val wait: Wait?
        get() =
            when (state) {
                State.Accepted -> Wait.Computer
                State.Held ->
                    when (heldReason) {
                        "computer-asleep",
                        "computer-waking",
                        "computer-updating",
                        "agent-updating",
                        "computer-restarting",
                        "computer-recreating",
                        "computer-starting",
                        "moving-to-another-computer" -> Wait.Computer
                        "computer-needs-attention",
                        "plan-or-credits-needed",
                        "sender-access-changed" -> Wait.Person
                        else -> Wait.Turn
                    }
                else -> null
            }

    /** Sent, and on its way into the transcript. */
    val onItsWay: Boolean
        get() = wait == Wait.Computer || state == State.Delivered || state == State.Started

    /** What to say when it waits for a person. */
    val waitText: String?
        get() =
            when (heldReason) {
                "computer-needs-attention" -> "This computer needs attention"
                "plan-or-credits-needed" -> "Needs a paid plan or credits"
                "sender-access-changed" -> "The sender’s access to this chat changed"
                else -> null
            }

    /** Why it ended, in the words of crates/protocol/src/failure_class.rs. */
    val endText: String
        get() =
            when (outcomeCode) {
                "model_capacity" -> "Model at capacity"
                "cli_model_unsupported" -> "Model needs a newer Codex"
                "auth_failed" -> "Agent sign-in failed"
                "harness_crash" -> "Agent stopped unexpectedly"
                "runtime_lost" -> "Computer lost this turn"
                "network" -> "Agent couldn’t reach its provider"
                "timeout" -> "Agent timed out"
                "stalled" -> "Agent stopped responding"
                "not_started" -> "Agent didn’t start"
                else -> if (state == State.Failed) "This message failed" else "This message was interrupted"
            }

    companion object {
        fun parse(value: JsonElement): MessageRecord? {
            val input = value.field("input")
            return MessageRecord(
                messageId = value.text("messageId") ?: return null,
                sessionId = value.text("sessionId").orEmpty(),
                state = State.entries.firstOrNull { it.raw == value.text("state") } ?: State.Other,
                heldReason = value.text("heldReason"),
                outcomeCode = value.text("outcomeCode"),
                noticeOpen = value.flag("noticeOpen"),
                canRetry = value.flag("canRetry"),
                revision = value.long("revision") ?: 0,
                position = value.long("position"),
                queueId = value.text("queueId"),
                acceptedAt = value.long("acceptedAt") ?: 0,
                text = MessageQueue.written(input.text("text").orEmpty()),
                files = input.array("attachments").size + input.array("computerFiles").size,
            )
        }
    }
}

/** What a chat runs with, shared by everyone in it. A view with a lower revision is stale. */
data class CloudSettings(
    val settings: JsonObject?,
    val revision: Long,
    /** What nobody can change here: `access` for an Intern. */
    val fixed: List<String>,
) {
    companion object {
        fun parse(value: JsonElement): CloudSettings? =
            value.long("revision")?.let { revision ->
                CloudSettings(
                    value.field("settings") as? JsonObject,
                    revision,
                    value.array("fixed").mapNotNull { (it as? JsonPrimitive)?.contentOrNull },
                )
            }
    }
}

/**
 * What one read of a cloud chat says of its messages and settings. Each part is there only when the
 * server names it in this very read: either can be turned off at any time.
 */
data class CloudConversation(
    /** Null when the server keeps no message records. */
    val records: List<MessageRecord>?,
    val settings: CloudSettings?,
    val settingsKept: Boolean,
) {
    /** This read, with settings no older than those already known. */
    fun after(earlier: CloudConversation?): CloudConversation = earlier?.settings?.let(::with) ?: this

    fun with(view: CloudSettings): CloudConversation =
        if (settingsKept && view.revision > (settings?.revision ?: -1)) copy(settings = view) else this

    fun has(messageId: String): Boolean = records?.any { it.messageId == messageId } == true

    /** This read with a message the server has just accepted, until the next read has it. */
    fun accepted(message: PendingMessage): CloudConversation {
        if (records == null || records.any { it.messageId == message.messageId }) return this
        val added =
            MessageRecord(
                message.messageId,
                message.sessionId,
                if (message.followUp) MessageRecord.State.Held else MessageRecord.State.Accepted,
                if (message.followUp) "turn-running" else null,
                outcomeCode = null,
                noticeOpen = false,
                canRetry = false,
                revision = 0,
                position = null,
                queueId = message.messageId,
                acceptedAt = System.currentTimeMillis(),
                text = message.text,
                files = message.attachments.size,
            )
        return copy(records = records + added)
    }

    /** The messages waiting for the turn before them, or for a person. */
    val queue: MessageQueue
        get() {
            val waiting =
                records
                    .orEmpty()
                    .filter { it.state == MessageRecord.State.Held && it.wait != MessageRecord.Wait.Computer }
                    .sortedWith(compareBy({ it.position ?: Long.MAX_VALUE }, { it.acceptedAt }))
            return MessageQueue(
                waiting.map {
                    MessageQueue.Row(
                        it.queueId ?: it.messageId,
                        it.messageId,
                        it.text,
                        it.files,
                        it.heldReason == "being-edited",
                        it.revision,
                        it.waitText,
                    )
                },
                waiting.any { it.heldReason == "paused-by-person" },
            )
        }

    /** The newest message that ended without anybody having dealt with it. */
    val notice: MessageRecord?
        get() = records?.filter { it.noticeOpen }?.maxByOrNull { it.acceptedAt }

    companion object {
        fun parse(page: JsonElement): CloudConversation {
            val settingsKept =
                (page.long("conversationSettingsVersion") ?: 0) >= CloudMessages.SETTINGS_VERSION
            return CloudConversation(
                if ((page.long("messageRecordVersion") ?: 0) >= CloudMessages.RECORD_VERSION)
                    page.array("messages").mapNotNull(MessageRecord::parse)
                else null,
                if (settingsKept) CloudSettings.parse(page.field("conversationSettings")) else null,
                settingsKept,
            )
        }
    }
}

/** How a request to the cloud ended when it wasn't answered with a success. */
sealed class CloudSendFailure(message: String) : ClientException(message) {
    /** Final: nothing was admitted. */
    class Refused(reason: String) : CloudSendFailure(reason)

    /** It may or may not have been admitted; the same request is safe. */
    class NoAnswer : CloudSendFailure("Couldn’t reach the cloud. Try again.")

    /** This device has no connection, so the request never left it. */
    class Offline : CloudSendFailure("You’re offline.")

    companion object {
        fun of(error: Throwable): CloudSendFailure =
            when (error) {
                is CloudSendFailure -> error
                is HttpRequestFailure -> {
                    val final = error.status in 400..499 && error.status !in listOf(401, 408, 429)
                    // A new computer's chat may not be registered yet.
                    val later = error.serverCode == "cloud_task_session_not_registered"
                    if (final && !later) Refused(error.message ?: "The message was not sent.") else NoAnswer()
                }
                is UnknownHostException, is NoRouteToHostException, is ConnectException -> Offline()
                else -> NoAnswer()
            }
    }
}

/**
 * This message for a cloud that keeps message records. [settings] is what the chat shows; null runs
 * it on the chat's own.
 */
fun PendingMessage.cloudRequest(settings: JsonElement?): JsonObject {
    val files = files()
    return CloudMessages.request(
        sessionId,
        messageId,
        CloudMessages.input(
            if (text.isBlank() && files.isNotEmpty()) "Please review the attached files." else text,
            files,
            settings,
        ),
        if (followUp) CloudMessages.Intent.Queue else CloudMessages.Intent.Run,
    )
}

/**
 * Sends one request until the cloud answers it, for as long as a message gets (the numbers of
 * crates/protocol/src/message_budget.rs). Throws a [CloudSendFailure]. [arrived] says that the cloud
 * turned out to have it already, which is an answer too.
 */
suspend fun CloudClient.deliver(
    workspaceId: String,
    body: JsonObject,
    attempts: Int = 12,
    wait: suspend (Long) -> Unit = { delay(it) },
    arrived: () -> Boolean = { false },
) {
    var attempt = 1
    while (true) {
        try {
            return submitTaskCommand(workspaceId, body)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            val failure = CloudSendFailure.of(error)
            if (failure !is CloudSendFailure.NoAnswer || attempt >= attempts) throw failure
            wait(minOf(500L shl minOf(attempt - 1, 4), 5_000L))
            if (arrived()) return
            attempt++
        }
    }
}

/** Changes what a chat runs with, for everyone in it. It never wakes the computer. */
suspend fun CloudClient.pickSettings(workspaceId: String, sessionId: String, pick: JsonObject): CloudSettings? =
    CloudSettings.parse(
        request(
            "/v1/cloud/workspaces/${CloudClient.encodeSegment(workspaceId)}/conversations/${CloudClient.encodeSegment(sessionId)}/settings",
            "POST",
            pick,
        )
    )
