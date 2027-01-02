package sh.zuse.android

import androidx.compose.runtime.*
import androidx.lifecycle.viewModelScope
import java.time.Instant
import java.time.OffsetDateTime
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.*
import sh.zuse.core.*

/** What the live chat list says about an Intern conversation. */
data class InternChatInfo(
    val title: String? = null,
    val spaceId: String? = null,
    val harness: String? = null,
    val model: String? = null,
    val archived: Boolean = false,
    val lastMessagePreview: String? = null,
    /** Unix milliseconds. */
    val lastMessageAt: Long? = null,
)

/** A command whose outcome is unknown. Retrying resends this exact envelope. */
data class UnconfirmedInternCommand(val command: InternCommand, val label: String)

private data class InternRunRow(val status: InternRunStatus, val updatedAt: Long)

private fun stamp(text: String?): Long? =
    text?.let {
        runCatching { OffsetDateTime.parse(it).toInstant().toEpochMilli() }.getOrNull()
            ?: runCatching { Instant.parse(it).toEpochMilli() }.getOrNull()
    }

/**
 * Live Intern state for the open computer: `WatchInterns` plus the chat and session rows the Intern
 * screens need, and the command path that changes it.
 */
class InternStore(private val workspace: WorkspaceViewModel) {
    /** Whether the open computer hosts Interns (`interns.v1` in `ControlInfo`). */
    var available by mutableStateOf(false)
        private set

    var loaded by mutableStateOf(false)
        private set

    /** The Interns people make, without the [lead], which has its own place. */
    var interns by mutableStateOf<List<Intern>>(emptyList())
        internal set

    /** The Intern that answers the owner's own chats, once it was started. */
    var lead by mutableStateOf<Intern?>(null)
        private set

    /** Whether the open computer can run a lead. */
    var leadOffered by mutableStateOf(false)
        private set

    private val everyone: List<Intern>
        get() = listOfNotNull(lead) + interns

    var members by mutableStateOf<Set<String>>(emptySet())
        private set

    var chats by mutableStateOf<Map<String, InternChatInfo>>(emptyMap())
        private set

    private var runRows by mutableStateOf<Map<String, InternRunRow>>(emptyMap())

    /** Commands in flight, by Intern. */
    val busy = mutableStateMapOf<String, String>()
    val unconfirmed = mutableStateMapOf<String, UnconfirmedInternCommand>()

    /** The latest failure to show, by Intern. */
    val failure = mutableStateMapOf<String, String>()

    /** Whether the open computer is reachable for Intern commands right now. */
    val connected: Boolean
        get() = workspace.connected && workspace.paneClient != null

    /**
     * What the follower is keyed on: the source, whether it is connected, and the connection itself
     * by identity, so a replaced connection with the same source and state is followed again.
     */
    private val connectionKey: Any
        get() = Triple(workspace.source, workspace.connected, workspace.paneClient?.let(::ConnectionIdentity))

    private class ConnectionIdentity(val client: RpcClient) {
        override fun equals(other: Any?) = other is ConnectionIdentity && other.client === client

        override fun hashCode() = System.identityHashCode(client)
    }

    init {
        // Posted, so it starts once the workspace finished constructing.
        workspace.viewModelScope.launch(Dispatchers.Main) {
            snapshotFlow { connectionKey }.distinctUntilChanged().collectLatest { follow() }
        }
        // Choosing a chat some other way leaves the Intern's stack.
        workspace.viewModelScope.launch(Dispatchers.Main) {
            snapshotFlow { workspace.pagerChat?.id }.collect { id ->
                if (id != expected) {
                    trail.clear()
                    expected = null
                }
            }
        }
    }

    fun intern(id: String): Intern? = everyone.firstOrNull { it.id == id }

    /** The Intern whose coordinator conversation this chat is. */
    fun coordinating(chatId: String): Intern? = everyone.firstOrNull { it.coordinatorChatId == chatId }

    /** Whether a chat belongs under an Intern rather than in its project. */
    fun keepsChat(id: String): Boolean = InternMembership.keepsChat(id, members = members)

    fun runStatus(chat: String): InternRunStatus? {
        val row = runRows[chat] ?: return null
        if (System.currentTimeMillis() - row.updatedAt >= InternRunStatus.STALE_AFTER_MILLIS) return null
        return row.status
    }

    fun rank(worker: InternWorker): InternThreadRank =
        if (worker.queued) InternThreadRank.Queued else InternMembership.rank(runStatus(worker.chatId))

    fun orderedThreads(intern: Intern): List<InternWorker> = intern.orderedThreads(::rank)

    fun workingCount(intern: Intern): Int = intern.workers.count { runStatus(it.chatId) == InternRunStatus.Working }

    /** A thread's title: its chat title once it has one, else its objective. */
    fun title(chat: String, fallback: String): String = chats[chat]?.title?.trim()?.takeIf { it.isNotEmpty() } ?: fallback

    /**
     * The Intern is listed before its computer has checked out its project. Its conversation exists
     * only after that, with its hello already sent when it was asked for one.
     */
    fun preparing(intern: Intern): Boolean = intern.lead == null && intern.coordinatorChatId !in chats

    /** The ordinary chat row used to open an Intern conversation. */
    fun session(chat: String, fallbackTitle: String): Session {
        (workspace.sessions + workspace.archivedSessions).firstOrNull { it.id == chat }?.let { return it }
        val info = chats[chat]
        return Session(
            chat,
            info?.spaceId ?: CanonicalWorkspace.PROJECTLESS,
            title(chat, fallbackTitle),
            info?.harness.orEmpty(),
            info?.model.orEmpty(),
        )
    }

    /**
     * Opens an Intern conversation. With [stack], a thread opens on its Intern's own stack, above the
     * coordinator (and the thread it was opened from), so Back returns to the Intern. Without it, it
     * opens like any other chat.
     */
    fun openChat(chat: String, fallbackTitle: String, stack: Boolean = false) {
        val intern = if (stack) owner(chat) else null
        if (intern == null) {
            show(session(chat, fallbackTitle), emptyList())
            return
        }
        val root = coordinator(intern)
        // The coordinator is the stack's root: going to it goes back rather than stacking a copy.
        if (chat == intern.coordinatorChatId) {
            show(root, emptyList())
            return
        }
        val current = workspace.pagerChat
        var next =
            when {
                current == null || current.id == chat -> trail.toList().ifEmpty { listOf(root) }
                current.id == intern.coordinatorChatId -> listOf(current)
                owner(current.id)?.id == intern.id && trail.firstOrNull()?.id == intern.coordinatorChatId -> trail + current
                else -> listOf(root)
            }
        val already = next.indexOfFirst { it.id == chat }
        if (already >= 0) next = next.take(already)
        show(session(chat, fallbackTitle), next)
    }

    /** Opens an Intern's coordinator conversation, titled with the Intern's name. */
    fun openConversation(intern: Intern) = show(coordinator(intern), emptyList())

    // Navigation

    /**
     * The Intern conversations under the one on screen, oldest first: its coordinator, then any
     * thread it was opened from. Choosing any other chat ends it.
     */
    private val trail = mutableStateListOf<Session>()

    /** The chat this store just opened, so the selection it causes keeps the trail. */
    private var expected: String? = null

    /** Where Back goes inside an Intern, when the chat on screen was opened on its stack. */
    val returnsTo: Session?
        get() = trail.lastOrNull()?.takeIf { workspace.pagerChat?.id == expected }

    /** Goes back down the Intern's stack. Returns false when there is nothing under this chat. */
    fun back(): Boolean {
        val previous = returnsTo ?: return false
        show(previous, trail.dropLast(1))
        return true
    }

    /** The Intern a chat belongs to: its coordinator, a thread, or an earlier conversation. */
    fun owner(chat: String): Intern? =
        everyone.firstOrNull { intern ->
            intern.coordinatorChatId == chat ||
                intern.workers.any { it.chatId == chat } ||
                chat in intern.previousCoordinatorChats ||
                chat in intern.finishedThreads
        }

    private fun coordinator(intern: Intern): Session =
        session(intern.coordinatorChatId, intern.config.name).copy(title = intern.config.name)

    private fun show(session: Session, under: List<Session>) {
        trail.clear()
        trail.addAll(under)
        expected = session.id
        workspace.openListedElsewhere(session)
    }

    // Connection

    /** Follows the open computer while it stays connected. What's known stays until it answers. */
    private suspend fun follow() {
        if (!connected) {
            if (!workspace.connected && workspace.source == null) reset()
            return
        }
        val hosts =
            try {
                capabilities("ControlInfo").any { it in InternProtocol.capabilities }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                // Engines without `ControlInfo` predate Interns.
                false
            }
        if (!hosts) {
            reset()
            return
        }
        available = true
        coroutineScope {
            launch {
                leadOffered =
                    try {
                        Lead.CAPABILITY in capabilities("EngineInfo")
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (_: Exception) {
                        // The connection is ending; the next one asks again.
                        false
                    }
            }
            watch({ workspace.browseStream(InternProtocol.Legacy.WATCH) }) { value ->
                val all = Intern.snapshot(value)
                interns = all.filter { it.lead == null }
                lead = all.firstOrNull { it.lead != null }
                members = InternMembership.members(all)
                loaded = true
            }
            watch({ workspace.browseStream("WatchChats") }) { value ->
                val next = withContext(Dispatchers.Default) { chatInfo(value) }
                if (next != chats) chats = next
                // Running chats touch the list many times a second.
                delay(300)
            }
            watch({ workspace.browseStream("WatchSessions") }) { value -> runRows = runs(value) }
        }
    }

    private suspend fun capabilities(method: String): List<String> =
        workspace.browseCall(method).array("capabilities").mapNotNull { (it as? JsonPrimitive)?.contentOrNull }

    private fun reset() {
        available = false
        loaded = false
        interns = emptyList()
        lead = null
        leadOffered = false
        members = emptySet()
        chats = emptyMap()
        runRows = emptyMap()
        busy.clear()
        failure.clear()
    }

    /** Keeps one subscription alive for as long as the connection lasts. */
    private fun CoroutineScope.watch(open: () -> Flow<JsonElement>, apply: suspend (JsonElement) -> Unit) = launch {
        val backoff = RetryBackoff()
        while (isActive) {
            val started = System.currentTimeMillis()
            try {
                open().collect { apply(it) }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {}
            delay(backoff.nextDelay(System.currentTimeMillis() - started))
        }
    }

    private fun chatInfo(value: JsonElement): Map<String, InternChatInfo> =
        (value as? JsonArray).orEmpty().mapNotNull { chat ->
            val id = chat.text("id") ?: return@mapNotNull null
            id to
                InternChatInfo(
                    title = chat.text("title"),
                    spaceId = chat.text("spaceId"),
                    harness = chat.field("config").text("harness"),
                    model = chat.field("config").text("model"),
                    archived = chat.flag("archived"),
                    lastMessagePreview = chat.text("lastMessagePreview"),
                    lastMessageAt = stamp(chat.text("lastMessageAt")),
                )
        }.toMap()

    private fun runs(value: JsonElement): Map<String, InternRunRow> {
        val next = mutableMapOf<String, InternRunRow>()
        for (row in (value as? JsonArray).orEmpty()) {
            val chat = row.text("chatId") ?: continue
            val status = InternRunStatus.wire(row.text("status")) ?: continue
            val updated = stamp(row.text("updatedAt")) ?: continue
            if ((next[chat]?.updatedAt ?: Long.MIN_VALUE) > updated) continue
            next[chat] = InternRunRow(status, updated)
        }
        return next
    }

    // Reads

    /** Each Intern's Drive documents, as last read for the pane picker. */
    val documents = mutableStateMapOf<String, List<InternFile>>()
    private val documentsRead = mutableMapOf<String, Pair<Int, Long>>()

    /** Reads an Intern's documents again when it changed, at most every 30 seconds otherwise. */
    fun refreshDocuments(intern: Intern) {
        if (!connected) return
        val now = System.currentTimeMillis()
        val last = documentsRead[intern.id]
        if (last != null && last.first == intern.revision && now - last.second < 30_000) return
        documentsRead[intern.id] = intern.revision to now
        workspace.viewModelScope.launch {
            runCatching { files(intern.id) }.getOrNull()?.let { documents[intern.id] = it.filter(InternDrive::isDocument) }
        }
    }

    suspend fun files(internID: String, history: Boolean = false): List<InternFile> {
        if (!connected) throw ClientException("Connect to this computer to read its Drive.")
        return InternFile.list(
            workspace.browseCall(
                InternProtocol.Legacy.FILES,
                obj(InternProtocol.Legacy.ID_FIELD to internID.json(), "history" to history.json()),
            )
        )
    }

    suspend fun events(internID: String): List<InternEvent> {
        if (!connected) throw ClientException("Connect to this computer to read reports.")
        return InternEvent.list(workspace.browseCall(InternProtocol.Legacy.EVENTS, obj(InternProtocol.Legacy.ID_FIELD to internID.json())))
    }

    suspend fun acknowledge(internID: String, events: List<String>) {
        if (!connected || events.isEmpty()) return
        try {
            workspace.browseCall(
                InternProtocol.Legacy.ACK_EVENTS,
                obj(InternProtocol.Legacy.ID_FIELD to internID.json(), "eventIds" to JsonArray(events.map { it.json() })),
            )
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            failure[internID] = error.message ?: "Couldn’t mark the report as read."
        }
    }

    // Lead

    /** Cards answered or skipped here. An id names one stop of one chat, so it never comes back for another. */
    private val leadAnswered = mutableStateMapOf<String, Unit>()

    /** What the owner wrote on each card, kept until it is sent. */
    val leadDrafts = mutableStateMapOf<String, String>()

    val leadMode: LeadMode?
        get() = lead?.lead?.mode

    /** The chats that wait for the owner, longest waiting first. */
    val leadCases: List<LeadCase>
        get() = lead?.lead?.cases.orEmpty().filter { it.id !in leadAnswered }

    /** The card on top; without one, the chat that waits longest. */
    var leadPicked by mutableStateOf<String?>(null)

    var leadChanging by mutableStateOf(false)
        private set

    /** Cards can be answered faster than a computer confirms them, so they go one after the other. */
    private val leadTurn = Mutex()

    fun answer(case: LeadCase, text: String) = settle(case, LeadCommand.Send(case.id, text))

    fun skip(case: LeadCase) = settle(case, LeadCommand.Skip(case.id))

    /** The card goes at once, and comes back with its reply when the computer couldn't take it. */
    private fun settle(case: LeadCase, command: LeadCommand) {
        if (case.id in leadAnswered) return
        leadAnswered[case.id] = Unit
        workspace.viewModelScope.launch {
            if (tell(command) != null) leadDrafts.remove(case.id) else leadAnswered.remove(case.id)
        }
    }

    /** Starts the lead when the computer has none. */
    fun setLeadMode(mode: LeadMode, done: (Intern) -> Unit = {}) {
        if (leadChanging) return
        leadChanging = true
        workspace.viewModelScope.launch {
            try {
                tell(LeadCommand.SetMode(mode))?.let(done)
            } finally {
                leadChanging = false
            }
        }
    }

    /** The lead after [command], or null when it wasn't applied; [failure] then says why. */
    private suspend fun tell(command: LeadCommand): Intern? {
        val action = InternAction.ToLead(command)
        if (action.sharesWithAI && !AIConsent.request()) return null
        return leadTurn.withLock {
            failure.remove(Lead.INTERN_ID)
            try {
                val result = InternCommands.send(InternCommand(Lead.INTERN_ID, null, action), call = ::call)
                if (result != null && (lead?.revision ?: -1) <= result.revision) {
                    lead = result
                    members = InternMembership.members(everyone)
                }
                result ?: lead
            } catch (error: InternCommandError) {
                failure[Lead.INTERN_ID] = error.message ?: "Couldn’t reach your computer."
                null
            }
        }
    }

    // Commands

    /** Runs [action] against the revision on screen. Returns whether it was applied. */
    suspend fun perform(action: InternAction, intern: Intern, label: String): Boolean =
        send(InternCommand(intern.id, intern.revision, action), label)

    /** Resends an unconfirmed command with its original ID. */
    suspend fun retry(pending: UnconfirmedInternCommand): Boolean = send(pending.command, pending.label)

    fun dismiss(pending: UnconfirmedInternCommand) {
        if (unconfirmed[pending.command.internId] == pending) unconfirmed.remove(pending.command.internId)
    }

    private suspend fun call(method: String, payload: JsonObject): JsonElement {
        if (!connected) throw IllegalStateException("The connection is unavailable.")
        return workspace.browseCall(method, payload)
    }

    /**
     * Creates an Intern on the open computer. Returns its ID once the engine applied it, or throws a
     * message to show in the New Intern sheet. The draft's ID and command are fixed, so retrying after
     * an unconfirmed answer resends the same envelope.
     */
    suspend fun create(draft: InternDraft): String {
        AIConsent.require()
        // An earlier attempt whose answer was lost may already have landed.
        if (interns.any { it.id == draft.internID }) return draft.internID
        if (!connected) throw ClientException("Connect to your computer to create an Intern.")
        if (!available) throw ClientException("Update Zuse on this computer to use Interns.")
        val home: String
        val repositoryDevice: String
        try {
            home = workspace.browseCall("EngineInfo").text("deviceId").orEmpty()
            val spaces = workspace.browseStream("WatchSpaces").first() as? JsonArray
            repositoryDevice =
                spaces.orEmpty().firstOrNull { it.text("id") == draft.projectID }?.text("deviceId") ?: home
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            throw ClientException("Couldn’t reach your computer. Try again in a moment.")
        }
        val command =
            draft.command(home, repositoryDevice) ?: throw ClientException("Add a name, project and model first.")
        busy[draft.internID] = "Create"
        try {
            val result = InternCommands.send(command, call = ::call)
            if (result != null && interns.none { it.id == result.id }) {
                interns = listOf(result) + interns
                members = InternMembership.members(everyone)
            }
            return draft.internID
        } catch (error: InternCommandError) {
            throw ClientException(error.message ?: "Couldn’t create the Intern.")
        } finally {
            busy.remove(draft.internID)
        }
    }

    private suspend fun send(command: InternCommand, label: String): Boolean {
        val id = command.internId
        if (command.action.sharesWithAI && !AIConsent.request()) return false
        if (busy[id] != null) return false
        busy[id] = label
        failure.remove(id)
        try {
            val result = InternCommands.send(command, call = ::call)
            if (unconfirmed[id]?.command == command) unconfirmed.remove(id)
            val index = interns.indexOfFirst { it.id == id }
            if (result != null && index >= 0 && interns[index].revision <= result.revision) {
                interns = interns.toMutableList().also { it[index] = result }
            } else if (result == null && command.action == InternAction.Delete) {
                interns = interns.filter { it.id != id }
            }
            members = InternMembership.members(everyone)
            return true
        } catch (error: InternCommandError) {
            when (error) {
                is InternCommandError.Unconfirmed -> unconfirmed[id] = UnconfirmedInternCommand(command, label)
                else -> {
                    if (unconfirmed[id]?.command == command) unconfirmed.remove(id)
                    failure[id] = error.message ?: "Couldn’t update this Intern."
                }
            }
            return false
        } finally {
            busy.remove(id)
        }
    }
}
