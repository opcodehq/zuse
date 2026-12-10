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
import kotlinx.serialization.json.*
import sh.zuse.core.*

/** What the live chat list says about a Zapper conversation. */
data class ZapperChatInfo(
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
data class UnconfirmedZapperCommand(val command: ZapperCommand, val label: String)

private data class ZapperRunRow(val status: ZapperRunStatus, val updatedAt: Long)

private fun stamp(text: String?): Long? =
    text?.let {
        runCatching { OffsetDateTime.parse(it).toInstant().toEpochMilli() }.getOrNull()
            ?: runCatching { Instant.parse(it).toEpochMilli() }.getOrNull()
    }

/**
 * Live Zapper state for the open computer: `WatchZappers` plus the chat and session rows the Zapper
 * screens need, and the command path that changes it.
 */
class ZapperStore(private val workspace: WorkspaceViewModel) {
    /** Whether the open computer hosts Zappers (`zappers.v1` in `ControlInfo`). */
    var available by mutableStateOf(false)
        private set

    var loaded by mutableStateOf(false)
        private set

    var zappers by mutableStateOf<List<Zapper>>(emptyList())
        private set

    var members by mutableStateOf<Set<String>>(emptySet())
        private set

    var chats by mutableStateOf<Map<String, ZapperChatInfo>>(emptyMap())
        private set

    private var runRows by mutableStateOf<Map<String, ZapperRunRow>>(emptyMap())

    /** Commands in flight, by Zapper. */
    val busy = mutableStateMapOf<String, String>()
    val unconfirmed = mutableStateMapOf<String, UnconfirmedZapperCommand>()

    /** The latest failure to show, by Zapper. */
    val failure = mutableStateMapOf<String, String>()

    /** Whether the open computer is reachable for Zapper commands right now. */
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
        // Choosing a chat some other way leaves the Zapper's stack.
        workspace.viewModelScope.launch(Dispatchers.Main) {
            snapshotFlow { workspace.pagerChat?.id }.collect { id ->
                if (id != expected) {
                    trail.clear()
                    expected = null
                }
            }
        }
    }

    fun zapper(id: String): Zapper? = zappers.firstOrNull { it.id == id }

    /** The Zapper whose coordinator conversation this chat is. */
    fun coordinating(chatId: String): Zapper? = zappers.firstOrNull { it.coordinatorChatId == chatId }

    /** Whether a chat belongs under a Zapper rather than in its project. */
    fun keepsChat(id: String): Boolean = ZapperMembership.keepsChat(id, members = members)

    fun runStatus(chat: String): ZapperRunStatus? {
        val row = runRows[chat] ?: return null
        if (System.currentTimeMillis() - row.updatedAt >= ZapperRunStatus.STALE_AFTER_MILLIS) return null
        return row.status
    }

    fun rank(worker: ZapperWorker): ZapperThreadRank =
        if (worker.queued) ZapperThreadRank.Queued else ZapperMembership.rank(runStatus(worker.chatId))

    fun orderedThreads(zapper: Zapper): List<ZapperWorker> = zapper.orderedThreads(::rank)

    fun workingCount(zapper: Zapper): Int = zapper.workers.count { runStatus(it.chatId) == ZapperRunStatus.Working }

    /** A thread's title: its chat title once it has one, else its objective. */
    fun title(chat: String, fallback: String): String = chats[chat]?.title?.trim()?.takeIf { it.isNotEmpty() } ?: fallback

    /** The ordinary chat row used to open a Zapper conversation. */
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
     * Opens a Zapper conversation. With [stack], a thread opens on its Zapper's own stack, above the
     * coordinator (and the thread it was opened from), so Back returns to the Zapper. Without it, it
     * opens like any other chat.
     */
    fun openChat(chat: String, fallbackTitle: String, stack: Boolean = false) {
        val zapper = if (stack) owner(chat) else null
        if (zapper == null) {
            show(session(chat, fallbackTitle), emptyList())
            return
        }
        val root = coordinator(zapper)
        // The coordinator is the stack's root: going to it goes back rather than stacking a copy.
        if (chat == zapper.coordinatorChatId) {
            show(root, emptyList())
            return
        }
        val current = workspace.pagerChat
        var next =
            when {
                current == null || current.id == chat -> trail.toList().ifEmpty { listOf(root) }
                current.id == zapper.coordinatorChatId -> listOf(current)
                owner(current.id)?.id == zapper.id && trail.firstOrNull()?.id == zapper.coordinatorChatId -> trail + current
                else -> listOf(root)
            }
        val already = next.indexOfFirst { it.id == chat }
        if (already >= 0) next = next.take(already)
        show(session(chat, fallbackTitle), next)
    }

    /** Opens a Zapper's coordinator conversation, titled with the Zapper's name. */
    fun openConversation(zapper: Zapper) = show(coordinator(zapper), emptyList())

    // Navigation

    /**
     * The Zapper conversations under the one on screen, oldest first: its coordinator, then any
     * thread it was opened from. Choosing any other chat ends it.
     */
    private val trail = mutableStateListOf<Session>()

    /** The chat this store just opened, so the selection it causes keeps the trail. */
    private var expected: String? = null

    /** Where Back goes inside a Zapper, when the chat on screen was opened on its stack. */
    val returnsTo: Session?
        get() = trail.lastOrNull()?.takeIf { workspace.pagerChat?.id == expected }

    /** Goes back down the Zapper's stack. Returns false when there is nothing under this chat. */
    fun back(): Boolean {
        val previous = returnsTo ?: return false
        show(previous, trail.dropLast(1))
        return true
    }

    /** The Zapper a chat belongs to: its coordinator, a thread, or an earlier conversation. */
    fun owner(chat: String): Zapper? =
        zappers.firstOrNull { zapper ->
            zapper.coordinatorChatId == chat ||
                zapper.workers.any { it.chatId == chat } ||
                chat in zapper.previousCoordinatorChats ||
                chat in zapper.finishedThreads
        }

    private fun coordinator(zapper: Zapper): Session =
        session(zapper.coordinatorChatId, zapper.config.name).copy(title = zapper.config.name)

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
                workspace.browseCall("ControlInfo").array("capabilities").any {
                    (it as? JsonPrimitive)?.contentOrNull == ZapperProtocol.CAPABILITY
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                // Engines without `ControlInfo` predate Zappers.
                false
            }
        if (!hosts) {
            reset()
            return
        }
        available = true
        coroutineScope {
            watch({ workspace.browseStream("WatchZappers") }) { value ->
                zappers = Zapper.snapshot(value)
                members = ZapperMembership.members(zappers)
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

    private fun reset() {
        available = false
        loaded = false
        zappers = emptyList()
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

    private fun chatInfo(value: JsonElement): Map<String, ZapperChatInfo> =
        (value as? JsonArray).orEmpty().mapNotNull { chat ->
            val id = chat.text("id") ?: return@mapNotNull null
            id to
                ZapperChatInfo(
                    title = chat.text("title"),
                    spaceId = chat.text("spaceId"),
                    harness = chat.field("config").text("harness"),
                    model = chat.field("config").text("model"),
                    archived = chat.flag("archived"),
                    lastMessagePreview = chat.text("lastMessagePreview"),
                    lastMessageAt = stamp(chat.text("lastMessageAt")),
                )
        }.toMap()

    private fun runs(value: JsonElement): Map<String, ZapperRunRow> {
        val next = mutableMapOf<String, ZapperRunRow>()
        for (row in (value as? JsonArray).orEmpty()) {
            val chat = row.text("chatId") ?: continue
            val status = ZapperRunStatus.wire(row.text("status")) ?: continue
            val updated = stamp(row.text("updatedAt")) ?: continue
            if ((next[chat]?.updatedAt ?: Long.MIN_VALUE) > updated) continue
            next[chat] = ZapperRunRow(status, updated)
        }
        return next
    }

    // Reads

    /** Each Zapper's Drive documents, as last read for the pane picker. */
    val documents = mutableStateMapOf<String, List<ZapperFile>>()
    private val documentsRead = mutableMapOf<String, Pair<Int, Long>>()

    /** Reads a Zapper's documents again when it changed, at most every 30 seconds otherwise. */
    fun refreshDocuments(zapper: Zapper) {
        if (!connected) return
        val now = System.currentTimeMillis()
        val last = documentsRead[zapper.id]
        if (last != null && last.first == zapper.revision && now - last.second < 30_000) return
        documentsRead[zapper.id] = zapper.revision to now
        workspace.viewModelScope.launch {
            runCatching { files(zapper.id) }.getOrNull()?.let { documents[zapper.id] = it.filter(ZapperDrive::isDocument) }
        }
    }

    suspend fun files(zapperID: String, history: Boolean = false): List<ZapperFile> {
        if (!connected) throw ClientException("Connect to this computer to read its Drive.")
        return ZapperFile.list(
            workspace.browseCall("ZapperFiles", obj("zapperId" to zapperID.json(), "history" to history.json()))
        )
    }

    suspend fun events(zapperID: String): List<ZapperEvent> {
        if (!connected) throw ClientException("Connect to this computer to read reports.")
        return ZapperEvent.list(workspace.browseCall("ZapperEvents", obj("zapperId" to zapperID.json())))
    }

    suspend fun acknowledge(zapperID: String, events: List<String>) {
        if (!connected || events.isEmpty()) return
        try {
            workspace.browseCall(
                "AckZapperEvents",
                obj("zapperId" to zapperID.json(), "eventIds" to JsonArray(events.map { it.json() })),
            )
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            failure[zapperID] = error.message ?: "Couldn’t mark the report as read."
        }
    }

    // Commands

    /** Runs [action] against the revision on screen. Returns whether it was applied. */
    suspend fun perform(action: ZapperAction, zapper: Zapper, label: String): Boolean =
        send(ZapperCommand(zapper.id, zapper.revision, action), label)

    /** Resends an unconfirmed command with its original ID. */
    suspend fun retry(pending: UnconfirmedZapperCommand): Boolean = send(pending.command, pending.label)

    fun dismiss(pending: UnconfirmedZapperCommand) {
        if (unconfirmed[pending.command.zapperId] == pending) unconfirmed.remove(pending.command.zapperId)
    }

    private suspend fun call(method: String, payload: JsonObject): JsonElement {
        if (!connected) throw IllegalStateException("The connection is unavailable.")
        return workspace.browseCall(method, payload)
    }

    /**
     * Creates a Zapper on the open computer. Returns its ID once the engine applied it, or throws a
     * message to show in the New Zapper sheet. The draft's ID and command are fixed, so retrying after
     * an unconfirmed answer resends the same envelope.
     */
    suspend fun create(draft: ZapperDraft): String {
        AIConsent.require()
        // An earlier attempt whose answer was lost may already have landed.
        if (zappers.any { it.id == draft.zapperID }) return draft.zapperID
        if (!connected) throw ClientException("Connect to your computer to create a Zapper.")
        if (!available) throw ClientException("Update Zuse on this computer to use Zappers.")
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
        busy[draft.zapperID] = "Create"
        try {
            val result = ZapperCommands.send(command, call = ::call)
            if (result != null && zappers.none { it.id == result.id }) {
                zappers = listOf(result) + zappers
                members = ZapperMembership.members(zappers)
            }
            return draft.zapperID
        } catch (error: ZapperCommandError) {
            throw ClientException(error.message ?: "Couldn’t create the Zapper.")
        } finally {
            busy.remove(draft.zapperID)
        }
    }

    private suspend fun send(command: ZapperCommand, label: String): Boolean {
        val id = command.zapperId
        if (command.action.sharesWithAI && !AIConsent.request()) return false
        if (busy[id] != null) return false
        busy[id] = label
        failure.remove(id)
        try {
            val result = ZapperCommands.send(command, call = ::call)
            if (unconfirmed[id]?.command == command) unconfirmed.remove(id)
            val index = zappers.indexOfFirst { it.id == id }
            if (result != null && index >= 0 && zappers[index].revision <= result.revision) {
                zappers = zappers.toMutableList().also { it[index] = result }
            } else if (result == null && command.action == ZapperAction.Delete) {
                zappers = zappers.filter { it.id != id }
            }
            members = ZapperMembership.members(zappers)
            return true
        } catch (error: ZapperCommandError) {
            when (error) {
                is ZapperCommandError.Unconfirmed -> unconfirmed[id] = UnconfirmedZapperCommand(command, label)
                else -> {
                    if (unconfirmed[id]?.command == command) unconfirmed.remove(id)
                    failure[id] = error.message ?: "Couldn’t update this Zapper."
                }
            }
            return false
        } finally {
            busy.remove(id)
        }
    }
}
