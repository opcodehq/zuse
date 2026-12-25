package sh.zuse.core

import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject

/**
 * One message of a cloud chat on its way to the server, saved before anything is sent. [body] is
 * the request, built once when the person sent it and sent as those very bytes until the server
 * answers. A row without a body takes back a message the server already has. With a [pick] the body
 * is finished just before it first goes out.
 */
@Serializable
data class OutboxRow(
    val messageId: String,
    val workspaceId: String,
    val sessionId: String,
    val body: String,
    val text: String,
    /** What the composer held, to give back with the text. */
    val attachments: List<JsonElement> = emptyList(),
    val createdAt: Long = 0,
    /** The organization whose workspace it was sent in; null for the personal one. */
    val organizationId: String? = null,
    /** The person took it back before the server answered: the server is asked to cancel it. */
    val cancelling: Boolean = false,
    /** With [cancelling]: the person removed it, so once cancelled it is gone, not a draft again. */
    val discard: Boolean = false,
    /** The server refused it. Its text is back in the composer; this stays to say why. */
    val refusal: Refusal? = null,
    /**
     * What the person had picked, sent before the chat's settings were known: the agent, model,
     * reasoning level or access. [body] names no settings until the chat's are read; then it names
     * them with this, and this goes. It is never sent without.
     */
    val pick: JsonObject? = null,
) {
    @Serializable data class Refusal(val reason: String, val code: String)

    val notSent: String?
        get() = refusal?.let { if (it.reason == SENT) "Already sent, so it stays in the chat" else "Not sent · ${CloudMessages.Refusal(it.reason, it.code).words}" }

    /** Why it isn't sent yet or won't be, with its code and the reference every log names it by. */
    val detail: String
        get() =
            if (refusal?.reason == SENT) "Reference: ${CloudMessages.reference(messageId)}"
            else MessageCodes.text(refusal?.let { if (it.code !in MessageCodes.texts && it.reason in MessageCodes.texts) it.reason else it.code } ?: "no-answer", messageId)

    companion object {
        /** Not a refusal of the server's: the person took it back after it had started, and it stands. */
        const val SENT = "already-sent"
    }
}

/** Where rows are kept: beside each chat's draft, so that a row and its draft change in one write. */
interface OutboxStore {
    /** Every conversation that may have rows. */
    suspend fun conversations(): Set<String>

    /** Saved before a conversation's first row is. */
    suspend fun remember(conversation: String)

    suspend fun read(conversation: String): SessionMetadata

    /** One atomic write. */
    suspend fun update(conversation: String, change: (SessionMetadata) -> SessionMetadata): SessionMetadata
}

sealed interface OutboxEvent {
    val conversation: String

    /** A conversation's rows changed. */
    data class Changed(override val conversation: String, val saved: SessionMetadata) : OutboxEvent

    /** A message is back in its chat's saved draft: refused, or cancelled. */
    data class GivenBack(override val conversation: String, val saved: SessionMetadata, val row: OutboxRow) :
        OutboxEvent

    /** The server answered for a message: its records are worth reading now. */
    data class Answered(override val conversation: String) : OutboxEvent

    /** The chat [sessionId] kept its own settings instead of those a message named, which are [sent]. */
    data class SettingsKept(override val conversation: String, val sessionId: String, val sent: JsonElement) : OutboxEvent
}

/**
 * Sends a signed-in account's cloud messages. A row is saved first; its bytes go out again and
 * again until the server answers with a receipt or a refusal; nothing else is an answer. Each
 * conversation's rows go strictly in order, in a task this owns: no chat, view or connection
 * coming or going stops it.
 */
class MessageOutbox(
    private val store: OutboxStore,
    /** One request: the reply whatever its status, or null when nothing answered. */
    private val transport: suspend (row: OutboxRow, method: String, path: String, body: String?) -> CloudAnswer?,
    context: kotlin.coroutines.CoroutineContext = Dispatchers.Default,
    private val pause: suspend (Long) -> Unit = { delay(it) },
    private val log: (String) -> Unit = {},
) {
    /** How long one attempt may take before the same bytes go again. */
    @Volatile var attemptMs = 20_000L
    /** The waits between attempts; the last one repeats. */
    @Volatile var backoffMs = listOf(500L, 1_000, 2_000, 4_000, 5_000)

    private val scope = CoroutineScope(SupervisorJob() + context)
    private val lanes = HashMap<String, Job>()
    private val wanted = HashSet<String>()
    private val changes = MutableSharedFlow<OutboxEvent>(extraBufferCapacity = 256)
    val events: SharedFlow<OutboxEvent>
        get() = changes

    /**
     * Saves [row] and sends it. [alongside] is what else that one write changes: the draft it came
     * from is cleared in it.
     */
    suspend fun send(
        conversation: String,
        row: OutboxRow,
        alongside: (SessionMetadata) -> SessionMetadata = { it.copy(draft = "", draftRevision = it.draftRevision + 1, attachments = it.attachments - row.attachments.toSet()) },
    ): SessionMetadata {
        store.remember(conversation)
        // The notice of a message refused before is answered by sending again.
        val saved = store.update(conversation) { alongside(it).let { next -> next.copy(outbox = next.outbox.filter { old -> old.refusal == null } + row) } }
        log("outbox ${row.messageId} saved")
        changes.tryEmit(OutboxEvent.Changed(conversation, saved))
        kick(conversation)
        return saved
    }

    /** Sends whatever was saved for conversations starting with [owner]; harmless to repeat. */
    suspend fun start(owner: String) {
        for (conversation in store.conversations()) {
            if (conversation.startsWith(owner)) kick(conversation)
        }
    }

    /** Ends every send where it is; what is saved goes out after the next [start]. */
    fun stop() {
        synchronized(lanes) {
            lanes.values.forEach { it.cancel() }
            lanes.clear()
            wanted.clear()
        }
    }

    /**
     * Takes a message back, on its way or the server's already: the server is asked to cancel it
     * and its answer decides. Cancelled, it is a draft again, text and files, or with [discard]
     * gone for good; which of the two is saved before asking, however often the app dies
     * meanwhile. [row] is the message as the person saw it.
     */
    suspend fun cancel(conversation: String, row: OutboxRow, discard: Boolean = false) {
        store.remember(conversation)
        val saved =
            store.update(conversation) { held ->
                if (held.outbox.any { it.messageId == row.messageId })
                    held.copy(outbox = held.outbox.map { if (it.messageId == row.messageId && it.refusal == null) it.copy(cancelling = true, discard = discard) else it })
                // The server's already, maybe since the person last looked: asked all the same, and never sent again.
                else held.copy(outbox = held.outbox + row.copy(body = "", cancelling = true, discard = discard, refusal = null))
            }
        log("outbox ${row.messageId} cancelling")
        changes.tryEmit(OutboxEvent.Changed(conversation, saved))
        kick(conversation)
    }

    /** Stops saying that a message was refused. */
    suspend fun dismiss(conversation: String, messageId: String) {
        changed(conversation) { row -> row.takeUnless { it.messageId == messageId && it.refusal != null } }
    }

    private suspend fun changed(conversation: String, change: (OutboxRow) -> OutboxRow?) {
        val saved = store.update(conversation) { it.copy(outbox = it.outbox.mapNotNull(change)) }
        changes.tryEmit(OutboxEvent.Changed(conversation, saved))
    }

    /**
     * One write: the row goes, or with [refusal] stays to say why, and its text and files are at
     * the front of the chat's draft. Nothing when the row is no longer there or already given back.
     */
    private suspend fun giveBack(conversation: String, row: OutboxRow, refusal: CloudMessages.Refusal?) {
        var given = false
        var discarded = false
        var back = row.attachments
        val saved =
            store.update(conversation) { held ->
                val kept = held.outbox.firstOrNull { it.messageId == row.messageId && it.refusal == null }
                given = kept != null
                if (kept == null) return@update held
                // Removed by the person: cancelled, it is gone, and the composer is left as it is.
                discarded = refusal == null && kept.cancelling && kept.discard
                if (discarded) return@update held.copy(outbox = held.outbox - kept)
                val typed = held.draft.trim()
                // A file the server says it no longer has is gone for good: it is not sent again.
                val gone = refusal?.missing.orEmpty()
                back = row.attachments.filterNot { (it as? JsonObject)?.get("asset")?.text("assetId") in gone }
                held.copy(
                    outbox =
                        held.outbox.mapNotNull { old ->
                            when {
                                old.messageId != row.messageId -> old
                                refusal == null -> null
                                else -> old.copy(cancelling = false, refusal = OutboxRow.Refusal(refusal.reason, refusal.code))
                            }
                        },
                    draft = if (typed.isEmpty()) row.text else if (row.text.isEmpty()) held.draft else row.text + "\n\n" + held.draft,
                    draftRevision = held.draftRevision + 1,
                    attachments = back + held.attachments.filterNot { it in back },
                )
            }
        if (!given) return
        log("outbox ${row.messageId} ${if (discarded) "removed" else "given back"} code=${refusal?.code ?: "cancelled"}")
        changes.tryEmit(if (discarded) OutboxEvent.Changed(conversation, saved) else OutboxEvent.GivenBack(conversation, saved, row.copy(attachments = back)))
    }

    private fun kick(conversation: String) {
        synchronized(lanes) {
            wanted.add(conversation)
            if (lanes[conversation] == null) lanes[conversation] = scope.launch { lane(conversation) }
        }
    }

    private suspend fun lane(conversation: String) {
        val me = currentCoroutineContext()[Job]
        try {
            while (true) {
                synchronized(lanes) {
                    // Stopped, and maybe started again since: the conversation is no longer this lane's.
                    if (lanes[conversation] !== me) return
                    wanted.remove(conversation)
                }
                try {
                    drain(conversation)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (failure: Exception) {
                    // The store failed: what is saved is tried again.
                    log("outbox lane failed code=store-failed: ${failure.message}")
                    pause(5_000)
                    synchronized(lanes) { wanted.add(conversation) }
                }
                synchronized(lanes) {
                    if (conversation !in wanted) {
                        if (lanes[conversation] === me) lanes.remove(conversation)
                        return
                    }
                }
            }
        } finally {
            // However it ended, the next message of this conversation gets a lane.
            synchronized(lanes) { if (lanes[conversation] === me) lanes.remove(conversation) }
        }
    }

    private suspend fun ask(row: OutboxRow, method: String, path: String, body: String?): CloudAnswer? =
        try {
            withTimeoutOrNull(attemptMs) { transport(row, method, path, body) }
        } catch (cancelled: CancellationException) {
            // Only a stop ends the lane; a request that was cancelled under it is one that had no answer.
            currentCoroutineContext().ensureActive()
            log("outbox ${row.messageId} unanswered code=request-cancelled")
            null
        } catch (failure: Exception) {
            log("outbox ${row.messageId} unanswered code=transport-failed: ${failure.message}")
            null
        }

    /** Sends the conversation's rows in order, each until it is answered, before the next. */
    private suspend fun drain(conversation: String) {
        var attempt = 0
        while (true) {
            // A read that doesn't have to wait wouldn't notice the stop.
            currentCoroutineContext().ensureActive()
            val row = store.read(conversation).outbox.firstOrNull { it.refusal == null } ?: return
            val trace = "message_id=${row.messageId} ref=${CloudMessages.reference(row.messageId)} attempt=${attempt + 1}"
            if (row.pick != null && !row.cancelling) {
                log("event=settings_read $trace")
                val read = ask(row, "GET", CloudMessages.readPath(row.workspaceId, row.sessionId, ids = listOf(row.messageId)), null)
                currentCoroutineContext().ensureActive()
                val saved = read?.let { CloudMessages.savedSettings(it.status, it.body) }
                val refused = read?.let { CloudMessages.refusal(it.status, it.body) }
                when {
                    saved != null -> {
                        val named = CloudMessages.naming(row.body, CloudChatChoices.with(row.pick, saved))
                        changed(conversation) { old -> if (old.messageId == row.messageId) old.copy(body = named, pick = null) else old }
                        attempt = 0
                    }
                    refused != null -> {
                        log("outbox ${row.messageId} refused code=${refused.code}")
                        giveBack(conversation, row, refused)
                        changes.tryEmit(OutboxEvent.Answered(conversation))
                        attempt = 0
                    }
                    else -> {
                        log("outbox ${row.messageId} unanswered code=no-settings status=${read?.status ?: 0}")
                        pause(backoffMs[minOf(attempt, backoffMs.lastIndex)])
                        attempt++
                    }
                }
                continue
            }
            val answer =
                if (row.cancelling) {
                    log("event=cancel_sent $trace")
                    ask(row, "POST", CloudMessages.actPath(row.workspaceId, row.sessionId, row.messageId), CloudMessages.act(CloudMessages.Verb.Cancel))
                } else {
                    log("event=submit_sent $trace")
                    ask(row, "POST", CloudMessages.path(row.workspaceId, row.sessionId), row.body)
                }
            // Stopped meanwhile: whatever came back is not this outbox's to act on any more.
            currentCoroutineContext().ensureActive()
            val receipt = answer?.let { CloudMessages.receipt(it.status, it.body) }?.takeIf { it.messageId == row.messageId }
            val refusal = answer?.let { CloudMessages.refusal(it.status, it.body) }
            when {
                receipt != null -> {
                    log("outbox ${row.messageId} receipt state=${receipt.state.raw}")
                    when {
                        receipt.state == MessageRecord.State.Cancelled -> giveBack(conversation, row, null)
                        // Taken back too late: it stands, and the row stays to say it was already sent.
                        row.cancelling ->
                            changed(conversation) { old ->
                                if (old.messageId != row.messageId || !old.cancelling) old
                                else old.copy(cancelling = false, discard = false, refusal = OutboxRow.Refusal(OutboxRow.SENT, OutboxRow.SENT))
                            }
                        // Taken back while this was on its way: the row stays, and the cancel goes next.
                        else -> {
                            changed(conversation) { old -> old.takeUnless { it.messageId == row.messageId && !it.cancelling } }
                            if (receipt.settingsKept != null)
                                changes.tryEmit(OutboxEvent.SettingsKept(conversation, row.sessionId, WireJson.parseToJsonElement(row.body).field("settings")))
                        }
                    }
                    changes.tryEmit(OutboxEvent.Answered(conversation))
                }
                // The server won't cancel it: it goes as it was sent, and what the server has stands.
                refusal != null && row.cancelling ->
                    changed(conversation) { old -> if (old.messageId != row.messageId) old else old.copy(cancelling = false).takeIf { it.body.isNotEmpty() } }
                refusal != null -> {
                    log("outbox ${row.messageId} refused code=${refusal.code}")
                    giveBack(conversation, row, refusal)
                    changes.tryEmit(OutboxEvent.Answered(conversation))
                }
                else -> {
                    log("outbox ${row.messageId} unanswered code=no-answer status=${answer?.status ?: 0}")
                    pause(backoffMs[minOf(attempt, backoffMs.lastIndex)])
                    attempt++
                    continue
                }
            }
            attempt = 0
        }
    }
}

/**
 * What the released app kept as `pending` for the cloud chat [conversation], as outbox rows: each
 * goes under the id it always had, so the server takes it once whether or not it arrived before.
 * The model options saved with a message are the ones it is sent with, its `reasoning` among them
 * as the message's reasoning level, on the chat's [settings] for all the released app never saved
 * with it; a message without any runs on the chat's own. One that
 * can't be sent as it is (its file never reached the computer) is a draft again. Null when there is
 * nothing to carry.
 */
fun SessionMetadata.carried(conversation: String, organizationId: String?, settings: JsonElement?): SessionMetadata? {
    val workspace = conversation.substringAfter("|workspace:", "").substringBefore("|")
    if (workspace.isEmpty() || pending.isEmpty()) return null
    var next = copy(pending = emptyList())
    for (item in pending) {
        val files = runCatching { item.files() }.getOrNull()
        next =
            when {
                next.outbox.any { it.messageId == item.messageId } -> next
                files == null ->
                    next.copy(
                        draft = listOf(next.draft, item.text).filter { it.isNotBlank() }.joinToString("\n\n"),
                        draftRevision = next.draftRevision + 1,
                        attachments = next.attachments + item.attachments.filterNot { it in next.attachments },
                    )
                else -> {
                    val picked = item.modelOptions.orEmpty()
                    // The released app kept the reasoning level among the options; a message names it by itself.
                    val with =
                        (settings as? JsonObject)?.takeIf { picked.isNotEmpty() }?.let {
                            val options = JsonObject((picked - "reasoning").mapValues { option -> option.value.json() })
                            JsonObject(it + ("modelOptions" to options) + listOfNotNull(picked["reasoning"]?.let { level -> "reasoning" to level.json() }))
                        }
                    val intent = if (item.followUp) CloudMessages.Intent.Queue else CloudMessages.Intent.Run
                    val body = CloudMessages.submit(item.messageId, CloudMessages.content(item.text, files), with, intent)
                    next.copy(outbox = next.outbox + OutboxRow(item.messageId, workspace, item.sessionId, body, item.text, item.attachments, organizationId = organizationId))
                }
            }
    }
    return next
}
