package sh.zuse.android

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import kotlinx.serialization.json.JsonElement
import sh.zuse.core.*

/**
 * One computer the app talks to, or one Zuse Cloud workspace: its connection, its lists and how it
 * is doing. Every saved computer has one, so they connect side by side and one that is off never
 * holds up the others; a cloud chat gets one while it is open. The workspace shows a chat through
 * whichever one is in focus, over this same connection.
 *
 * [ConnectionOwner] makes every decision about opening, checking and replacing the connection;
 * this carries out its steps. Everything here runs on the main thread.
 */
class ComputerConnection(
    val key: String,
    target: Source,
    private val scope: CoroutineScope,
    /** Opens and verifies a connection, reporting the paired link's route as it changes. */
    private val dial: suspend (target: Source, dialing: Dialing) -> RpcClient,
    private val listener: Listener,
) {
    /** How one attempt is made, and what it reports while it is under way. */
    class Dialing(
        /** A paused cloud computer is woken by this attempt. */
        val wake: Boolean,
        val onRoute: (PairedRouteStatus) -> Unit,
        /** The attempt got somewhere, like a cloud computer reporting it is waking. */
        val onProgress: () -> Unit,
    )

    interface Listener {
        /** The projects or chats changed, or how the computer is doing. */
        fun changed(connection: ComputerConnection)

        fun connected(connection: ComputerConnection)

        fun failed(connection: ComputerConnection, failure: Throwable)

        /** The link reported a different route or set of known addresses. */
        fun routed(connection: ComputerConnection, route: PairedRouteStatus)

        /** It stopped being connected: the last moment the connection worked. */
        fun lastConnected(connection: ComputerConnection) {}
    }

    enum class Phase {
        NotConnected,
        Connecting,
        Synchronizing,
        Connected,
        Reconnecting,
        NeedsAttention,
    }

    var target by mutableStateOf(target)
        private set

    var phase by mutableStateOf(Phase.NotConnected)
        private set

    var projects by mutableStateOf<List<Project>>(emptyList())
        private set

    var chats by mutableStateOf<List<Session>>(emptyList())
        private set

    var archived by mutableStateOf<List<Session>>(emptyList())
        private set

    /** Sessions added to chats, oldest first; each shows inside its chat rather than in the list. */
    var addedSessions by mutableStateOf<List<Session>>(emptyList())
        private set

    /** Null until the first attempt settles; lists stay shown while it reconnects. */
    var reachable by mutableStateOf<Boolean?>(null)
        private set

    /** Why the last attempt failed, in words for the user. */
    var problem by mutableStateOf<String?>(null)
        private set

    /** Set only once a failure outlasts a few quiet retries, or needs the user. */
    var issue by mutableStateOf(false)
        private set

    var route by mutableStateOf<PairedRouteStatus?>(null)
        private set

    /** The open link lost its route and is still looking; set after a moment so quick moves stay invisible. */
    var interrupted by mutableStateOf(false)
        private set

    var loading by mutableStateOf(false)
        private set

    /** The chat rows as the computer last listed them, with each chat's saved settings. */
    var chatRows: List<JsonElement> = emptyList()
        private set

    /**
     * A cloud computer you asked to open is woken by its attempts until it connects; a reconnect
     * to one you were already in never wakes a computer that went to sleep.
     */
    var wakesCloud = false

    val isCloud: Boolean
        get() = target is Source.Cloud

    /** The connection being opened or open. */
    private val current = MutableStateFlow<RpcClient?>(null)

    /** The open connection once its lists are in, shared with the chat in focus. */
    private val ready = MutableStateFlow<RpcClient?>(null)
    val client: RpcClient?
        get() = ready.value?.takeIf { it.isOpen }

    private val owner = ConnectionOwner()
    private var attempt = 0L
    private var attemptJob: Job? = null
    private var wakeJob: Job? = null
    private var checkJob: Job? = null
    private var listsJob: Job? = null
    private var issueJob: Job? = null
    private var interruptionJob: Job? = null

    val connected: Boolean
        get() = phase == Phase.Connected

    val tunnelled: Boolean
        get() = (target as? Source.Device)?.device?.let { it.ssh != null && it.tunnel } == true

    /** The one thing a computer row says about this connection. */
    val state: ComputerState
        get() =
            when (phase) {
                Phase.Connected -> if (interrupted) ComputerState.Connecting else ComputerState.Connected
                Phase.NotConnected -> ComputerState.Idle
                else -> if (issue) ComputerState.Unreachable else ComputerState.Connecting
            }

    /** The user is looking at this computer, so retries come sooner. */
    var eager: Boolean
        get() = owner.eager
        set(value) {
            owner.eager = value
        }

    private fun now() = System.nanoTime() / 1_000_000

    // Opening and closing

    /** Makes sure it is open or being opened, trying now if it was waiting to. */
    fun open() {
        when (owner.phase) {
            ConnectionOwner.Phase.Opening,
            ConnectionOwner.Phase.Open -> Unit
            else -> dialNow()
        }
    }

    /** A fresh attempt in place of whatever there is. */
    fun reopen() = dialNow()

    /** Uses new details for the same computer, reconnecting only when how to reach it changed. */
    fun update(next: Source) {
        val before = (target as? Source.Device)?.device
        val after = (next as? Source.Device)?.device
        target = next
        val changed =
            before != null &&
                after != null &&
                (before.address != after.address ||
                    before.token != after.token ||
                    before.certificatePin != after.certificatePin ||
                    before.pairingLink != after.pairingLink ||
                    before.ssh != after.ssh ||
                    before.tunnel != after.tunnel)
        if (changed && owner.phase != ConnectionOwner.Phase.Idle) dialNow()
    }

    /** Lists from the last launch, shown until the computer answers. */
    fun showSaved(projects: List<Project>, chats: List<Session>) {
        if (this.projects.isNotEmpty() || this.chats.isNotEmpty()) return
        this.projects = projects
        this.chats = chats
        listener.changed(this)
    }

    fun close() {
        hangUp()
        owner.closed()
        wakeJob?.cancel()
        loading = false
        problem = null
        movePhase(Phase.NotConnected)
    }

    /** Waits for the open connection other than [previous]; the owner keeps trying meanwhile. */
    suspend fun awaitClient(previous: RpcClient? = null): RpcClient {
        // Opening a chat is the user asking: a computer resting or needing them is tried now.
        if (owner.phase == ConnectionOwner.Phase.Idle || owner.phase == ConnectionOwner.Phase.NeedsUser) open()
        return ready.filterNotNull().first { it !== previous && it.isOpen }
    }

    private fun hangUp() {
        attempt += 1
        attemptJob?.cancel()
        checkJob?.cancel()
        listsJob?.cancel()
        ready.value = null
        current.value?.close()
        current.value = null
        updateRoute(null)
    }

    private fun dialNow() {
        hangUp()
        val attempt = attempt
        loading = true
        problem = null
        // Retrying keeps the quiet grace period running, so a computer that's off says so in time.
        movePhase(if (phase == Phase.Reconnecting) Phase.Reconnecting else Phase.Connecting)
        // A cloud computer may have to wake, and reaching a computer over SSH can include signing in.
        val slow = isCloud || (target as? Source.Device)?.device?.ssh != null
        note { it.opening(ConnectionOwner.limit(slow), now()) }
        attemptJob =
            scope.launch {
                try {
                    val opened =
                        dial(
                            target,
                            Dialing(
                                wakesCloud,
                                onRoute = { status ->
                                    scope.launch { if (attempt == this@ComputerConnection.attempt) updateRoute(status) }
                                },
                                // Each state a waking cloud computer reports restarts the deadline: a
                                // slow wake is progress, only silence is a stall.
                                onProgress = {
                                    scope.launch {
                                        if (attempt == this@ComputerConnection.attempt) note { it.progressed(now()) }
                                    }
                                },
                            ),
                        )
                    if (attempt != this@ComputerConnection.attempt) {
                        opened.close()
                        return@launch
                    }
                    current.value = opened
                    note { it.opened(repairsItself, now()) }
                    movePhase(Phase.Synchronizing)
                    watchClose(opened)
                    if (opened.canonical) followLists(opened) else loadLegacyLists(opened)
                    if (attempt != this@ComputerConnection.attempt) return@launch
                    loading = false
                    ready.value = opened
                    movePhase(Phase.Connected)
                    listener.connected(this@ComputerConnection)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (failure: Throwable) {
                    if (attempt == this@ComputerConnection.attempt) fail(failure)
                }
            }
    }

    /** The connection couldn't be opened, or stopped working. */
    private fun fail(failure: Throwable) {
        // Signed out, or a computer that answers as another one or changed its certificate: retrying
        // won't help until the user does something.
        val needsUser = ConnectionFailure.needsUser(failure) || (isCloud && cloudNeedsUser(failure))
        hangUp()
        loading = false
        problem = failure.message
        movePhase(if (needsUser) Phase.NeedsAttention else Phase.Reconnecting)
        listener.failed(this, failure)
        note { it.failed(now(), needsUser) }
    }

    /**
     * A cloud workspace that is paused, archived or failed, or one the account can no longer
     * reach, waits for the user instead of being retried.
     */
    private fun cloudNeedsUser(failure: Throwable): Boolean {
        val code =
            when (failure) {
                is CodedClientException -> failure.code
                is HttpRequestFailure -> failure.code ?: if (failure.status == 401) "authentication-required" else null
                else -> null
            }
        return code in
            setOf(
                "authentication-required",
                "access-unavailable",
                "cloud_workspace_unavailable",
                "workspace_runtime_update_required",
                "cloud_image_rebuild_required",
                "cloud_auth_setup_required",
                "workspace-paused",
            )
    }

    private fun watchClose(client: RpcClient) {
        scope.launch {
            val failure = client.awaitDisconnect()
            if (current.value === client) fail(failure)
        }
    }

    // Staying connected

    /** Tells the owner what happened and carries out what it decides. */
    fun drive(event: (ConnectionOwner) -> ConnectionOwner.Step?) {
        val step = event(owner)
        wakeJob?.cancel()
        wakeJob =
            owner.wakeAt?.let { at ->
                scope.launch {
                    delay((at - now()).coerceAtLeast(0))
                    drive { it.due(now()) }
                }
            }
        when (step) {
            null -> Unit
            ConnectionOwner.Step.Dial -> dialNow()
            ConnectionOwner.Step.Abandon -> abandon()
            is ConnectionOwner.Step.Check -> check(step.limitMs)
        }
    }

    private fun note(event: (ConnectionOwner) -> Unit) = drive {
        event(it)
        null
    }

    fun leftForeground() = note { it.leftForeground() }

    fun cameToForeground() = drive { it.cameToForeground() }

    fun networkChanged(available: Boolean) = drive { it.networkChanged(available) }

    private fun abandon() {
        hangUp()
        loading = false
        problem = problem ?: "${label()} didn’t answer in time. Reconnecting…"
        movePhase(Phase.Reconnecting)
        listener.changed(this)
    }

    private fun check(limitMs: Long) {
        checkJob?.cancel()
        val client = current.value ?: return
        checkJob =
            scope.launch {
                val answered =
                    try {
                        withTimeoutOrNull(limitMs) {
                            client.call(if (client.canonical) "EngineInfo" else "connect.describe")
                            true
                        } == true
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (_: Throwable) {
                        false
                    }
                if (current.value !== client) return@launch
                drive {
                    if (answered) {
                        it.answered(now())
                        null
                    } else it.silent(now())
                }
            }
    }

    /** A paired link checks its own sockets and moves between routes; one through a tunnel can't. */
    private val repairsItself: Boolean
        get() = !tunnelled && route?.resumable == true

    private fun updateRoute(next: PairedRouteStatus?) {
        val previous = route
        route = next
        if (next != null && owner.phase == ConnectionOwner.Phase.Open) note { it.repairs(repairsItself, now()) }
        if (next != null && (next.kind != previous?.kind || next.routes.map { it.remembered }.toSet() != previous?.routes?.map { it.remembered }?.toSet()))
            listener.routed(this, next)
        if (next?.state != "reattaching") {
            interruptionJob?.cancel()
            interruptionJob = null
            interrupted = false
        } else if (interruptionJob == null)
            interruptionJob =
                scope.launch {
                    delay(1_500)
                    if (route?.state == "reattaching") interrupted = true
                }
    }

    private fun movePhase(next: Phase) {
        if (phase == next) return
        // "Last connected" means the last moment the connection worked.
        if (phase == Phase.Connected) listener.lastConnected(this)
        phase = next
        when (next) {
            Phase.Connected,
            Phase.NotConnected -> {
                if (next == Phase.Connected) wakesCloud = false
                issueJob?.cancel()
                issueJob = null
                issue = false
                if (next == Phase.Connected) reachable = true
            }
            Phase.NeedsAttention -> {
                issueJob?.cancel()
                issueJob = null
                issue = true
                reachable = false
            }
            Phase.Reconnecting ->
                if (issueJob == null && !issue)
                    issueJob =
                        scope.launch {
                            // Brief drops stay quiet; a computer still down after a few tries is off.
                            delay(8_000)
                            issue = true
                            reachable = false
                            listener.changed(this@ComputerConnection)
                        }
            // Connecting keeps any grace period already running.
            else -> Unit
        }
        listener.changed(this)
    }

    private fun label() =
        when (val target = target) {
            is Source.Device -> target.device.label
            is Source.Computer -> target.device.label ?: "The computer"
            is Source.Cloud -> "Zuse Cloud"
        }

    // Lists

    /** Reads the lists again: the live ones refresh themselves, so only older hosts need this. */
    fun refresh() {
        val client = current.value
        when {
            client == null || !client.isOpen -> if (owner.phase == ConnectionOwner.Phase.Opening) Unit else dialNow()
            !client.canonical && phase == Phase.Connected ->
                scope.launch {
                    try {
                        loadLegacyLists(client)
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (_: Throwable) {}
                }
            else -> Unit
        }
    }

    private suspend fun loadLegacyLists(client: RpcClient) {
        val listed = client.call("workspace.list").decode<List<Project>>()
        // One project that can't list its chats keeps the chats it had rather than failing the rest.
        val failed = mutableSetOf<String>()
        val sessions =
            listed.flatMap { project ->
                try {
                    client.call("session.list", obj("projectId" to project.id.json())).decode<List<Session>>()
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Throwable) {
                    failed += project.id
                    emptyList()
                }
            }
        if (current.value !== client) return
        publish(listed, sessions + chats.filter { it.projectId in failed }, emptyList())
    }

    /**
     * Keeps the lists current for as long as this connection lasts: a chat started, renamed,
     * archived or running on the computer shows up here on its own. Returns once the first full
     * lists are in.
     */
    private suspend fun followLists(client: RpcClient) {
        val first = CompletableDeferred<Unit>()
        listsJob?.cancel()
        listsJob =
            scope.launch {
                while (isActive && client.isOpen && current.value === client) {
                    try {
                        val runs =
                            client
                                .liveRows("WatchSessions", "chatId")
                                .onStart { emit(emptyList()) }
                                // Hosts without the runtime stream report no live status.
                                .catch { emit(emptyList()) }
                        combine(
                                client.liveRows("WatchSpaces", "id"),
                                client.liveRows("WatchChats", "id"),
                                runs,
                                ::Triple,
                            )
                            .conflate()
                            .collect { (spaces, chats, running) ->
                                if (current.value !== client) return@collect
                                show(spaces, chats, running)
                                first.complete(Unit)
                                // Running chats touch the list many times a second.
                                delay(250)
                            }
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (failure: Throwable) {
                        if (!first.isCompleted) {
                            first.completeExceptionally(failure)
                            return@launch
                        }
                    }
                    delay(1_000)
                }
            }
        // A timeout is a failure to report, not a cancellation to swallow: the attempt would
        // otherwise stay synchronizing for good.
        withTimeoutOrNull(30_000) { first.await() }
            ?: throw ClientException("${label()} didn’t send its chats in time. Reconnecting…")
    }

    private fun show(spaces: List<JsonElement>, rows: List<JsonElement>, running: List<JsonElement>) {
        val now = System.currentTimeMillis()
        val live =
            running
                .mapNotNull { row ->
                    val id = row.text("chatId") ?: return@mapNotNull null
                    CanonicalRuntime.status(row, id, now)?.let { id to it }
                }
                .toMap()
        // Every conversation on a cloud computer is a session of its one chat.
        val (stored, active) =
            CanonicalWorkspace.listed(rows, listingSessions = isCloud).partition { it.flag("archived") }
        val added = CanonicalWorkspace.addedSessions(rows)
        // A chat's settings may change without changing how it lists, like its access level.
        val changed = rows != chatRows || added != addedSessions
        chatRows = rows
        if (added != addedSessions) addedSessions = added
        val published =
            publish(
                CanonicalWorkspace.projects(spaces),
                active.map { row ->
                    val id = row.text("id")
                    // A session added to a chat works inside it, so the chat shows as working.
                    val states =
                        added.filter { it.threadId == id }.mapNotNull { live[it.id] } + listOfNotNull(live[id])
                    val status = listOf("awaitingInput", "working", "errored").firstOrNull { it in states }
                    CanonicalWorkspace.session(row).copy(status = status ?: live[id])
                },
                stored.map(CanonicalWorkspace::session),
            )
        if (!published && changed) listener.changed(this)
    }

    private fun publish(projects: List<Project>, chats: List<Session>, archived: List<Session>): Boolean {
        if (projects == this.projects && chats == this.chats && archived == this.archived) return false
        this.projects = projects
        this.chats = chats
        this.archived = archived
        listener.changed(this)
        return true
    }
}
