package sh.zuse.core

import kotlinx.coroutines.delay
import kotlinx.serialization.json.*

/**
 * The message contract (crates/protocol/src/messages.rs): every wire shape of the three message
 * routes is in this object. Every set of strings here can grow: an unknown held reason reads as
 * waiting, an unknown state as sent, an unknown refusal as a refusal.
 */
object CloudMessages {
    enum class Intent(val raw: String) {
        Run("run"),
        Queue("queue"),
        JoinTurn("join-turn"),
    }

    /** What a person can do with a message that exists. */
    sealed interface Verb {
        data object Cancel : Verb

        data object Retry : Verb

        data object Dismiss : Verb

        data object SendNow : Verb

        data object JoinTurn : Verb

        data class Edit(val content: JsonObject) : Verb

        data class Move(val index: Int) : Verb
    }

    /** Where a conversation's messages are sent to and read from. */
    fun path(workspaceId: String, sessionId: String): String =
        "/v1/cloud/workspaces/${CloudClient.encodeSegment(workspaceId)}/conversations/${CloudClient.encodeSegment(sessionId)}/messages"

    fun actPath(workspaceId: String, sessionId: String, messageId: String): String =
        "${path(workspaceId, sessionId)}/${CloudClient.encodeSegment(messageId)}/act"

    fun readPath(workspaceId: String, sessionId: String, since: Long? = null, ids: List<String> = emptyList()): String {
        val query =
            listOfNotNull(
                since?.let { "since=$it" },
                ids.takeIf { it.isNotEmpty() }?.joinToString(",", "ids=") { CloudClient.encodeSegment(it) },
            )
        return path(workspaceId, sessionId) + if (query.isEmpty()) "" else "?" + query.joinToString("&")
    }

    /** What a message carries. */
    fun content(text: String, files: List<String> = emptyList(), assets: List<JsonElement> = emptyList()): JsonObject =
        obj(
            "text" to (if (text.isBlank() && (files.isNotEmpty() || assets.isNotEmpty())) "Please review the attached files." else text).json(),
            "attachments" to JsonArray(assets),
            "computerFiles" to files.takeIf { it.isNotEmpty() }?.let { JsonArray(it.map(String::json)) },
            "fileRefs" to JsonArray(emptyList()),
            "skillRefs" to JsonArray(emptyList()),
            "annotations" to JsonArray(emptyList()),
            "asGoal" to false.json(),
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

    /**
     * The bytes a message is sent as, built once when it is sent and never again. Without
     * [settings] it runs on the chat's own.
     */
    fun submit(messageId: String, content: JsonObject, settings: JsonElement?, intent: Intent): String =
        obj(
            "messageId" to messageId.json(),
            "content" to content,
            "settings" to settings?.let(::selection),
            "intent" to intent.raw.json(),
        ).toString()

    /** A message's bytes, naming [settings] as well. */
    fun naming(body: String, settings: JsonElement): String =
        JsonObject((WireJson.parseToJsonElement(body) as JsonObject) + listOfNotNull(selection(settings)?.let { "settings" to it })).toString()

    /**
     * What a chat is saved with, from a read of its records: empty for a chat that was opened empty
     * and has none yet, null when that was no answer.
     */
    fun savedSettings(status: Int, body: String): JsonObject? =
        parsed(body)?.takeIf { status == 200 }?.let { CloudSettings.parse(it.field("settings")) }?.let { it.settings ?: JsonObject(emptyMap()) }

    /** The bytes an act is sent as. Only an edit and a move name the [revision] they saw. */
    fun act(verb: Verb, revision: Long? = null): String {
        val name =
            when (verb) {
                Verb.Cancel -> "cancel"
                Verb.Retry -> "retry"
                Verb.Dismiss -> "dismiss"
                Verb.SendNow -> "send-now"
                Verb.JoinTurn -> "join-turn"
                is Verb.Edit -> "edit"
                is Verb.Move -> "move"
            }
        return obj(
            "verb" to name.json(),
            "content" to (verb as? Verb.Edit)?.content,
            "toIndex" to (verb as? Verb.Move)?.index?.json(),
            "revision" to revision?.takeIf { verb is Verb.Edit || verb is Verb.Move }?.json(),
        ).toString()
    }

    /**
     * The short name of a message in logs and support: the first 40 bits of the SHA-256 of its id,
     * as 8 characters of Crockford base32.
     */
    fun reference(messageId: String): String {
        val hash = java.security.MessageDigest.getInstance("SHA-256").digest(messageId.toByteArray())
        val bits = hash.take(5).fold(0L) { all, byte -> (all shl 8) or (byte.toLong() and 0xff) }
        return (7 downTo 0).map { "0123456789ABCDEFGHJKMNPQRSTVWXYZ"[((bits shr (it * 5)) and 31).toInt()] }.joinToString("")
    }

    /** The server has the message; [state] says where it is. */
    data class Receipt(val messageId: String, val state: MessageRecord.State, val heldReason: String?, val attempt: Long, val revision: Long, /** See [MessageRecord.settingsKept]. */ val settingsKept: String? = null)

    /** The server will never take this request. */
    data class Refusal(val reason: String, val code: String, /** Asset ids the server no longer has. */ val missing: List<String> = emptyList()) {
        val words: String
            get() =
                when (reason) {
                    "invalid" -> "This message can’t be sent"
                    "not-allowed" -> "You can’t send to this chat"
                    "conversation-unavailable" -> "This chat isn’t available"
                    "model-not-offered" -> "This model isn’t offered here"
                    "agent-not-connected" -> "Connect this agent first"
                    "file-missing" -> "An attached file is missing"
                    "plan-or-credits-needed" -> "Needs a paid plan or credits"
                    "message-changed" -> "This message changed"
                    else -> "The cloud refused this message"
                }
    }

    private fun parsed(body: String): JsonElement? = runCatching { WireJson.parseToJsonElement(body) }.getOrNull()

    /** A receipt is a 200 that names a message, its state, attempt and revision. Nothing else is one. */
    fun receipt(status: Int, body: String): Receipt? {
        val value = parsed(body)?.takeIf { status == 200 } ?: return null
        return Receipt(
            value.text("messageId") ?: return null,
            MessageRecord.State.of(value.text("state") ?: return null),
            value.text("heldReason"),
            value.long("attempt") ?: return null,
            value.long("revision") ?: return null,
            word(value, "settingsKept"),
        )
    }

    /** A field that is a word, or nothing: any other type counts as absent. */
    internal fun word(value: JsonElement, key: String): String? = (value.field(key) as? JsonPrimitive)?.takeIf { it.isString }?.content

    /** A refusal is a 4xx that says `reason` and `code`. Nothing else is one. */
    fun refusal(status: Int, body: String): Refusal? {
        val value = parsed(body)?.takeIf { status in 400..499 } ?: return null
        return Refusal(
            value.text("reason") ?: return null,
            value.text("code") ?: return null,
            value.array("missing").mapNotNull { (it as? JsonPrimitive)?.contentOrNull },
        )
    }
}

/** One reply to a request of the message routes; none at all is `null` wherever this is used. */
data class CloudAnswer(val status: Int, val body: String)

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
    /** Its files as the composer holds them: what a draft made of it again is sent with. */
    val attachments: List<JsonElement>,
    /** Who sent it, in the server's word; a word unknown here is kept as it is. */
    val origin: String? = null,
    /** The server placed it in the queue: a queue row. Otherwise it is about to run, whatever it still waits for. */
    val queued: Boolean = false,
    /**
     * Set when it ran on the chat's own settings instead of those it named: the server's word for
     * why, which can be one this app doesn't know.
     */
    val settingsKept: String? = null,
    /** Null for one no agent ever started on. */
    val startedAt: Long? = null,
) {
    val files: Int
        get() = attachments.size

    /** What its files are called; uploads are stored as `<8 hex>-name`. */
    val fileNames: List<String>
        get() = attachments.map { it.text("name").orEmpty().replace(Regex("^[0-9a-fA-F]{8}-"), "") }

    /**
     * It failed or was lost before it ran: no transcript has it, so its words are only here
     * (`MessageRecord::settled` in crates/protocol/src/messages.rs).
     */
    val endedUnrun: Boolean
        get() = (state == State.Failed || state == State.Interrupted) && startedAt == null && (text.isNotEmpty() || files > 0)

    /**
     * An Intern, its worker thread or a computer sent it by itself. Nobody wrote it, so it is no
     * queue row, and nobody is asked about it when it ends. Any other origin is shown, also one
     * this app doesn't know and none at all.
     */
    val isInternal: Boolean
        get() = origin in listOf("report", "own-thread", "self-started")

    /** What a person sees of its words: nothing of an [isInternal] one, whose text is for the agent. */
    val shownWords: String?
        get() =
            when {
                isInternal -> null
                else -> endedMessage().text.ifBlank { if (files == 1) "1 file" else "$files files" }
            }

    /** It carries files and no words of the person's. */
    val wordless: Boolean
        get() = files > 0 && (text.isBlank() || text == "Please review the attached files.")

    /** Its files, when its bubble doesn't say them. */
    val filesNote: String?
        get() = fileNames.joinToString(", ").takeIf { files > 0 && !wordless && !isInternal && it.isNotBlank() }

    /** One that never ran, as its chat shows it: what was written. */
    fun endedMessage(): Message =
        Message(
            "$messageId:t0",
            sessionId,
            "user",
            obj(
                "_tag" to "text".json(),
                "text" to (if (wordless) fileNames.joinToString(", ") else text).json(),
                "_entryId" to messageId.json(),
                "_createdAt" to JsonPrimitive(acceptedAt),
            ),
        )

    enum class State(val raw: String) {
        Accepted("accepted"),
        Held("held"),
        Delivered("delivered"),
        Started("started"),
        Finished("finished"),
        Failed("failed"),
        Cancelled("cancelled"),
        Interrupted("interrupted"),
        Other("");

        companion object {
            fun of(raw: String?): State = entries.firstOrNull { it.raw == raw } ?: Other
        }
    }

    /** Sent, and on its way into the transcript: about to run, whatever it still waits for, or running. */
    val onItsWay: Boolean
        get() = state == State.Accepted || (state == State.Held && !queued) || state == State.Delivered || state == State.Started

    /** It goes on only once a person does something, so nothing is at work on it. */
    val waitsForPerson: Boolean
        get() = state == State.Held && heldReason != null && heldReason !in MessageCodes.waiting

    /**
     * What it says while it is held: the reason, its code and reference. Every reason is said, one
     * this app has never heard of too, but those that clear by themselves and the two the queue
     * itself shows (its pause, and a rewrite on another device).
     */
    val personNotice: String?
        get() = detail.takeIf { waitsForPerson && heldReason !in listOf("being-edited", "paused-by-person") }

    /** Why it waits or ended, with its code and the reference every log names it by. */
    val detail: String
        get() = MessageCodes.text(outcomeCode ?: heldReason, messageId)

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
                "stopped" -> "Message stopped\nIt was stopped before the agent read it. Retry to send it again."
                else ->
                    MessageCodes.texts[outcomeCode]
                        ?: if (state == State.Failed) "This message failed" else "This message was interrupted"
            }

    companion object {
        fun parse(value: JsonElement): MessageRecord? {
            val input = value.field("input")
            return MessageRecord(
                messageId = value.text("messageId") ?: return null,
                sessionId = value.text("sessionId").orEmpty(),
                state = State.of(value.text("state")),
                heldReason = value.text("heldReason"),
                outcomeCode = value.text("outcomeCode"),
                noticeOpen = value.flag("noticeOpen"),
                canRetry = value.flag("canRetry"),
                revision = value.long("revision") ?: 0,
                position = value.long("position"),
                queueId = value.text("queueId"),
                acceptedAt = value.long("acceptedAt") ?: 0,
                text = MessageQueue.written(input.text("text").orEmpty()),
                attachments =
                    input.array("computerFiles").mapNotNull { (it as? JsonPrimitive)?.contentOrNull }.map { obj("path" to it.json(), "name" to it.substringAfterLast('/').json()) } +
                        input.array("attachments").map { obj("asset" to it, "name" to it.text("originalName").orEmpty().json()) },
                origin = value.text("origin"),
                queued = value.text("intent") == "queue",
                settingsKept = CloudMessages.word(value, "settingsKept"),
                startedAt = value.long("startedAt"),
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
                    // Listed apart, for apps that don't know it; here it is one of the settings.
                    (value.field("settings") as? JsonObject)?.let { settings ->
                        value.text("account")?.let { settings.settingAccount(it) as JsonObject } ?: settings
                    },
                    revision,
                    value.array("fixed").mapNotNull { (it as? JsonPrimitive)?.contentOrNull },
                )
            }
    }
}

/** One read of a conversation's records: all that changed since the revision asked from. */
data class CloudRecords(
    val records: List<MessageRecord>,
    val revision: Long?,
    /** There is more: read again from [revision]. */
    val more: Boolean,
    val settings: CloudSettings?,
    /** The conversation's queue is paused, which every read says anew. */
    val paused: Boolean = false,
) {
    companion object {
        fun parse(page: JsonElement): CloudRecords =
            CloudRecords(
                page.array("records").mapNotNull(MessageRecord::parse),
                page.long("revision"),
                page.flag("more"),
                CloudSettings.parse(page.field("settings")),
                page.field("paused") is JsonObject,
            )
    }
}

/** What the server says of a cloud chat's messages and settings, over every read of its records. */
data class CloudConversation(
    val records: List<MessageRecord> = emptyList(),
    val settings: CloudSettings? = null,
    /** Where the next read carries on from. */
    val revision: Long? = null,
    val paused: Boolean = false,
    /** Messages that are drafts again. A read that left the server before that still has them. */
    private val takenBack: Set<String> = emptySet(),
) {
    /** The server cancelled a message and its text is a draft again: it shows nowhere else. */
    fun takingBack(messageId: String): CloudConversation =
        copy(records = records.filter { it.messageId != messageId }, takenBack = takenBack + messageId)

    /** The messages that ran on the chat's own settings instead of those they named. */
    val settingsKept: Set<String> = records.filter { it.settingsKept != null }.mapTo(HashSet()) { it.messageId }

    /** This, brought up to date by a later read. A finished message with nothing left to say goes. */
    fun merged(page: CloudRecords): CloudConversation {
        val fresh = page.records.filter { it.messageId !in takenBack }
        val changed = fresh.associateBy { it.messageId }
        val known = records.mapTo(HashSet()) { it.messageId }
        val all = records.map { changed[it.messageId] ?: it } + fresh.filter { it.messageId !in known }
        return CloudConversation(
            all.filter {
                when (it.state) {
                    MessageRecord.State.Finished -> it.noticeOpen || it.settingsKept != null
                    MessageRecord.State.Cancelled -> it.noticeOpen
                    else -> true
                }
            },
            page.settings?.takeIf { it.revision >= (settings?.revision ?: -1) } ?: settings,
            page.revision ?: revision,
            // A read that names no revision said nothing at all.
            if (page.revision == null) paused else page.paused,
            takenBack,
        )
    }

    fun has(messageId: String): Boolean = records.any { it.messageId == messageId }

    /** The messages the server placed in the queue, but for [MessageRecord.isInternal] ones. One about to run has no row, whatever it waits for. */
    val queue: MessageQueue
        get() {
            val waiting =
                records
                    .filter { it.state == MessageRecord.State.Held && it.queued && !it.isInternal }
                    .sortedWith(compareBy({ it.position ?: Long.MAX_VALUE }, { it.acceptedAt }))
            return MessageQueue(
                waiting.map {
                    MessageQueue.Row(
                        it.queueId ?: it.messageId,
                        it.messageId,
                        it.text,
                        it.files,
                        // A released app rewriting it holds nobody here back: an act on it wins.
                        false,
                        it.revision,
                        it.personNotice,
                        it.attachments,
                    )
                },
                paused,
            )
        }

    /** Every message that ended without anybody having dealt with it, oldest first. */
    val notices: List<MessageRecord>
        get() = records.filter { it.noticeOpen && !it.isInternal }.sortedBy { it.acceptedAt }

    /** The messages that never ran and that [messages], the chat's transcript, doesn't have, oldest first. */
    fun endedUnrun(messages: List<Message>): List<MessageRecord> {
        val ended = records.filter { it.endedUnrun && !it.isInternal }.sortedBy { it.acceptedAt }
        if (ended.isEmpty()) return ended
        val rows = messages.flatMapTo(HashSet()) { listOf(it.id, it.content.text("_entryId")) }
        return ended.filter { it.messageId !in rows }
    }
}

/** Reads what changed of a conversation's records since [since]; all that matters of it without. */
suspend fun CloudClient.records(
    workspaceId: String,
    sessionId: String,
    since: Long? = null,
    ids: List<String> = emptyList(),
): CloudRecords {
    val reply = answer("GET", CloudMessages.readPath(workspaceId, sessionId, since, ids))
    // Only the chat itself not being there: a computer that moves is refused under the same reason.
    if (reply?.status == 404 && CloudMessages.refusal(reply.status, reply.body)?.reason == "conversation-unavailable")
        throw ConversationGone()
    if (reply?.status != 200) throw ClientException("Couldn’t reach the cloud. Try again.")
    return CloudRecords.parse(WireJson.parseToJsonElement(reply.body))
}

/**
 * Acts on a message the server has, asking again for about 20 seconds while nothing answers.
 * Throws what the server refused it with.
 */
suspend fun CloudClient.act(
    workspaceId: String,
    sessionId: String,
    messageId: String,
    verb: CloudMessages.Verb,
    revision: Long? = null,
): CloudMessages.Receipt {
    val path = CloudMessages.actPath(workspaceId, sessionId, messageId)
    val body = CloudMessages.act(verb, revision)
    val started = System.nanoTime()
    var pause = 500L
    while (true) {
        val reply = answer("POST", path, body)
        if (reply != null) {
            CloudMessages.receipt(reply.status, reply.body)?.let { return it }
            CloudMessages.refusal(reply.status, reply.body)?.let { throw MessageRefused(it) }
        }
        if ((System.nanoTime() - started) / 1_000_000 > 20_000)
            throw ClientException("Couldn’t reach the cloud. Try again.")
        delay(pause)
        pause = minOf(pause * 2, 5_000)
    }
}

/** The chat was deleted, or is no longer shared with this account. */
class ConversationGone : ClientException(MessageCodes.chatGone)

/** The server refused an act; final. */
class MessageRefused(val refusal: CloudMessages.Refusal) : ClientException(refusal.words)
