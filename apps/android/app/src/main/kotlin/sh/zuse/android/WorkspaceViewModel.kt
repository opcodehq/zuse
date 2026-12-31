package sh.zuse.android

import android.app.Application
import android.net.Uri
import android.provider.OpenableColumns
import android.util.Base64
import androidx.compose.runtime.*
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import java.util.UUID
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.emitAll
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flow
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody
import sh.zuse.core.*

@Serializable
sealed interface Source {
    @Serializable data class Device(val device: SavedDevice) : Source

    @Serializable data class Cloud(val chat: CloudChat) : Source

    @Serializable data class Computer(val device: RemoteEnvironment) : Source
}

data class Patch(
    val path: String,
    val lines: List<DiffLine>,
    val mode: String,
    val truncated: Boolean,
    val error: String?,
)

class WorkspaceViewModel(application: Application) : AndroidViewModel(application) {
    private val app
        get() = getApplication<ZuseApplication>()

    /** Every chat's panes, saved between launches. */
    val panes = ChatPaneStore(application, viewModelScope) { paneClient }
    val visuals = VisualStore(viewModelScope)

    private val vault
        get() = app.vault

    val account
        get() = app.account

    val projects = mutableStateListOf<Project>()
    val sessions = mutableStateListOf<Session>()
    val messages = mutableStateListOf<Message>()
    val devices = mutableStateListOf<SavedDevice>()
    val cloudChats = mutableStateListOf<CloudChat>()
    val computers = mutableStateListOf<RemoteEnvironment>()
    val archivedSessions = mutableStateListOf<Session>()
    var archivesLoading by mutableStateOf(false)
        private set

    var chatActionBusy by mutableStateOf(false)
        private set

    val canManageChats: Boolean
        get() = connected && rpc?.canonical == true

    val models = mutableStateListOf<ModelChoice>()
    /** The open computer's agents and their models. */
    val catalog = mutableStateListOf<ModelProvider>()
    /** What cloud chats' next messages run on; a cloud computer refuses changes to a chat. */
    private var cloudChoices = CloudChatChoices()
    private var modelChange: Job? = null
    /** Follow-ups waiting for the agent to finish its turn, as the chat's computer keeps them. */
    var queue by mutableStateOf(MessageQueue())
        private set
    /** The open cloud chat's messages and settings, as the server's records last said. */
    private var conversation by mutableStateOf<CloudConversation?>(null)
    /** The open cloud chat's transcript as the server keeps it, until its computer answers. */
    private var cloudRead: CloudRead? = null
    private var cloudJob: Job? = null

    /** The cloud takes the open chat's messages itself, whether or not its computer is there. */
    val cloudTakesMessages: Boolean
        get() = source is Source.Cloud

    /** The open cloud chat's messages on their way to the server, and those it refused. */
    private val outboxRows = mutableStateListOf<OutboxRow>()

    private fun shownIds(): HashSet<String> {
        val shown = HashSet<String>()
        messages.takeLast(500).forEach { row ->
            shown.add(row.id)
            row.content.text("_entryId")?.let(shown::add)
        }
        return shown
    }

    /** Sent from here and not answered yet: shown once, until the server or the transcript has it. */
    val sendingMessages: List<OutboxRow>
        get() {
            if (outboxRows.none { it.refusal == null }) return emptyList()
            val shown = shownIds()
            return outboxRows.filter { it.refusal == null && it.body.isNotEmpty() && it.messageId !in shown && conversation?.has(it.messageId) != true }
        }

    /** How many messages were sent from the composer: the chat shows its end for each. */
    var sends by mutableStateOf(0)
        private set

    /** What the server refused: back in the composer, with why. */
    val refusedMessages: List<OutboxRow>
        get() = outboxRows.filter { it.refusal != null }

    /**
     * What the server has for the chat's computer and the transcript doesn't show yet, from here or
     * from another device.
     */
    val recordedMessages: List<MessageRecord>
        get() {
            val records = conversation?.records.orEmpty().filter { it.onItsWay }
            if (records.isEmpty() || launchMessage != null) return emptyList()
            val shown = shownIds()
            return records.filter { it.messageId !in shown }
        }

    /** What is said under a message: that it ran on the chat's own settings instead of those it named. */
    fun noteUnder(messageId: String): String? =
        MessageCodes.settingsKept.takeIf { conversation?.settingsKept?.contains(messageId) == true }

    /**
     * The transcript with the messages that never ran where they were sent, and those sent since
     * the last turn began. The one a new chat was started with is shown by the chat itself.
     */
    private val placed: Pair<List<Message>, List<MessageRecord>> by derivedStateOf {
        val rows = messages.toList()
        val ended = conversation?.endedUnrun(rows).orEmpty().filterNot(::launches)
        val (woven, after) = TranscriptTimeline.placing(ended.map { it.endedMessage() }, rows)
        woven to ended.takeLast(after.size)
    }

    private fun launches(record: MessageRecord): Boolean = record.origin == "launch" && launchMessage != null

    /** The open chat's transcript as it shows. */
    val shownMessages: List<Message>
        get() = placed.first

    /**
     * What the server has and the transcript doesn't show, after it: on its way, or ended without
     * running. One nobody wrote is here only for why it needs a person.
     */
    val recordRows: List<MessageRecord>
        get() =
            (recordedMessages + placed.second)
                .filter { it.shownWords != null || it.personNotice != null }
                .sortedBy { it.acceptedAt }

    /** A message that ended without ever running, by its id. */
    fun endedUnrun(messageId: String): MessageRecord? =
        conversation?.records?.firstOrNull { it.messageId == messageId && it.endedUnrun && !hasRow(it) }

    /** Whether the open chat's transcript has a message. */
    fun hasRow(record: MessageRecord): Boolean =
        messages.any { it.id == record.messageId || it.content.text("_entryId") == record.messageId }

    /**
     * The messages that ended without anybody having dealt with it, but for those that show in the
     * chat with why they ended.
     */
    val messageNotices: List<MessageRecord>
        get() =
            if (activeTurnId != null) emptyList()
            else conversation?.notices.orEmpty().filter { !it.endedUnrun || launches(it) || hasRow(it) }

    /** Queued messages being steered, sent or removed. */
    val actingOnQueue = mutableStateListOf<String>()
    val branches = mutableStateListOf<Branch>()
    val patches = mutableStateListOf<Patch>()
    val pending = mutableStateListOf<PendingMessage>()
    val attachments = mutableStateListOf<JsonElement>()
    val respondedUi = mutableStateListOf<String>()
    val uiDrafts = mutableStateMapOf<String, Map<String, JsonElement>>()
    var interactions by mutableStateOf<List<JsonElement>>(emptyList())
        private set

    var selectedProject by mutableStateOf<Project?>(null)
        private set

    var selectedSession by mutableStateOf<Session?>(null)
        private set

    var source by mutableStateOf<Source?>(null)
        private set

    var status by mutableStateOf("Not connected")
    /** The open link's route: the shared computer connection's, or the focused one's own. */
    val linkRoute: PairedRouteStatus?
        get() = sharedConnection()?.route ?: ownRoute

    private var ownRoute by mutableStateOf<PairedRouteStatus?>(null)

    var connected by mutableStateOf(false)
        private set

    var synced by mutableStateOf(false)
        private set

    var signedIn by mutableStateOf(false)
        private set

    var error by mutableStateOf<String?>(null)

    /** The last connection failure, shown quietly while reconnecting rather than as an error. */
    var connectionIssue by mutableStateOf<String?>(null)
        private set

    /** Whether the open computer dropped and is being retried, which is worth a small banner. */
    val reconnecting: Boolean
        get() =
            source != null &&
                !cloudTakesMessages &&
                ((!connected &&
                    (status.startsWith("Reconnecting") || status.startsWith("Offline"))) ||
                    // The link is resuming its session over a new socket.
                    (connected && linkRoute?.state == "reattaching"))

    /** A failed new-chat request, shown on the new chat sheet only. */
    var createError by mutableStateOf<String?>(null)
    var busy by mutableStateOf(false)
        private set

    var sending by mutableStateOf(false)
        private set

    var uploading by mutableStateOf(false)
        private set

    var paging by mutableStateOf(false)
        private set

    var cloudLoading by mutableStateOf(false)
        private set

    var diffLoading by mutableStateOf(false)
        private set

    var inputsReady by mutableStateOf(false)
        private set

    /** The open chat's text field takes text: also while the chat is read again after a dropped connection. */
    var canType by mutableStateOf(false)
        private set

    var draft by mutableStateOf("")
        private set

    var olderSequence by mutableStateOf<Long?>(null)
        private set

    var activeTurnId by mutableStateOf<String?>(null)
        internal set

    var pairingLink by mutableStateOf<String?>(null)

    /** The chat reselected when the app started, which phones should not jump into. */
    var restoredAtLaunch: String? = null
        private set

    private var launching = true
    /** Observable, so followers like the Intern store notice a replaced connection. */
    private var rpc by mutableStateOf<RpcClient?>(null)

    /** [rpc] belongs to a saved computer's connection, which outlives switching chats. */
    private var rpcShared = false

    /** Lets go of the focused connection; a shared one stays open for its computer. */
    private fun releaseRpc() {
        val client = rpc ?: return
        rpc = null
        if (!rpcShared) client.close()
        rpcShared = false
    }

    /** The focused connection stopped working: replace it, through its computer when shared. */
    private fun dropRpc() {
        val client = rpc ?: return
        if (rpcShared) {
            rpc = null
            rpcShared = false
            sharedConnection()?.takeIf { it.client === client }?.reopen()
        } else {
            rpc = null
            client.close()
        }
    }

    /** Browse reads share the active connection; callers cancel them when leaving a tab. */
    suspend fun browseSnapshot(method: String): JsonElement {
        val client = rpc?.takeIf { it.canonical }
            ?: throw ClientException("Connect a computer to browse its workspace.")
        return client.stream(method).first()
    }

    suspend fun browseCall(method: String, payload: JsonObject = obj()): JsonElement {
        val client = rpc?.takeIf { it.canonical }
            ?: throw ClientException("Connect a computer to browse its workspace.")
        return client.call(method, payload)
    }

    /** A live read on the active connection, with a payload; collectors cancel it by leaving. */
    fun browseStream(method: String, payload: JsonObject = obj()): Flow<JsonElement> = flow {
        val client = rpc?.takeIf { it.canonical }
            ?: throw ClientException("Connect a computer to browse its workspace.")
        emitAll(client.stream(method, payload))
    }

    /** The open computer's pull requests, read through its own GitHub CLI. */
    val pullRequests = PullRequestStore(this)

    /** What other apps shared, on its way into a chat. */
    val progress
        get() = app.progress

    val homeWidgets
        get() = app.homeWidgets

    val sharing = Sharing(this, app.shares, viewModelScope)

    /** The open computer's Interns, their issues and Drive, and the commands that change them. */
    val interns = InternStore(this)

    private var connectionJob: Job? = null
    private var timelineJob: Job? = null
    private var diffJob: Job? = null
    private var inputJob: Job? = null
    private var draftRevision = 0L
    /** The saved draft's revision when this last read or wrote it: what the outbox gave back since is newer. */
    private var savedDraftRevision = 0L
    private var formRevision = 0L
    private var flushRequested = false
    private val requestedRetries = HashSet<String>()
    private var checkpointJob: Job? = null
    private var generation = UUID.randomUUID()
    private var sessionGeneration = UUID.randomUUID()
    private var transcript = Transcript()
    private val rowIndices = HashMap<String, Int>()
    private var foreground = true

    private fun uuid() = UUID.randomUUID().toString()

    private val cloud
        get() = CloudClient(
            BuildConfig.API_URL,
            account::token,
            allowLoopbackHttp = BuildConfig.DEBUG && BuildConfig.DEPLOYMENT_PROFILE == "staging",
            // The workspace picked on this phone: a token's org_id claim is not a choice to work there.
            organizationId = account.workspace.organizationId,
        )

    private fun identity(): String =
        when (val source = source) {
            is Source.Device -> "device:${source.device.id}"
            is Source.Cloud -> "${account.identity}|workspace:${source.chat.workspaceId}"
            is Source.Computer -> "${account.identity}|computer:${source.device.environmentId}"
            null -> "disconnected"
        }

    val conversationKey: String
        get() = "${identity()}|${selectedSession?.id.orEmpty()}"

    /** The open chat and its pages: switching between its sessions keeps it. */
    val chatKey: String
        get() = "${identity()}|${pagerChat?.id.orEmpty()}"

    private fun archiveKey(session: Session) = "${identity()}|${session.id}"

    /** The reasoning level picked in the open chat, sent with its next messages. */
    var selectedModelOptions: Map<String, String>
        get() = selectedSession?.let { sessionModelOptions[archiveKey(it)] ?: savedLevel(it) }.orEmpty()
        set(value) {
            selectedSession?.let { sessionModelOptions[archiveKey(it)] = value }
        }

    private val sessionModelOptions = mutableStateMapOf<String, Map<String, String>>()

    /** The level a cloud chat is saved with, while it shows the model that level is for. */
    private fun savedLevel(session: Session): Map<String, String>? {
        if (source !is Source.Cloud) return null
        val saved = conversation?.settings?.settings ?: return null
        if (saved.text("harness") != session.providerId || saved.text("model") != session.model) return null
        return saved.text("reasoning")?.let { mapOf("reasoning" to it) }
    }

    fun handleLink(uri: Uri) {
        if (uri.host == "chat") {
            uri.lastPathSegment?.let { openChatLink(it, waits = uri.query == "waits") }
            return
        }
        if (uri.host == "widget") return app.homeWidgets.open(uri)
        if (uri.host == "fixture" && BuildConfig.DEBUG) {
            val address = uri.getQueryParameter("address") ?: return
            require(java.net.URI(address).host in listOf("127.0.0.1", "localhost"))
            connect(Source.Device(SavedDevice(uuid(), uri.getQueryParameter("name") ?: "Local test fixture", address, "")))
            return
        }
        if (uri.host == "preview" && BuildConfig.DEBUG) {
            loadPreview(uri.getQueryParameter("large") == "true", uri.getQueryParameter("widgets") == "true")
            uri.getQueryParameter("progress")?.let { chats ->
                signedIn = true
                viewModelScope.launch { app.progress.showSamples(chats.toInt()) }
            }
            return
        }
        if (uri.host == "auth")
            action {
                account.callback(uri)
                signedIn = account.signedIn
                startOutbox()
                refreshCloud()
                app.progress.refresh()
            }
        else pairingLink = uri.toString()
    }

    private fun loadPreview(large: Boolean, widgets: Boolean) {
        if (!BuildConfig.DEBUG) return
        disconnect()
        usageSamples = UsageSamples.computers
        viewModelScope.launch { usage.showSamples() }
        val project = Project("preview-project", "zuse")
        val session =
            Session(
                "preview-session",
                project.id,
                "Build something worth using",
                "claude",
                "Sonnet 5.5",
            )
        projects.add(project)
        selectedProject = project
        sessions.add(session)
        selectedSession = session
        status = "Preview · sample data"
        // A cloud chat sits in the list like any other, marked only by its icon.
        cloudChats.clear()
        cloudChats.add(
            CloudChat(
                "preview-workspace",
                project.id,
                "preview-cloud-chat",
                "preview-cloud-session",
                title = "Run the nightly benchmarks",
                repositoryDisplayName = "zuse",
                state = "ready",
                runtimeState = "idle",
            )
        )
        // Archived samples so the list's archive filter has something to show.
        computerInboxes["device:preview"] =
            ComputerInbox(
                Source.Device(SavedDevice("preview", "Demo computer", "", "")),
                "Demo computer",
                listOf(project),
                archived =
                    listOf(
                        Session("preview-archived-1", project.id, "Migrate the settings store", "claude", "Sonnet 5.5"),
                        Session("preview-archived-2", project.id, "Try a denser chat list", "claude", "Sonnet 5.5"),
                    ),
                reachable = true,
            )
        inputsReady = true
        canType = true
        val samples =
            listOf(
                Message(
                    "user",
                    session.id,
                    "user",
                    obj(
                        "_tag" to "text".json(),
                        "text" to "Tighten the chat layout and keep the composer compact.".json(),
                    ),
                ),
                Message(
                    "assistant",
                    session.id,
                    "assistant",
                    obj(
                        "_tag" to "text".json(),
                        "text" to
                            "I’ll follow the mobile app’s spacing, simplify the header, and keep the composer small until you start typing."
                                .json(),
                    ),
                ),
                previewTool("t1", session.id, "readFile", "path", "src/composer.tsx"),
                previewTool("t2", session.id, "search", "pattern", "useComposerHeight"),
                previewTool("t3", session.id, "editFile", "path", "src/composer.tsx"),
                previewTool("t4", session.id, "exec", "command", "pnpm test composer", output = "12 passed"),
                previewTool("t5", session.id, "exec", "command", "pnpm lint", error = true, output = "error  Unexpected any"),
                Message(
                    "result",
                    session.id,
                    "assistant",
                    obj(
                        "_tag" to "text".json(),
                        "text" to
                            "### Updated\n\n- Native controls and keyboard behavior\n- A paged, recycling conversation\n- Your devices, one tap away\n\n```kotlin\nComposer(expanded = focused)\n```\n\nReady to review the changes?"
                                .json(),
                    ),
                ),
            )
        val rows =
            if (large)
                (0 until 10_000).map { index ->
                    Message(
                        "row-$index",
                        session.id,
                        if (index % 3 == 0) "user" else "assistant",
                        obj(
                            "_tag" to "text".json(),
                            "text" to
                                "Message $index · Native transcript performance fixture.".json(),
                        ),
                    )
                }
            else if (widgets) {
                app.homeWidgets.showSamples()
                WidgetSamples.messages(session.id)
            } else samples
        transcript = Transcript()
        transcript.restore(rows)
        rebuildRows()
    }

    fun signIn(open: (Uri) -> Unit) = action { open(account.authorize()) }

    fun signOut() = action { clearAccount() }

    private suspend fun clearAccount() {
        app.progress.signOut()
        app.homeWidgets.forget { it == WidgetShelf.CLOUD || it.startsWith("computer:") }
        app.outbox.stop()
        if (source is Source.Cloud || source is Source.Computer) disconnect()
        val identity = account.identity
        // The account's chats as kept on this phone, as iPhone erases its archives on signing out.
        // Launch intents stay, and so do directly paired computers' chats.
        val conversations: (String) -> Boolean = { record ->
            (record.startsWith("archive:") || record.startsWith("history:") || record.startsWith("last-session:") ||
                record.startsWith("cloud-catalog:")) &&
                record.contains(identity.substringBeforeLast('|') + "|")
        }
        val legacyConversations = accountLegacyRecords().filter(conversations)
        account.signOut()
        hydratedCatalog = null
        accountWorkspaces.clear()
        workspacesLoadedAt = null
        startedSessions.clear()
        forgetLaunches()
        // Signing out erases what was cached for the account, as on iPhone.
        vault.write(catalogCacheKey(identity), null)
        signedIn = false
        cloudChoices = CloudChatChoices()
        vault.write("cloud-chat-choices", null)
        NewChatMemory.erase()
        sharing.signedOut()
        cloudChats.clear()
        pendingCloudActions.clear()
        cloudRequestsBusy.clear()
        cloudPoll?.cancel()
        computers.clear()
        // Nothing of the account stays connected or listed.
        cloudConnections.values.forEach { it.close() }
        cloudConnections.clear()
        syncConnections()
        AccountPictures.clear(app)
        vault.wipeAccount(conversations, legacyConversations)
    }

    var deletingAccount by mutableStateOf(false)
        private set

    /** The records that belong to the signed-in account, as iPhone erases them on signing out. */
    private fun accountRecords(identity: String): (String) -> Boolean = { record ->
        // Also what older versions kept under the token's organization rather than "personal".
        record.contains(identity.substringBeforeLast('|') + "|") ||
            record.startsWith("catalog:computer:") ||
            record.startsWith("cloud-intent:") ||
            record in setOf("account", "oauth", "cloud-chat-choices")
    }

    /**
     * The account's records as older versions named them, for the vault to adopt into its index:
     * file names are one-way hashes, so a record from before the index is only known by a name
     * worked out here. Whatever isn't named stays, as it could be a directly paired computer's.
     */
    private suspend fun accountLegacyRecords(): Set<String> {
        val names = mutableSetOf("account", "oauth", "cloud-chat-choices")
        if (!account.signedIn) return names
        val identities = listOfNotNull(account.identity, account.formerIdentity()).distinct()
        val places =
            (computers.map { it.environmentId } + devices.mapNotNull { it.environmentId }).distinct().map {
                "computer:$it"
            }
        val placeChats =
            places.associateWith { place ->
                val saved =
                    runCatching {
                            vault.read("catalog:$place")?.let(WireJson::parseToJsonElement)?.field("chats")
                                ?.decode<List<Session>>()
                        }
                        .getOrNull()
                        .orEmpty()
                val live = connections[place]?.let { it.chats + it.archived + it.addedSessions }.orEmpty() +
                    computerInboxes[place]?.let { it.chats + it.archived }.orEmpty()
                (saved + live).map { it.id }.distinct()
            }
        places.forEach { names += "catalog:$it" }
        for (identity in identities) {
            names += listOf("cloud-catalog:$identity", "cloud-intent:$identity:launch", "cloud-intent:$identity:repository")
            for (chat in cloudChats) {
                val place = "$identity|workspace:${chat.workspaceId}"
                names += listOf("last-session:$place", "cloud-intent:$identity:lifecycle:${chat.workspaceId}")
                names += "chat-create:$identity:${chat.projectId}"
                (listOf(chat.sessionId, chat.initialSessionId, chat.chatId) + startedSessions.map { it.id })
                    .distinct()
                    .forEach { names += listOf("archive:$place|$it", "history:$place|$it") }
            }
            for ((computer, chats) in placeChats) {
                val place = "$identity|$computer"
                names += "last-session:$place"
                chats.forEach { names += listOf("archive:$place|$it", "history:$place|$it") }
            }
        }
        return names
    }

    var accountDeletionFailure by mutableStateOf<String?>(null)
        private set

    /** Set once the server accepted a deletion, until its notice is dismissed. */
    var accountDeleted by mutableStateOf(false)

    /**
     * Asks the server to delete the account, then clears it from this phone: signs out and wipes
     * everything stored for it, keeping only computers paired directly. Leaves everything as it
     * was when the server didn't accept.
     */
    fun deleteAccount() {
        if (deletingAccount || !signedIn) return
        deletingAccount = true
        accountDeletionFailure = null
        viewModelScope.launch {
            try {
                cloud.deleteAccount()
            } catch (cancelled: CancellationException) {
                deletingAccount = false
                throw cancelled
            } catch (failure: Throwable) {
                accountDeletionFailure = failure.message ?: "The account could not be deleted. Try again."
                deletingAccount = false
                return@launch
            }
            try {
                val scoped = accountRecords(account.identity)
                val legacy = accountLegacyRecords()
                clearAccount()
                vault.wipeAccount(scoped, legacy)
                accountDeleted = true
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Throwable) {
                error = failure.message ?: "Signing out failed. Try again."
            } finally {
                deletingAccount = false
            }
        }
    }

    fun refreshCloud() = action { refreshCloudNow() }

    /** Workspaces whose pause, wake, archive or restore is being asked for. */
    val cloudRequestsBusy = mutableStateListOf<String>()

    /** Workspaces with an action sent whose outcome isn't confirmed, so it can be repeated as is. */
    val pendingCloudActions = mutableStateMapOf<String, CloudWorkspaceAction>()

    private var cloudPoll: Job? = null

    private fun cloudActionKey(workspaceId: String) = "cloud-intent:${account.identity}:lifecycle:$workspaceId"

    /** The account's cloud chats and computers as last loaded, so they show at launch. */
    private fun catalogCacheKey(identity: String) = "cloud-catalog:$identity"

    /** The account whose cached catalog is on screen, so it is read once per sign-in. */
    private var hydratedCatalog: String? = null

    /** The account's workspaces as last listed, those it can open chats in. */
    val accountWorkspaces = mutableStateListOf<AccountWorkspace>()

    /** Why the workspaces couldn't be listed, when they couldn't. */
    var workspacesProblem by mutableStateOf<String?>(null)
        private set

    private var workspacesLoadedAt: Long? = null

    fun refreshWorkspaces() = action {
        // Moved to another workspace: its chats replace the ones that went with the last.
        if (refreshWorkspacesNow()) refreshCloudNow()
    }

    /**
     * Lists the account's workspaces again. When the selected one can't be opened any more, moves
     * to another and returns true. A list that didn't load changes nothing.
     */
    private suspend fun refreshWorkspacesNow(): Boolean {
        if (!signedIn) return false
        val owner = account.identity
        val listed =
            try {
                cloud.accountWorkspaces()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                if (owner == account.identity) workspacesProblem = failure.message ?: "Couldn’t read your workspaces."
                return false
            }
        if (owner != account.identity || !signedIn) return false
        workspacesProblem = null
        workspacesLoadedAt = android.os.SystemClock.elapsedRealtime()
        accountWorkspaces.clear()
        accountWorkspaces.addAll(listed.filter { it.canOpen })
        // Compared after the request: another workspace may have been picked meanwhile.
        val previous = account.workspace
        val next = AccountWorkspace.choose(listed, previous.id)
        if (next.id == previous.id) {
            account.settle(next)
            return false
        }
        leaveWorkspaceFor(next)
        // The personal space moving into a workspace of its own isn't a loss to report.
        if (!previous.isPersonal) {
            val name = account.displayName
            error = "You can’t open ${previous.title(name)} any more. Showing ${next.title(name)}."
        }
        return true
    }

    /** Works in another workspace: its cloud chats replace this one's. Computers stay connected. */
    fun selectWorkspace(next: AccountWorkspace) = action {
        if (!signedIn || next.id == account.workspace.id) return@action
        leaveWorkspaceFor(next)
        refreshCloudNow()
    }

    private suspend fun leaveWorkspaceFor(next: AccountWorkspace) {
        // Leaving the chat keeps its draft; it belongs to the workspace being left.
        if (source is Source.Cloud) disconnect()
        hydratedCatalog = null
        cloudChats.clear()
        pendingCloudActions.clear()
        cloudRequestsBusy.clear()
        account.settle(next)
    }

    private suspend fun refreshCloudNow() {
        // A load under way notices a switched workspace and starts over for it.
        if (!signedIn || cloudLoading) return
        cloudLoading = true
        try {
            // With nothing picked yet, the list decides which workspace to load.
            if (!account.workspaceSettled) refreshWorkspacesNow()
            else if (workspacesLoadedAt.let { it == null || android.os.SystemClock.elapsedRealtime() - it > 300_000 })
                refreshWorkspaces()
            do {
                val epoch = account.cloudIdentity
                loadCloud(epoch)
            } while (signedIn && epoch != account.cloudIdentity)
        } finally {
            cloudLoading = false
        }
        pollCloudWhileChanging()
    }

    /** Computers removed from the account while its list was being loaded, which may still have them. */
    private val unlinked = mutableSetOf<String>()

    private suspend fun loadCloud(epoch: String) {
        // What the account had last time shows at once, while the cloud is asked again.
        if (hydratedCatalog != epoch) {
            val cached =
                runCatching { vault.read(catalogCacheKey(epoch))?.let(WireJson::parseToJsonElement) }
                    .getOrNull()
            if (epoch != account.cloudIdentity || !signedIn) return
            if (cached != null) {
                cloudChats.clear()
                cloudChats.addAll(
                    runCatching { cached.field("chats").decode<List<CloudChat>>() }.getOrNull().orEmpty()
                )
                // Computers are the account's; switching workspaces doesn't go back to older ones.
                if (computers.isEmpty()) {
                    computers.addAll(
                        runCatching { cached.field("environments").decode<List<RemoteEnvironment>>() }
                            .getOrNull()
                            .orEmpty()
                    )
                    syncConnections()
                }
            }
            hydratedCatalog = epoch
        }
        unlinked.clear()
        supervisorScope {
            // Archived ones too: the list's archive filter shows them, ready to restore.
            val chats = async { runCatching { cloud.chats(CloudChatScope.All) } }
            val environments = async { runCatching { cloud.environments() } }
            val loadedChats = chats.await()
            val loadedEnvironments = environments.await()
            if (epoch != account.cloudIdentity || !signedIn) return@supervisorScope
            loadedChats
                .onSuccess {
                    cloudChats.clear()
                    cloudChats.addAll(it)
                }
                .onFailure {
                    // Perhaps no longer a member here: the list says so, and which workspace to
                    // use instead.
                    val moved =
                        it is HttpRequestFailure && it.code == "access-unavailable" && refreshWorkspacesNow()
                    if (moved || epoch != account.cloudIdentity) return@supervisorScope
                    error = it.message
                }
            loadedEnvironments
                .onSuccess {
                    computers.clear()
                    computers.addAll(it.filterNot { computer -> computer.environmentId in unlinked })
                    syncConnections()
                }
                .onFailure { error = it.message }
        }
        if (epoch != account.cloudIdentity) return
        // Taken now: another workspace may be picked while the intents below are read.
        val loaded = cloudChats.toList()
        val snapshot =
            obj(
                "chats" to WireJson.encodeToJsonElement(loaded),
                "environments" to WireJson.encodeToJsonElement(computers.toList()),
            )
        val pending = HashMap<String, CloudWorkspaceAction>()
        loaded.map { it.workspaceId }.distinct().forEach { id ->
            vault.read(cloudActionKey(id))?.let(WireJson::parseToJsonElement)?.let { intent ->
                CloudWorkspaceAction.of(intent.field("body").text("action"))?.let { pending[id] = it }
            }
        }
        if (epoch != account.cloudIdentity) return
        pendingCloudActions.keys.retainAll(pending.keys)
        pendingCloudActions.putAll(pending)
        runCatching { vault.write(catalogCacheKey(epoch), snapshot.toString()) }
    }

    /** A workspace starting, waking, pausing or archiving is read again until it settles. */
    private fun pollCloudWhileChanging() {
        if (cloudPoll?.isActive == true || cloudChats.none { it.isTransitioning }) return
        cloudPoll =
            viewModelScope.launch {
                var pause = 5_000L
                while (signedIn && cloudChats.any { it.isTransitioning }) {
                    delay(pause)
                    if (!foreground) continue
                    val before = error
                    try {
                        refreshCloudNow()
                        pause = 5_000L
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (_: Exception) {
                        pause = (pause * 2).coerceAtMost(30_000L)
                    }
                    // Polling stays quiet; a failure here isn't worth a message.
                    error = before
                }
            }
    }

    /**
     * Pauses, wakes, archives or restores a cloud chat's workspace. One action at a time: an
     * unconfirmed one has to be repeated before another. Pausing or archiving the open chat leaves
     * it first. True once the cloud confirmed it.
     */
    suspend fun controlCloud(chat: CloudChat, action: CloudWorkspaceAction): Boolean {
        if (!signedIn) {
            error = "Sign in to manage cloud workspaces."
            return false
        }
        if (action in listOf(CloudWorkspaceAction.Archive, CloudWorkspaceAction.Unarchive) && !chat.canArchive) {
            error = "Only the person who created this chat can ${if (action == CloudWorkspaceAction.Archive) "archive" else "restore"} it."
            return false
        }
        val id = chat.workspaceId
        if (id in cloudRequestsBusy) return false
        val epoch = account.cloudIdentity
        val client = cloud
        val key = cloudActionKey(id)
        cloudRequestsBusy.add(id)
        try {
            val body = obj("workspaceId" to id.json(), "action" to action.raw.json())
            val previous = vault.read(key)?.let(WireJson::parseToJsonElement)
            if (previous != null && previous.field("body") != body) {
                CloudWorkspaceAction.of(previous.field("body").text("action"))?.let { pendingCloudActions[id] = it }
                throw ClientException("A previous cloud action is unconfirmed. Retry it before choosing another action.")
            }
            val intent = vault.prepareIntent(key, body, idField = "commandId")
            pendingCloudActions[id] = action
            if (action.stopsWork && (source as? Source.Cloud)?.chat?.workspaceId == id) {
                persistDraft()
                disconnect()
            }
            client.control(id, action, requireNotNull(intent.text("commandId")))
            // Confirmed, whichever workspace is on screen by now.
            vault.write(key, null)
            pendingCloudActions.remove(id)
            if (epoch != account.cloudIdentity) return false
            refreshCloudNow()
            if (epoch != account.cloudIdentity) return false
            if (action == CloudWorkspaceAction.Resume)
                cloudChats.firstOrNull { it.workspaceId == id }?.let { openCloud(it) }
            return true
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            if (epoch == account.cloudIdentity) {
                // A refusal the cloud gave for certain needs nothing repeated.
                if (failure is HttpRequestFailure && failure.status in 400..499) {
                    vault.write(key, null)
                    pendingCloudActions.remove(id)
                }
                error = failure.message ?: "The cloud action failed. Try again."
            }
            return false
        } finally {
            cloudRequestsBusy.remove(id)
        }
    }

    fun requestCloudAction(chat: CloudChat, action: CloudWorkspaceAction) = action { controlCloud(chat, action) }

    /** The cloud chat a home-list row stands for. */
    fun cloudChat(row: ChatRow): CloudChat? =
        if (row.placeKey == CLOUD_PLACE) cloudChats.firstOrNull { it.chatId == row.chatId } else null

    /** Chats on one computer for the home list, kept current by its connection. */
    data class ComputerInbox(
        val target: Source,
        val label: String,
        val projects: List<Project> = emptyList(),
        val chats: List<Session> = emptyList(),
        val archived: List<Session> = emptyList(),
        /** Null while the first load is in flight. */
        val reachable: Boolean? = null,
    )

    val computerInboxes = mutableStateMapOf<String, ComputerInbox>()
    var inboxRefreshing by mutableStateOf(false)
        private set

    /** One persistent connection per saved computer, keyed like [places]. */
    val connections = mutableStateMapOf<String, ComputerConnection>()

    /**
     * The open cloud chat's workspace, connected and kept live the way a computer is. Only the one
     * in focus is kept: cloud chats are listed over the API and open on demand.
     */
    private val cloudConnections = mutableStateMapOf<String, ComputerConnection>()

    private fun cloudKey(chat: CloudChat) = "cloud:${chat.workspaceId}"

    /** Every connection there is, the saved computers' and the open cloud chat's. */
    private val allConnections: List<ComputerConnection>
        get() = connections.values + cloudConnections.values
    private var refreshJob: Job? = null
    private var backgroundJob: Job? = null
    private val catalogSaves = HashMap<String, Job>()

    /** Addresses each paired computer answered at, by device id. They hold no secrets. */
    val knownRoutes = mutableStateMapOf<String, List<ComputerRoute>>()

    /** The home list's place filter: a place key from [places], or null for every place. */
    var placeFilter by mutableStateOf<String?>(null)

    /** Linked computers already paired directly are listed once, as the paired computer. */
    private val linkedComputers: List<RemoteEnvironment>
        get() = SavedComputers.unpaired(computers, devices)

    /** The same computer on the account, for a paired one that is linked too. */
    private fun accountComputer(device: SavedDevice): RemoteEnvironment? =
        device.environmentId?.takeIf { signedIn }?.let { id -> computers.firstOrNull { it.environmentId == id } }

    /** Whether a paired computer is on the account too, so removing it can mean either or both. */
    fun onAccount(key: String): Boolean = deviceFor(key)?.let(::accountComputer) != null

    /** Entries that look like an older pairing or link of a connected computer, with its key. */
    val outdatedPlaces: Map<String, String>
        get() =
            SavedComputers.outdated(
                places.filter { it.first != CLOUD_PLACE }.map { (key, name) ->
                    ListedComputer(
                        key,
                        name,
                        deviceFor(key)?.let(SavedComputers::endpoint),
                        computerStatus(key).state == ComputerState.Connected,
                    )
                }
            )

    private fun placeKey(target: Source): String =
        when (target) {
            is Source.Device -> "device:${target.device.id}"
            is Source.Computer -> "computer:${target.device.environmentId}"
            is Source.Cloud -> CLOUD_PLACE
        }

    private fun placeLabel(target: Source): String =
        when (target) {
            is Source.Device -> target.device.label
            is Source.Computer -> target.device.label ?: "Computer"
            is Source.Cloud -> "Zuse Cloud"
        }

    /** Everywhere a chat can run: paired computers, linked computers and Zuse Cloud. */
    val places: List<Pair<String, String>>
        get() =
            devices.map { "device:${it.id}" to it.label } +
                linkedComputers.map { "computer:${it.environmentId}" to (it.label ?: "Computer") } +
                (if (signedIn) listOf(CLOUD_PLACE to "Zuse Cloud") else emptyList())

    val usage = UsageStore(viewModelScope)

    /** The saved computers whose usage counts, each once even when it is listed twice. */
    val usageComputers: List<UsageComputer>
        get() {
            if (usageSamples.isNotEmpty()) return usageSamples
            val all =
                places.filter { it.first != CLOUD_PLACE }.map { (key, name) ->
                    val connection = connections[key]
                    val target = connection?.target
                    val environment =
                        when (target) {
                            is Source.Device -> target.device.environmentId
                            is Source.Computer -> target.device.environmentId
                            else -> null
                        }
                    UsageComputer(
                        environment ?: key,
                        name,
                        connection?.state ?: ComputerState.Idle,
                        connection?.takeIf { it.connected }?.client,
                    )
                }
            val best = all.sortedBy { it.client == null }.distinctBy { it.id }
            return all.filter { entry -> best.any { it === entry } }
        }

    private var usageSamples by mutableStateOf(emptyList<UsageComputer>())

    val sourceLabel: String
        get() = source?.let(::placeLabel) ?: "your computer"

    val currentPlace: String?
        get() = source?.let(::placeKey)

    /** Nothing to show chats from yet: no computer paired and not signed in. */
    val unconfigured: Boolean
        get() =
            devices.isEmpty() &&
                computers.isEmpty() &&
                !signedIn &&
                source == null &&
                !(BuildConfig.DEBUG && status.startsWith("Preview"))

    val activePlaceFilter: String?
        get() = placeFilter?.takeIf { key -> places.any { it.first == key } }

    /** Every chat the home list can show, from all computers and Zuse Cloud. */
    private var archiveFilterState by mutableStateOf(ArchiveFilter.Active)

    /** Active, archived or every chat on the home list. */
    var archiveFilter: ArchiveFilter
        get() = archiveFilterState
        set(value) {
            archiveFilterState = value
            // The open computer may not be saved; its archive loads over the open connection.
            if (value != ArchiveFilter.Active && computerInboxes.values.none { it.target == source })
                loadArchivedChats()
        }

    fun chatRows(): List<ChatRow> {
        val rows = mutableListOf<ChatRow>()
        /** What a chat was doing means nothing once its computer is out of reach, so [live] gates it. */
        fun add(
            target: Source,
            projects: List<Project>,
            chats: List<Session>,
            archived: Boolean = false,
            live: Boolean = false,
        ) {
            val key = placeKey(target)
            val label = placeLabel(target)
            // Intern conversations and their threads live under the Intern, not in a project.
            chats.filterNot { interns.keepsChat(it.id) }.forEach { chat ->
                val project =
                    projects
                        .firstOrNull { it.id == chat.projectId }
                        ?.takeIf { it.id != CanonicalWorkspace.PROJECTLESS }
                rows +=
                    ChatRow(
                        "$key|${chat.id}",
                        chat.id,
                        key,
                        label,
                        chat.projectId,
                        project?.name,
                        chat.title,
                        chat.preview,
                        if (live) ChatStatus.from(chat.status) else ChatStatus.Idle,
                        chat.branch,
                        ChatList.parseTime(chat.activityAt),
                        archived,
                        repositoryId = project?.repositoryId,
                        repository = project?.remoteRepository ?: project?.repositoryId,
                    )
            }
        }
        computerInboxes.values.forEach {
            add(it.target, it.projects, it.chats, live = it.reachable == true)
            add(it.target, it.projects, it.archived, archived = true)
        }
        val current = source
        if (current != null && current !is Source.Cloud && computerInboxes.values.none { it.target == current }) {
            add(current, projects, sessions, live = connected)
            add(current, projects, archivedSessions, archived = true)
        }
        if (current == null && BuildConfig.DEBUG && status.startsWith("Preview"))
            add(Source.Device(SavedDevice("preview", "Demo computer", "", "")), projects, sessions, live = true)
        cloudChats.forEach { chat ->
            val pendingAction = pendingCloudActions[chat.workspaceId]
            rows +=
                ChatRow(
                    "$CLOUD_PLACE|${chat.chatId}",
                    chat.chatId,
                    CLOUD_PLACE,
                    "Zuse Cloud",
                    chat.projectId,
                    chat.repositoryName,
                    chat.title,
                    status = ChatStatus.from(chat.runtimeState),
                    branch = chat.branch,
                    activityAt = chat.lastActivityAt,
                    archived = chat.isArchived,
                    // Joins the computer project checked out from the same repository.
                    repository = chat.repositoryIdentity,
                    note =
                        pendingAction?.let { "${it.title} pending" }
                            ?: chat.statusLabel.takeIf { chat.isTransitioning || chat.state == "failed" },
                )
        }
        return rows
    }

    fun isOpen(row: ChatRow): Boolean {
        val current = source
        return when {
            row.placeKey == CLOUD_PLACE -> (current as? Source.Cloud)?.chat?.chatId == row.chatId
            current == null -> selectedSession?.id == row.chatId
            else ->
                selectedSession?.id == row.chatId &&
                    (row.placeKey == placeKey(current) ||
                        computerInboxes.values.none { it.target == current })
        }
    }

    /**
     * Restores an archived chat on its computer over a short-lived connection, then opens it when
     * [open] is set. Works for any computer, not only the one that's open.
     */
    fun restoreChat(row: ChatRow, open: Boolean) {
        cloudChat(row)?.let { chat ->
            action {
                if (!controlCloud(chat, CloudWorkspaceAction.Unarchive) || !open) return@action
                archiveFilter = ArchiveFilter.Active
                // A workspace still coming back from the archive opens once it is ready.
                cloudChats.firstOrNull { it.workspaceId == chat.workspaceId }?.takeIf { !it.isArchived }?.let {
                    openCloud(it)
                }
            }
            return
        }
        val inbox = computerInboxes[row.placeKey]
        if (inbox == null) {
            // A chat on the open computer, which isn't in the saved list.
            val session = archivedSessions.firstOrNull { it.id == row.chatId } ?: return
            setChatArchived(session, false) {
                if (open) {
                    archiveFilter = ArchiveFilter.Active
                    selectedProject = projects.firstOrNull { it.id == session.projectId }
                    selectSession(session)
                }
            }
            return
        }
        restoreSavedChat(row, inbox, open)
    }

    private fun restoreSavedChat(row: ChatRow, inbox: ComputerInbox, open: Boolean) = chatAction {
        val session = inbox.archived.firstOrNull { it.id == row.chatId } ?: return@chatAction
        val client =
            if (source == inbox.target && connected && rpc?.canonical == true) null
            else if (connections[row.placeKey]?.client?.canonical == true) null
            else
                when (val target = inbox.target) {
                    is Source.Device -> deviceClient(target.device)
                    is Source.Computer ->
                        cloud.connectEnvironment(
                            target.device.environmentId,
                            withContext(Dispatchers.IO) { DeviceProof() }::sign,
                            target.device.canonicalAccount,
                        )
                    else -> throw ClientException("This chat can’t be restored here.")
                }
        try {
            val active =
                client
                    ?: rpc?.takeIf { source == inbox.target && connected }
                    ?: requireNotNull(connections[row.placeKey]?.client)
            CanonicalWorkspace(active).setArchived(session.id, false)
        } finally {
            client?.close()
        }
        computerInboxes[row.placeKey]?.let {
            computerInboxes[row.placeKey] =
                it.copy(chats = it.chats + session, archived = it.archived.filterNot { a -> a.id == session.id })
        }
        archivedSessions.removeAll { it.id == session.id }
        if (source == inbox.target && connected) loadSessions()
        if (open) {
            archiveFilter = ArchiveFilter.Active
            openInboxChat(inbox.target, session)
        }
    }

    /** Opens a home-list row on its computer, connecting to that computer when needed. */
    fun openChat(row: ChatRow) {
        newChatOpen = false
        if (row.placeKey == CLOUD_PLACE) {
            cloudChats.firstOrNull { it.chatId == row.chatId }?.let { openCloud(it) }
            return
        }
        val inbox = computerInboxes[row.placeKey]
        val session =
            inbox?.chats?.firstOrNull { it.id == row.chatId }
                ?: sessions.firstOrNull { it.id == row.chatId }
                ?: return
        if (inbox == null) {
            selectedProject = projects.firstOrNull { it.id == session.projectId }
            selectSession(session)
        } else openInboxChat(inbox.target, session)
    }

    /** Grows with each [showChat], so a chat that was already open is brought up too. */
    var chatsShown by mutableIntStateOf(0)
        private set

    /** Opens a chat from outside the lists, like a link or a share, and brings up its page. */
    fun showChat(row: ChatRow) {
        openChat(row)
        chatsShown++
    }

    /** Opens a chat by its id, once the lists have it: a link can start the app. */
    private fun openChatLink(chatId: String, waits: Boolean) = action {
        val row =
            withTimeoutOrNull(CHAT_LINK_WAIT_MS) {
                snapshotFlow { chatRows().firstOrNull { !it.archived && it.goesBy(chatId) } }.filterNotNull().first()
            }
        val card = if (row != null && waits && cloudChat(row) == null) leadCard(chatId) else null
        val lead = interns.lead
        if (card != null && lead != null) {
            interns.leadPicked = card.id
            interns.openConversation(lead)
            chatsShown++
        } else if (row != null) showChat(row)
        else {
            error = "That chat isn’t on this phone."
            sharing.chatMissing(chatId)
        }
    }

    /** The lead's card for a chat. A computer that can't say doesn't keep the chat closed for long. */
    private suspend fun leadCard(chatId: String): LeadCase? {
        fun card() = interns.leadCases.firstOrNull { it.chatId == chatId }
        withTimeoutOrNull(LEAD_WAIT_MS) { snapshotFlow { card() != null || interns.loaded }.first { it } }
        return card()
    }

    /** A cloud chat's computer and the server's pushes know it by its session. */
    private fun ChatRow.goesBy(id: String): Boolean {
        val cloud = cloudChat(this)
        return id == chatId || (cloud != null && (id == cloud.sessionId || id == cloud.initialSessionId))
    }

    /** The open chat, as the home list knows it; null on another of its sessions. */
    val openChatId: String?
        get() {
            val open = selectedSession?.id
            val chat = (source as? Source.Cloud)?.chat ?: return open
            return chat.chatId.takeIf { open == chat.sessionId }
        }

    /** Opens a chat that sits outside the project lists, like an Intern's conversation or thread. */
    fun openListedElsewhere(session: Session) {
        newChatOpen = false
        projects.firstOrNull { it.id == session.projectId }?.let { selectedProject = it }
        selectSession(session)
    }

    /** A new chat being written in the chat screen; nothing exists on a host until it is sent. */
    var newChatOpen by mutableStateOf(false)
        private set

    /** The first message of the new chat, kept when the new chat is left unsent. */
    var newChatPrompt by mutableStateOf("")

    /** A file picked for a new chat's first message; it goes to the computer when the chat starts. */
    data class NewChatFile(val id: String, val uri: Uri, val name: String, val mime: String)

    /** Files for the new chat's first message. They outlive switching computers. */
    val newChatFiles = mutableStateListOf<NewChatFile>()

    /** Clears a message that went through, unless it was changed since into another one. */
    fun newChatSent(message: String, files: List<String>) {
        if (newChatPrompt.trim() != message.trim() || newChatFiles.map { it.id } != files) return
        clearNewChat()
    }

    private fun clearNewChat() {
        newChatPrompt = ""
        newChatFiles.clear()
        sharing.newChatDone()
    }

    /** Files already on a computer, so a retry doesn't send them again. Keyed by computer and file. */
    private val newChatUploads = HashMap<String, JsonElement>()

    /** How far creating the new chat has come: "files" while they upload, then "chat". */
    var creatingStep by mutableStateOf<String?>(null)
        private set

    fun addNewChatFiles(uris: List<Uri>) = action {
        val added = withContext(Dispatchers.IO) {
            uris.map { uri ->
                val (name, mime) = describe(uri)
                NewChatFile(uuid(), uri, name, mime)
            }
        }
        newChatFiles.addAll(added)
    }

    fun removeNewChatFile(file: NewChatFile) {
        newChatFiles.remove(file)
        sharing.leftNewChat(file.id)
    }

    /** The computer keeps these until the chat that uses them starts, so they go first. */
    private suspend fun uploadNewChatFiles(client: RpcClient): List<JsonElement> {
        if (newChatFiles.isEmpty()) return emptyList()
        if (!client.canonical) throw ClientException("Update Zuse on your computer to add files to a new chat.")
        val scope = identity()
        return newChatFiles.toList().map { file ->
            newChatUploads["$scope|${file.id}"]
                ?: withContext(Dispatchers.IO) {
                    onThisPhone(file.uri) { CanonicalWorkspace(client).upload(it, file.name, file.mime) }
                }.also { newChatUploads["$scope|${file.id}"] = it }
        }
    }

    /** One folder on the open computer, for choosing a project to add. */
    suspend fun listFolders(path: String?): JsonElement {
        val client = rpc?.takeIf { it.canonical && connected }
            ?: throw ClientException("Update Zuse on your computer to add projects from your phone.")
        return client.call("ListFolders", if (path.isNullOrBlank()) obj() else obj("path" to path.json()))
    }

    /** Adds a folder on the open computer as a project and picks it for the new chat. */
    suspend fun addProject(path: String) {
        val client = rpc?.takeIf { it.canonical && connected }
            ?: throw ClientException("Connect to a computer first.")
        val epoch = generation
        val id = uuid()
        client.call(
            "Mutate",
            obj(
                "op" to "createSpace".json(),
                "spaceId" to id.json(),
                "deviceId" to client.call("EngineInfo").field("deviceId"),
                "path" to path.trim().json(),
            ),
        )
        val rows = CanonicalWorkspace(client).projects()
        if (epoch != generation) return
        projects.clear()
        projects.addAll(rows)
        val added = rows.firstOrNull { it.id == id }
            ?: Project(id, path.trimEnd('/').substringAfterLast('/'))
        selectedProject = added
        sessions.clear()
        loadSessions()
    }

    /** A new cloud chat on its way up: its machine, then its agent. */
    data class CloudLaunch(
        val workspaceId: String,
        val repository: String?,
        val agent: String?,
        val progress: CloudStartupProgress = CloudStartupProgress(null, repository, agent),
        /** One per failure, so an unanswered "Try again" can be repeated safely. */
        val retryId: String = UUID.randomUUID().toString(),
    )

    /** New cloud chats that aren't up yet, by session. */
    private val launches = mutableStateMapOf<String, CloudLaunch>()

    /** What each new cloud chat was started with, by session, shown until its transcript has it. */
    private val launchMessages = mutableStateMapOf<String, String>()

    /** The open cloud chat's start-up, until its machine and agent are up. */
    val cloudLaunch: CloudLaunch?
        get() = selectedSession?.takeIf { source is Source.Cloud }?.let { launches[it.id] }

    /** The first message the open cloud chat was started with, until its transcript has it. */
    val launchMessage: String?
        get() =
            selectedSession?.takeIf { source is Source.Cloud }?.let { launchMessages[it.id] }
                // Rows the transcript streams in one at a time can bring it before a rebuild does.
                ?.takeIf { messages.none { it.role == "user" } }

    /** The open cloud chat is up and its agent has the first message, before it answers. */
    val cloudThinking: Boolean
        get() =
            activeTurnId == null &&
                chatGone == null &&
                // Until a person acts, nobody is at work on it.
                conversation?.records.orEmpty().none { it.onItsWay && it.waitsForPerson } &&
                (recordedMessages.isNotEmpty() ||
                    (launchMessage != null && cloudLaunch?.progress?.finished != false && connectionIssue == null))

    /** Why the first message of a new cloud chat needs a person, when it does. */
    val launchNotice: String?
        get() =
            launchMessage?.let {
                conversation?.records.orEmpty().firstNotNullOfOrNull { record -> record.personNotice.takeIf { !record.queued } }
            }

    /** Set while the server says the open cloud chat is no longer there: what to say of it. */
    var chatGone by mutableStateOf<String?>(null)
        private set

    private var launchJob: Job? = null

    /**
     * Opens a cloud chat. [provisional] and [prompt] describe one that was just created, so it opens
     * at once on its first message (already carried in the create request) while its computer
     * boots in the background; the reply streams in under it once the runtime connects.
     */
    fun openCloud(
        chat: CloudChat,
        provisional: Session? = null,
        prompt: String = "",
        repository: String? = null,
        agent: String? = null,
    ) {
        val listed = cloudChats.firstOrNull { it.workspaceId == chat.workspaceId }
        when {
            !signedIn -> error = "Sign in to open cloud chats."
            // An action whose outcome isn't known is repeated before anything else.
            pendingCloudActions[chat.workspaceId] != null ->
                error = "Retry this workspace's pending cloud action before opening it."
            listed?.isArchived == true -> error = "Restore this workspace from Archived before opening it."
            else -> {
                val sessionId = chat.sessionId
                prompt.trim().takeIf { it.isNotEmpty() }?.let { launchMessages[sessionId] = it }
                val known = listed ?: chat
                // Also a chat started elsewhere, or before the app was last closed.
                if (
                    launches[sessionId] == null &&
                        (provisional != null || known.state in listOf("queued", "provisioning", "setup", "failed"))
                )
                    launches[sessionId] = CloudLaunch(chat.workspaceId, repository ?: known.repositoryName, agent)
                // Only someone who can continue the chat may wake its computer; its history reads without.
                connect(Source.Cloud(known), wake = !known.isViewOnly)
                // The chat goes on screen at once with what the list knows and its saved messages;
                // it fills in as its cloud computer wakes and connects.
                if (selectedSession == null)
                    selectSession(
                        provisional ?: Session(sessionId, known.projectId, known.title, providerId = "", model = "")
                    )
                if (launches[sessionId] != null) followLaunch(sessionId)
            }
        }
    }

    /** Watches a new cloud chat come up while it is on screen. */
    private fun followLaunch(sessionId: String) {
        launchJob?.cancel()
        launchJob =
            viewModelScope.launch {
                while (isActive) {
                    val launch = launches[sessionId] ?: return@launch
                    if (foreground && selectedSession?.id == sessionId && source is Source.Cloud) {
                        val row =
                            try {
                                cloud.workspace(launch.workspaceId)
                            } catch (cancelled: CancellationException) {
                                throw cancelled
                            } catch (_: Exception) {
                                null
                            }
                        if (row != null && launches[sessionId]?.workspaceId == launch.workspaceId) {
                            val progress = CloudStartupProgress(row, launch.repository, launch.agent)
                            if (progress.settled) {
                                launches.remove(sessionId)
                                return@launch
                            }
                            launches[sessionId]?.let { current ->
                                if (progress != current.progress) launches[sessionId] = current.copy(progress = progress)
                            }
                        }
                    }
                    // A failed start can still be fixed from somewhere else.
                    delay(if (launches[sessionId]?.progress?.failure != null) 10_000 else 2_000)
                }
            }
    }

    /** Starts the open cloud chat's machine again after it failed. */
    fun retryCloudStart() {
        val open = selectedSession?.id ?: return
        val launch = cloudLaunch ?: return
        val retry = launch.progress.retry ?: return
        launchJob?.cancel()
        var next = CloudLaunch(launch.workspaceId, launch.repository, launch.agent)
        launches[open] = next
        viewModelScope.launch {
            try {
                cloud.retryStart(launch.workspaceId, retry, launch.retryId)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                next = launch
                error = "Couldn’t start it again. Check your connection and try once more."
            }
            if (launches[open] == null) return@launch
            launches[open] = next
            if (selectedSession?.id != open) return@launch
            followLaunch(open)
            if (next.progress.failure == null) reconnect()
        }
    }

    /** Forgets every cloud chat's start-up and first message, as when signing out. */
    private fun forgetLaunches() {
        launchJob?.cancel()
        launches.clear()
        launchMessages.clear()
    }

    /** Ask the chat composer to take focus once, so a just-created chat keeps the keyboard up. */
    var focusComposer by mutableStateOf(false)

    /** The new chat page opens on Zuse Cloud: asked for, or a cloud chat was open. */
    var newChatStartsInCloud by mutableStateOf(false)
        private set

    fun openNewChat(inCloud: Boolean = false) {
        newChatStartsInCloud = signedIn && (inCloud || source is Source.Cloud)
        // A computer chat starts on a computer that answers; a cloud one needs none.
        if (!newChatStartsInCloud && !NewChatMemory.choices.cloud) prepareNewChat()
        createError = null
        newChatOpen = true
    }

    fun closeNewChat() {
        newChatOpen = false
        // Nothing left of what was being written.
        if (newChatPrompt.isBlank() && newChatFiles.isEmpty()) clearNewChat()
        createError = null
    }

    /**
     * Where a new chat should go: the filtered place, else the current computer when reachable,
     * else the first computer that is.
     */
    fun prepareNewChat() {
        val reachable = { key: String -> computerInboxes[key]?.reachable != false }
        val computersFirst = places.map { it.first }.filter { it != CLOUD_PLACE }
        val current = source?.takeIf { it !is Source.Cloud }?.let(::placeKey)
        val wanted =
            activePlaceFilter?.takeIf { it != CLOUD_PLACE }
                ?: current?.takeIf(reachable)
                ?: computersFirst.firstOrNull(reachable)
                ?: current
                ?: computersFirst.firstOrNull()
                ?: return
        if (current == wanted) return
        targetFor(wanted)?.let { connect(it) }
    }

    fun targetFor(placeKey: String): Source? =
        devices.firstOrNull { "device:${it.id}" == placeKey }?.let { Source.Device(it) }
            ?: linkedComputers
                .firstOrNull { "computer:${it.environmentId}" == placeKey }
                ?.let { Source.Computer(it) }

    fun openInboxChat(target: Source, session: Session) {
        if (source == target && connected) {
            selectedProject = projects.firstOrNull { it.id == session.projectId }
            selectSession(session)
        } else connect(target, initialSession = session)
    }

    /** Places whose chats could not be loaded on the last refresh. */
    val unreachablePlaces: List<String>
        get() =
            computerInboxes
                .filter { (key, inbox) ->
                    inbox.reachable == false && activePlaceFilter.let { it == null || it == key }
                }
                .values
                .map { it.label }

    fun refreshHome() {
        refreshComputers()
        if (signedIn) refreshCloud()
    }

    /**
     * Gives every saved computer its own connection and drops those no longer saved. Each one
     * reconnects by itself; nothing here polls.
     */
    fun syncConnections() {
        val targets =
            devices.map { "device:${it.id}" to (Source.Device(it) as Source) } +
                linkedComputers.map { "computer:${it.environmentId}" to (Source.Computer(it) as Source) }
        val wanted = targets.map { it.first }.toSet()
        connections.keys.filter { it !in wanted }.forEach { key ->
            connections.remove(key)?.close()
            catalogSaves.remove(key)?.cancel()
        }
        val preview = BuildConfig.DEBUG && status.startsWith("Preview")
        computerInboxes.keys.retainAll(wanted + if (preview) setOf("device:preview") else emptySet())
        targets.forEach { (key, target) ->
            val existing = connections[key]
            if (existing != null) {
                if (existing.target != target) existing.update(target)
                return@forEach
            }
            val connection =
                ComputerConnection(key, target, viewModelScope, ::dialComputer, connectionEvents)
            connection.eager = key == currentPlace
            connections[key] = connection
            computerInboxes[key] = ComputerInbox(target, placeLabel(target))
            viewModelScope.launch {
                runCatching {
                    vault.read("catalog:$key")?.let { WireJson.parseToJsonElement(it) }?.let { saved ->
                        connection.showSaved(
                            saved.field("projects").decode(),
                            saved.field("chats").decode(),
                        )
                    }
                }
            }
            if (foreground) connection.open()
        }
    }

    /** Pull to refresh: reopens computers that aren't connected and rereads older hosts' lists. */
    private fun refreshComputers() {
        syncConnections()
        if (connections.isEmpty()) return
        connections.values.forEach { it.refresh() }
        refreshJob?.cancel()
        inboxRefreshing = true
        refreshJob =
            viewModelScope.launch {
                try {
                    withTimeoutOrNull(15_000) {
                        while (connections.values.any { it.loading }) delay(200)
                    }
                } finally {
                    inboxRefreshing = false
                }
            }
    }

    /** A turn ended, which may have renamed its chat; only hosts without live lists need asking. */
    fun listsMayHaveChanged() {
        source?.let { connections[placeKey(it)] }?.takeIf { it.client?.canonical == false }?.refresh()
    }

    private suspend fun dialComputer(target: Source, dialing: ComputerConnection.Dialing): RpcClient =
        when (target) {
            is Source.Device ->
                accountComputer(target.device)
                    ?.takeIf { it.canonicalAccount }
                    ?.let { dialPaired(target.device, it, dialing) } ?: deviceClient(target.device, dialing.onRoute)
            is Source.Computer -> accountClient(target.device)
            is Source.Cloud ->
                cloud.connect(target.chat.workspaceId, wakeIfPaused = dialing.wake, progress = { dialing.onProgress() })
        }

    private suspend fun accountClient(computer: RemoteEnvironment): RpcClient =
        cloud.connectEnvironment(
            computer.environmentId,
            withContext(Dispatchers.IO) { DeviceProof() }::sign,
            computer.canonicalAccount,
        )

    /**
     * The pairing first, then the account route to the same computer. The pairing gets a head start
     * rather than all the time there is: away from home its addresses only go unanswered.
     */
    private suspend fun dialPaired(
        device: SavedDevice,
        linked: RemoteEnvironment,
        dialing: ComputerConnection.Dialing,
    ): RpcClient {
        var direct = true
        val failure =
            try {
                return withTimeout(if (device.ssh == null) DIRECT_BEFORE_ACCOUNT_MS else SSH_BEFORE_ACCOUNT_MS) {
                    deviceClient(device) { if (direct) dialing.onRoute(it) }
                }
            } catch (late: TimeoutCancellationException) {
                late
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Throwable) {
                failure
            }
        // What the given-up link still reports no longer matters.
        direct = false
        dialing.onProgress()
        try {
            // The connection checks that the computer it reaches is this one.
            return accountClient(linked).also { dialing.onRoute(PairedRouteStatus.account) }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Throwable) {
            // The pairing's own answer says more; one that was only slow gets the time it needs.
            if (failure !is TimeoutCancellationException) throw failure
        }
        dialing.onProgress()
        return deviceClient(device, dialing.onRoute)
    }

    private val connectionEvents =
        object : ComputerConnection.Listener {
            override fun changed(connection: ComputerConnection) {
                val key = connection.key
                if (cloudConnections[key] === connection) return cloudListsChanged(connection)
                if (connections[key] !== connection) return
                computerInboxes[key] =
                    ComputerInbox(
                        connection.target,
                        placeLabel(connection.target),
                        connection.projects,
                        connection.chats,
                        connection.archived,
                        connection.reachable,
                    )
                // Titles are named by the host after the first reply.
                val open = selectedSession
                if (source?.let(::placeKey) == key && open != null)
                    connection.chats
                        .firstOrNull { it.id == open.id && (it.title != open.title || it.account != open.account) }
                        ?.let { selectedSession = open.copy(title = it.title, account = it.account) }
                if (connection.connected) saveCatalog(connection)
            }

            override fun connected(connection: ComputerConnection) {
                if (!connection.isCloud) {
                    markSeen(connection.key)
                    connection.client?.let {
                        app.progress.connected(it)
                        app.homeWidgets.connected(connection.key, it)
                    }
                }
            }

            override fun lastConnected(connection: ComputerConnection) {
                markSeen(connection.key)
            }

            override fun failed(connection: ComputerConnection, failure: Throwable) {
                failure.message?.let { failures[connection.key] = it }
            }

            override fun routed(connection: ComputerConnection, route: PairedRouteStatus) {
                val device = (connection.target as? Source.Device)?.device ?: return
                if (connection.tunnelled || route.routes.isEmpty()) return
                val remembered = route.routes.map { it.remembered }.distinct()
                if (knownRoutes[device.id]?.toSet() == remembered.toSet()) return
                knownRoutes[device.id] = remembered
                val snapshot = knownRoutes.toMap()
                viewModelScope.launch {
                    runCatching { vault.write("computer-routes", WireJson.encodeToString(snapshot)) }
                }
            }
        }

    /** Keeps a computer's lists so the next launch shows them before it answers. */
    private fun saveCatalog(connection: ComputerConnection) {
        val key = connection.key
        catalogSaves.remove(key)?.cancel()
        val snapshot =
            obj(
                "projects" to WireJson.encodeToJsonElement(connection.projects),
                "chats" to WireJson.encodeToJsonElement(connection.chats),
            )
        catalogSaves[key] =
            viewModelScope.launch {
                delay(500)
                runCatching { vault.write("catalog:$key", snapshot.toString()) }
            }
    }

    /** The connection for the place in focus: a saved computer's, or the open cloud chat's. */
    private fun sharedConnection(): ComputerConnection? =
        when (val current = source) {
            is Source.Cloud -> cloudConnections[cloudKey(current.chat)]
            null -> null
            else -> connections[placeKey(current)]
        }

    /**
     * Brings a cloud chat's workspace into focus with its own lasting connection, letting go of
     * any other cloud chat's. Opening it [wake]s its computer when it sleeps; coming back to one
     * at launch doesn't.
     */
    private fun focusCloud(next: Source?, wake: Boolean) {
        val wanted = (next as? Source.Cloud)?.chat?.let(::cloudKey)
        cloudConnections.keys.filter { it != wanted }.forEach { cloudConnections.remove(it)?.close() }
        if (next !is Source.Cloud || wanted == null) return
        val existing = cloudConnections[wanted]
        val place =
            existing?.also { if (it.target != next) it.update(next) }
                ?: ComputerConnection(wanted, next, viewModelScope, ::dialComputer, connectionEvents).also {
                    cloudConnections[wanted] = it
                }
        place.eager = true
        if (!foreground) return
        if (wake && !place.connected) {
            // Also when an attempt that wouldn't wake it is under way.
            place.wakesCloud = true
            place.reopen()
        } else place.open()
    }

    /** The open cloud chat's lists changed: it follows its title, and its picks their chat. */
    private fun cloudListsChanged(connection: ComputerConnection) {
        if (sharedConnection() !== connection) return
        if (startedSessions.isNotEmpty()) {
            val listed = connection.chatRows.mapNotNull { it.text("id") }.toSet()
            startedSessions.removeAll { it.id in listed }
        }
        val open = selectedSession ?: return
        val row = connection.chatRows.firstOrNull { it.text("id") == open.id } ?: return
        // Where the server keeps the settings, the computer's row only follows them.
        val config = conversation?.settings?.settings ?: row.field("config")
        updateCloudChoices { it.settle(open.id, config) }
        val saved = withCloudChoice(CanonicalWorkspace.session(row.setting("config", config)))
        if (saved.title.isNotEmpty() && (saved.title != open.title || saved.providerId != open.providerId || saved.model != open.model || saved.account != open.account))
            selectedSession =
                open.copy(title = saved.title, providerId = saved.providerId, model = saved.model, account = saved.account)
    }

    fun connect(target: Source, initialSession: Session? = null, wake: Boolean = true) {
        // One computer, one connection: a paired one also goes through the account by itself.
        val next =
            (target as? Source.Computer)
                ?.let { linked -> devices.firstOrNull { it.environmentId == linked.device.environmentId } }
                ?.let { Source.Device(it) } ?: target
        error = null
        connectionIssue = null
        // Opening a particular chat leaves the new chat; switching computers for it does not.
        if (initialSession != null || next is Source.Cloud) newChatOpen = false
        archivedSessions.clear()
        archivesLoading = false
        persistDraft()
        connectionJob?.cancel()
        timelineJob?.cancel()
        diffJob?.cancel()
        checkpointJob?.cancel()
        releaseRpc()
        generation = UUID.randomUUID()
        sessionGeneration = UUID.randomUUID()
        launchJob?.cancel()
        source = next
        // Retries come sooner for the computer in front.
        connections.forEach { (key, connection) -> connection.eager = key == placeKey(next) }
        focusCloud(next, wake)
        val sourceRecord =
            obj(
                "source" to WireJson.encodeToJsonElement<Source>(next),
                "account" to (if (next is Source.Cloud) account.cloudIdentity else account.identity).json(),
            )
        action { vault.write("last-source", sourceRecord.toString()) }
        connected = false
        synced = false
        projects.clear()
        sessions.clear()
        selectedProject = null
        selectedSession = initialSession
        logins = null
        forgetConversation()
        inputsReady = false
        canType = false
        messages.clear()
        rowIndices.clear()
        transcript = Transcript()
        pending.clear()
        attachments.clear()
        respondedUi.clear()
        uiDrafts.clear()
        draft = ""
        interactions = emptyList()
        activeTurnId = null
        startConnection()
    }

    private fun startConnection() {
        connectionJob?.cancel()
        val current = generation
        connectionJob =
            viewModelScope.launch {
                val backoff = RetryBackoff()
                try {
                    val previous =
                        vault.read("last-session:${identity()}")?.let {
                            WireJson.decodeFromString<Session>(it)
                        }
                    val target = source
                    if (
                        current == generation &&
                            selectedSession == null &&
                            previous != null &&
                            (target !is Source.Cloud || target.chat.sessionId == previous.id)
                    ) {
                        // Reopened at launch: selected for tablets, but phones start on the list.
                        if (launching) restoredAtLaunch = previous.id
                        selectSession(previous)
                    }
                } catch (cancelled: CancellationException) {
                    // Another connection took its place, which is nothing to tell anyone.
                    throw cancelled
                } catch (failure: Exception) {
                    error = "Could not restore the previous chat: ${failure.message}"
                }
                launching = false
                var previous: RpcClient? = null
                while (isActive && foreground && current == generation) {
                    var client: RpcClient? = null
                    var readyAt: Long? = null
                    // A saved computer's or cloud chat's connection is shared: its owner reconnects it.
                    val shared = sharedConnection()
                    try {
                        connected = false
                        synced = false
                        status = if (backoff.attempt == 0) "Connecting…" else "Reconnecting…"
                        ownRoute = null
                        client =
                            if (shared != null) shared.awaitClient(previous).also { previous = it }
                            else when (val target = source) {
                                is Source.Device ->
                                    deviceClient(target.device) { route ->
                                        viewModelScope.launch { ownRoute = route }
                                    }
                                is Source.Cloud -> cloud.connect(target.chat.workspaceId)
                                is Source.Computer ->
                                    cloud.connectEnvironment(
                                        target.device.environmentId,
                                        withContext(Dispatchers.IO) { DeviceProof() }::sign,
                                        canonicalAccount = target.device.canonicalAccount,
                                    )
                                null -> return@launch
                            }
                        ensureActive()
                        if (current != generation) return@launch
                        rpc = client
                        rpcShared = shared != null
                        val rows: List<Project> =
                            if (client.canonical) CanonicalWorkspace(client).projects()
                            else client.call("workspace.list").decode()
                        ensureActive()
                        projects.clear()
                        projects.addAll(rows)
                        connected = true
                        error = null
                        connectionIssue = null
                        status = "Connected"
                        source?.let { markSeen(placeKey(it)) }
                        val selected = selectedSession
                        if (selected != null) {
                            selectedProject = projects.find { it.id == selected.projectId }
                            if (client.canonical) sessions.clear()
                            loadSessions()
                            val restored =
                                if (client.canonical)
                                    sessions.firstOrNull { it.id == selected.id }
                                        // A cloud computer that is starting doesn't list its chats yet, and a
                                        // session added to one is there once its first message is. Either
                                        // way the chat stays on screen.
                                        ?: if (source is Source.Cloud)
                                            runCatching { CanonicalWorkspace(client).session(selected.id) }.getOrNull()
                                                ?: selected
                                        // Intern conversations aren't in the project lists.
                                        else if (InternMembership.keepsChat(selected.id, members = interns.members) ||
                                            InternProtocol.coordinatorPrefixes.any { selected.id.startsWith(it) }
                                        )
                                            runCatching { CanonicalWorkspace(client).session(selected.id) }.getOrNull()
                                        else null
                                else selected
                            if (restored != null) selectSession(restored)
                            else {
                                selectedSession = null
                                messages.clear()
                                rowIndices.clear()
                                pending.clear()
                                attachments.clear()
                                interactions = emptyList()
                                draft = ""
                                vault.write("last-session:${identity()}", null)
                                error =
                                    "The previous chat was archived or removed. Choose another chat."
                            }
                        } else if (source is Source.Cloud) {
                            val session: Session =
                                if (client.canonical)
                                    CanonicalWorkspace(client)
                                        .session((source as Source.Cloud).chat.sessionId)
                                else
                                    client
                                        .call(
                                            "session.get",
                                            obj(
                                                "sessionId" to
                                                    (source as Source.Cloud).chat.sessionId.json()
                                            ),
                                        )
                                        .decode()
                            selectedProject = projects.find { it.id == session.projectId }
                            loadSessions()
                            selectSession(session)
                        } else {
                            selectedProject = projects.firstOrNull()
                            loadSessions()
                        }
                        loadModels()
                        if (source !is Source.Cloud) {
                            modelsJob?.cancel()
                            modelsJob = viewModelScope.launch { loadLogins() }
                        }
                        readyAt = System.nanoTime()
                        throw client.awaitDisconnect()
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (failure: Throwable) {
                        if (current != generation) return@launch
                        status = "Offline · retrying"
                        connected = false
                        synced = false
                        // The banner shows reconnection; a snackbar per retry is only noise.
                        connectionIssue = failure.message
                        source?.let { place -> failure.message?.let { failures[placeKey(place)] = it } }
                        timelineJob?.cancel()
                        if (shared == null) client?.close()
                        rpc = null
                        rpcShared = false
                        val healthyFor = readyAt?.let { (System.nanoTime() - it) / 1_000_000 } ?: 0L
                        if (shared == null) delay(backoff.nextDelay(healthyFor))
                        else if (client?.isOpen == true) {
                            // The computer's connection is fine; a read on it failed. Try again on
                            // the same connection after a pause rather than waiting for a new one.
                            previous = null
                            delay(backoff.nextDelay(healthyFor))
                        } else {
                            // A closed shared connection: its owner decides when to try again.
                            backoff.nextDelay(healthyFor)
                        }
                    } finally {
                        if ((!isActive || current != generation) && shared == null) client?.close()
                    }
                }
            }
    }

    fun reconnect() {
        if (source != null) {
            val shared = sharedConnection()
            if (shared != null) {
                releaseRpc()
                if (shared.isCloud && openCloudChat?.isViewOnly != true) shared.wakesCloud = true
                shared.reopen()
            } else rpc?.close()
            startConnection()
        }
    }

    fun setForeground(value: Boolean) {
        if (foreground == value) return
        foreground = value
        app.progress.foreground = value
        if (value) app.homeWidgets.refresh()
        if (!value) {
            persistDraft()
            connectionJob?.cancel()
            timelineJob?.cancel()
            releaseRpc()
            connected = false
            synced = false
            status = "Paused"
            // Computers stay connected for a quick return; nothing is checked or retried meanwhile.
            allConnections.forEach { it.leftForeground() }
            backgroundJob?.cancel()
            backgroundJob =
                viewModelScope.launch {
                    delay(BACKGROUND_GRACE_MS)
                    allConnections.forEach { it.close() }
                }
        } else {
            action { startOutbox() }
            backgroundJob?.cancel()
            backgroundJob = null
            allConnections.forEach {
                if (it.phase == ComputerConnection.Phase.NotConnected) it.open() else it.cameToForeground()
            }
            if (source != null) startConnection()
        }
    }

    /** The phone joined or lost a network: a new route may answer right away. */
    fun networkChanged(available: Boolean) {
        allConnections.forEach { it.networkChanged(available) }
    }

    private fun previewTool(
        id: String,
        session: String,
        kind: String,
        field: String,
        value: String,
        resolved: Boolean = true,
        error: Boolean = false,
        output: String? = null,
    ) =
        Message(
            id,
            session,
            "assistant",
            obj(
                "_tag" to "tool_use".json(),
                "tool" to kind.json(),
                "input" to obj("kind" to kind.json(), field to value.json()),
                "resolved" to resolved.json(),
                "isError" to error.json(),
                "output" to output?.json(),
            ),
        )

    /** Where a message from the composer will run. */
    val composerContext: String?
        get() =
            projects
                .firstOrNull {
                    it.id == selectedSession?.projectId &&
                        it.id != CanonicalWorkspace.PROJECTLESS
                }
                ?.name
                ?.takeIf { it.isNotBlank() }

    /** The route in use, for the computer this workspace is connected to. */
    fun linkSummary(device: SavedDevice): String? {
        val route = linkRoute ?: return null
        val label = route.label ?: return null
        if (!connected || (source as? Source.Device)?.device?.id != device.id) return null
        return route.rttMs?.let { "$label · $it ms" } ?: label
    }

    fun networkRecovered() {
        tunnels.networkChanged()
        networkChanged(available = true)
        if (foreground && source != null && !connected && sharedConnection() == null) reconnect()
    }

    fun disconnect() {
        archivedSessions.clear()
        archivesLoading = false
        action { vault.write("last-source", null) }
        persistDraft()
        generation = UUID.randomUUID()
        sessionGeneration = UUID.randomUUID()
        connectionJob?.cancel()
        timelineJob?.cancel()
        diffJob?.cancel()
        releaseRpc()
        focusCloud(null, wake = false)
        forgetConversation()
        source = null
        connected = false
        synced = false
        status = "Not connected"
        projects.clear()
        sessions.clear()
        messages.clear()
        rowIndices.clear()
        pending.clear()
        outboxRows.clear()
        attachments.clear()
        respondedUi.clear()
        uiDrafts.clear()
        interactions = emptyList()
        selectedProject = null
        selectedSession = null
        inputsReady = false
        canType = false
        draft = ""
        activeTurnId = null
    }

    fun selectProject(project: Project) = action {
        selectedProject = project
        sessions.clear()
        loadSessions()
    }

    fun loadArchivedChats() = action {
        val client = rpc?.takeIf { it.canonical } ?: return@action
        val epoch = generation
        archivesLoading = true
        try {
            val rows = CanonicalWorkspace(client).archivedSessions()
            if (epoch == generation) {
                archivedSessions.clear()
                archivedSessions.addAll(rows)
            }
        } finally {
            if (epoch == generation) archivesLoading = false
        }
    }

    private fun chatAction(block: suspend () -> Unit) = action {
        if (chatActionBusy) return@action
        chatActionBusy = true
        try {
            block()
        } finally {
            chatActionBusy = false
        }
    }

    fun renameChat(session: Session, title: String, done: () -> Unit) = chatAction {
        val client =
            rpc?.takeIf { it.canonical } ?: throw ClientException("Reconnect to rename this chat.")
        val epoch = generation
        CanonicalWorkspace(client).rename(session.id, title)
        if (epoch != generation) return@chatAction
        if (selectedSession?.id == session.id)
            selectedSession = selectedSession?.copy(title = title.trim())
        loadSessions()
        done()
    }

    fun setChatArchived(session: Session, archived: Boolean, done: () -> Unit = {}) = chatAction {
        // A cloud computer refuses this; its whole chat is archived through the cloud.
        openCloudChat?.takeIf { archived && it.sessionId == session.id }?.let { chat ->
            if (controlCloud(chat, CloudWorkspaceAction.Archive)) done()
            return@chatAction
        }
        val client =
            rpc?.takeIf { it.canonical } ?: throw ClientException("Reconnect to manage this chat.")
        val epoch = generation
        persistDraft()
        CanonicalWorkspace(client).setArchived(session.id, archived)
        if (epoch != generation) return@chatAction
        if (archived && selectedSession?.id == session.id) {
            vault.write("last-session:${identity()}", null)
            timelineJob?.cancel()
            checkpointJob?.cancel()
            inputJob?.cancel()
            diffJob?.cancel()
            sessionGeneration = UUID.randomUUID()
            selectedSession = null
            synced = false
            inputsReady = false
            canType = false
            messages.clear()
            rowIndices.clear()
            pending.clear()
            attachments.clear()
            interactions = emptyList()
            draft = ""
            activeTurnId = null
        }
        loadSessions()
        archivedSessions.removeAll { it.id == session.id }
        if (archived) loadArchivedChats()
        done()
    }

    private suspend fun loadSessions() {
        val project = selectedProject ?: return
        val epoch = generation
        val rows: List<Session> =
            rpc?.let {
                if (it.canonical) CanonicalWorkspace(it).sessions(project.id)
                else
                    it.call("session.list", obj("projectId" to project.id.json()))
                        .decode<List<Session>>()
            } ?: return
        if (epoch == generation && selectedProject?.id == project.id) {
            sessions.clear()
            sessions.addAll(rows)
            computerInboxes.entries
                .firstOrNull { it.value.target == source }
                ?.let { entry ->
                    computerInboxes[entry.key] =
                        entry.value.copy(
                            chats =
                                (entry.value.chats.filterNot { it.projectId == project.id } +
                                        rows.map { row ->
                                            row.copy(
                                                status =
                                                    entry.value.chats
                                                        .firstOrNull { it.id == row.id }
                                                        ?.status
                                            )
                                        })
                                    .distinctBy { it.id },
                            projects = projects.toList(),
                            reachable = true,
                        )
                }
        }
    }

    /** The chat that was last open on its own, so its sessions open as its pages. */
    private var threadChat by mutableStateOf<Session?>(null)

    /** Sessions added here that the computer hasn't listed yet. */
    private val startedSessions = mutableStateListOf<Session>()

    /** What each session showed last, for its page while another one is in front. */
    val sessionPages = mutableStateMapOf<String, List<Message>>()

    /** The chat whose pages are open: the selected session's own chat. */
    val pagerChat: Session?
        get() {
            val open = selectedSession ?: return null
            openCloudChat?.let { return cloudPagerChat(it, open) }
            val thread = open.threadId ?: return open
            return threadChat?.takeIf { it.id == thread }
                ?: sessions.firstOrNull { it.id == thread }
                ?: computerInboxes.values.firstNotNullOfOrNull { inbox -> inbox.chats.firstOrNull { it.id == thread } }
                ?: open
        }

    /**
     * A cloud computer has one chat, whose first page is the chat's own conversation; the others are
     * pages beside it. The computer also lists the thread all of them are in, which is no chat to
     * show. An Intern's conversation is a chat of its own.
     */
    private fun cloudPagerChat(chat: CloudChat, open: Session): Session =
        if (open.id == chat.sessionId || interns.keepsChat(open.id) || InternProtocol.coordinatorPrefixes.any(open.id::startsWith)) open
        else
            threadChat?.takeIf { it.id == chat.sessionId }
                ?: Session(chat.sessionId, open.projectId, chat.title, open.providerId, open.model)

    /** The sessions added to a chat, oldest first. */
    fun addedSessions(chat: Session): List<Session> {
        if (source is Source.Cloud && openCloudChat?.sessionId != chat.id) return emptyList()
        val known = sharedConnection()?.addedSessions.orEmpty().filter {
            (it.threadId == chat.id || source is Source.Cloud) && it.id != chat.id
        }
        return known + startedSessions.filter { started -> started.threadId == chat.id && known.none { it.id == started.id } }
    }

    /**
     * Whether [addedSessions] is everything the chat has, rather than what is known so far. A cloud
     * computer only learns of a session with its first message.
     */
    fun knowsAllSessions(): Boolean = source !is Source.Cloud && sharedConnection()?.connected == true

    /** Whether this chat can have more sessions here. */
    val addsSessions: Boolean
        get() = canManageChats

    /** The open cloud chat as the catalog lists it. */
    val openCloudChat: CloudChat?
        get() = (source as? Source.Cloud)?.chat?.let { open -> cloudChats.firstOrNull { it.workspaceId == open.workspaceId } ?: open }

    /** The chat a session's settings come from when its computer hasn't listed it: its own chat's. */
    private fun addedTo(session: Session): String? =
        if (source is Source.Cloud) session.threadId ?: pagerChat?.id?.takeIf { it != session.id } else null

    /** Adds a session to a chat: a fresh conversation in the same checkout. */
    suspend fun createSession(chat: Session): Session {
        val client =
            rpc?.takeIf { it.canonical && connected }
                ?: throw ClientException("Reconnect before starting a session.")
        val cloudChat = source as? Source.Cloud
        if (cloudChat != null) {
            // A cloud computer needn't be awake; it learns of the session with its first message.
            val id = uuid().lowercase()
            cloud.submitTaskCommand(cloudChat.chat.workspaceId, CloudTaskCommands.createSession(uuid(), id))
            // Its first message runs what it shows: the chat's settings, with what is picked for the next.
            val parent = sessions.firstOrNull { it.id == chat.id } ?: chat
            updateCloudChoices { it.inherit(chat.id, id) }
            val session =
                withCloudChoice(Session(id, chat.projectId, "New chat", parent.providerId, parent.model, threadId = chat.id))
            startedSessions.add(session)
            return session
        }
        val created = CanonicalWorkspace(client).createSession(chat.id)
        val session =
            created.copy(
                projectId = chat.projectId,
                providerId = created.providerId.ifEmpty { chat.providerId },
                model = created.model.ifEmpty { chat.model },
            )
        if (startedSessions.none { it.id == session.id }) startedSessions.add(session)
        return session
    }

    /** Fills a session's page from what this phone saved of it, when nothing is shown yet. */
    fun loadSessionPage(id: String) {
        if (sessionPages.containsKey(id) || id == selectedSession?.id) return
        val key = "${identity()}|$id"
        viewModelScope.launch {
            val history = runCatching { vault.readHistory(key) }.getOrNull().orEmpty()
            if (history.isNotEmpty() && !sessionPages.containsKey(id) && key == "${identity()}|$id")
                sessionPages[id] = history
        }
    }

    /** The canonical connection panes beside a chat read through, while it is up. */
    val paneClient: RpcClient?
        get() = rpc?.takeIf { it.canonical && connected }

    /** The connection pictures are read over, which older computers have too. */
    val pictureClient: RpcClient?
        get() = rpc?.takeIf { connected }

    fun selectSession(chosen: Session) {
        if (chosen.threadId == null || chosen.id == openCloudChat?.sessionId) threadChat = chosen
        selectedSession?.let { leaving ->
            if (leaving.id != chosen.id && messages.isNotEmpty()) {
                if (sessionPages.size > 8) sessionPages.clear()
                sessionPages[leaving.id] = messages.toList()
            }
        }
        // Picks made over settings the chat no longer has are forgotten, every one of them.
        if (source is Source.Cloud)
            sharedConnection()?.chatRows?.firstOrNull { it.text("id") == chosen.id }?.let { row ->
                updateCloudChoices { it.settle(chosen.id, row.field("config")) }
            }
        val same = selectedSession?.id == chosen.id
        if (!same) forgetConversation()
        val session = withCloudChoice(chosen)
        persistDraft()
        timelineJob?.cancel()
        checkpointJob?.cancel()
        sessionGeneration = UUID.randomUUID()
        val current = sessionGeneration
        selectedSession = session
        inputsReady = false
        if (!same) canType = false
        synced = false
        olderSequence = null
        activeTurnId = null
        interactions = emptyList()
        queue = conversation?.queue ?: MessageQueue()
        actingOnQueue.clear()
        paging = false
        sending = false
        uploading = false
        val key = archiveKey(session)
        val metadataKey = "last-session:${identity()}"
        action { vault.write(metadataKey, WireJson.encodeToString(chosen)) }
        if (!same) {
            draftRevision = 0
            formRevision = 0
            requestedRetries.clear()
            transcript = Transcript()
            messages.clear()
            rowIndices.clear()
            draft = ""
            pending.clear()
            outboxRows.clear()
            attachments.clear()
            respondedUi.clear()
            uiDrafts.clear()
        }
        followCloud(session.id, current)
        timelineJob =
            viewModelScope.launch {
                try {
                    val metadata = vault.readMetadata(key)
                    ensureActive()
                    if (!same || metadata.draftRevision > draftRevision) {
                        draft = metadata.draft
                        draftRevision = metadata.draftRevision
                    }
                    savedDraftRevision = metadata.draftRevision
                    if (!same || metadata.formRevision > formRevision) {
                        uiDrafts.clear()
                        uiDrafts.putAll(metadata.uiDrafts)
                        formRevision = metadata.formRevision
                    }
                    pending.clear()
                    pending.addAll(metadata.pending)
                    showOutbox(metadata.outbox)
                    attachments.clear()
                    attachments.addAll(metadata.attachments)
                    respondedUi.clear()
                    respondedUi.addAll(metadata.responses.keys)
                    inputsReady = true
                    canType = true
                    if (!same) {
                        val history = vault.readHistory(key)
                        ensureActive()
                        transcript.restore(history)
                        rebuildRows()
                    }
                    val client = rpc ?: return@launch
                    val backoff = RetryBackoff()
                    while (true) {
                        val startedAt = System.nanoTime()
                        try {
                            if (client.canonical) {
                                coroutineScope {
                                    var runtimeRow: JsonElement? = null
                                    fun publishRuntime() {
                                        val live = CanonicalRuntime.status(runtimeRow, session.id)
                                        activeTurnId =
                                            if (live in listOf("working", "awaitingInput"))
                                                "canonical:${session.id}"
                                            else null
                                        if (synced)
                                            status =
                                                when (live) {
                                                    "working" -> "Working"
                                                    "awaitingInput" -> "Waiting for your answer"
                                                    "errored" -> "Run failed"
                                                    null -> "Connected · status unavailable"
                                                    else -> "Connected"
                                                }
                                    }
                                    launch {
                                        while (isActive) {
                                            delay(5000)
                                            check(current == sessionGeneration)
                                            publishRuntime()
                                        }
                                    }

                                    launch {
                                        client.stream("WatchSessions").collect { frame ->
                                            ensureActive()
                                            check(current == sessionGeneration)
                                            runtimeRow =
                                                (frame as? JsonArray)?.firstOrNull {
                                                    it.text("chatId") == session.id
                                                }
                                            publishRuntime()
                                        }
                                        throw ClientException("Runtime status stream ended. Reconnecting…")
                                    }
                                    if (source !is Source.Cloud) launch { followQueue(client, session.id, current) }
                                    val canonicalTranscript = CanonicalTranscript()
                                    client
                                        .stream(
                                            "WatchDocMessages",
                                            obj(
                                                "chatId" to session.id.json(),
                                                "openingTail" to true.json(),
                                                // What a finished tool call ran and printed loads when opened.
                                                "summarizeSteps" to true.json(),
                                            ),
                                        )
                                        .collect { update ->
                                            ensureActive()
                                            check(current == sessionGeneration)
                                            val (rows, inputs) =
                                                withContext(Dispatchers.Default) {
                                                    canonicalTranscript.apply(update)
                                                    canonicalTranscript.messages(session.id) to
                                                        canonicalTranscript.interactions()
                                                }
                                            ensureActive()
                                            check(current == sessionGeneration)
                                            interactions = inputs
                                            transcript.replace(rows)
                                            // Keep unchanged Compose rows stable during live deltas.
                                            if (messages.map { it.id } == rows.map { it.id }) {
                                                rows.forEachIndexed { index, row ->
                                                    if (messages[index] != row) messages[index] = row
                                                }
                                            } else rebuildRows()
                                            if (!update.flag("historyPending")) {
                                                synced = true
                                                status = "Connected"
                                                flushOutbox()
                                            }
                                            scheduleCheckpoint(key, current)
                                        }
                                    throw ClientException("Transcript stream ended. Reconnecting…")
                                }
                            }
                            client
                                .stream(
                                    "session.events",
                                    obj("sessionId" to session.id.json(), "includeRuntime" to true.json()),
                                )
                                .collect { frame ->
                                    ensureActive()
                                    check(current == sessionGeneration)
                                    transcript.apply(frame, session.id)
                                    publishFrame(frame)
                                    if (frame.text("kind") == "synchronized") {
                                        synced = true
                                        status = "Connected"
                                        flushOutbox()
                                    }
                                    scheduleCheckpoint(key, current)
                                }
                            throw ClientException("Transcript stream ended. Reconnecting…")
                        } catch (cancelled: CancellationException) {
                            throw cancelled
                        } catch (failure: Throwable) {
                            if (current != sessionGeneration || rpc !== client) return@launch
                            // Only a closed connection needs replacing; otherwise follow the transcript again.
                            if (!client.isOpen) throw failure
                            synced = false
                            connectionIssue = failure.message
                            val healthyFor = (System.nanoTime() - startedAt) / 1_000_000
                            delay(backoff.nextDelay(healthyFor).coerceAtLeast(1000))
                        }
                    }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (failure: Throwable) {
                    if (current == sessionGeneration) {
                        synced = false
                        connectionIssue = failure.message
                        dropRpc()
                    }
                }
            }
    }

    private fun publishFrame(frame: JsonElement) {
        val event = frame.field("event")
        if (frame.text("kind") == "event" && event.text("_tag") == "MessagePersisted") {
            val id = event.field("message").text("id")
            val index = rowIndices[id]
            if (index != null) messages[index] = transcript.messages[index]
            else if (transcript.messages.size > messages.size) {
                val row = transcript.messages.last()
                rowIndices[row.id] = messages.size
                messages.add(row)
            }
        } else if (
            frame.text("kind") in listOf("snapshot", "snapshot-chunk") ||
                event.text("_tag") == "TranscriptRolledBack"
        )
            rebuildRows()
        olderSequence = transcript.olderSequence
        activeTurnId = transcript.activeTurnId
        interactions = transcript.interactions
    }

    private fun rebuildRows() {
        messages.clear()
        messages.addAll(transcript.messages)
        // A new cloud chat's first message shows until its transcript has it.
        selectedSession?.id?.let { open ->
            if (launchMessages[open] != null && messages.any { it.role == "user" }) launchMessages.remove(open)
        }
        rowIndices.clear()
        messages.forEachIndexed { index, row -> rowIndices[row.id] = index }
    }

    private fun scheduleCheckpoint(key: String, current: UUID) {
        if (checkpointJob?.isActive == true) return
        checkpointJob =
            viewModelScope.launch {
                delay(1000)
                if (current == sessionGeneration) {
                    val history = transcript.messages.toList()
                    try {
                        vault.saveHistory(key, history)
                    } catch (failure: Exception) {
                        error = "Could not save chat history: ${failure.message}"
                    }
                }
            }
    }

    private fun inputsSnapshot() =
        SessionInputs(draftRevision, draft, formRevision, uiDrafts.toMap())

    private fun scheduleInputs() {
        inputJob?.cancel()
        val key = selectedSession?.let(::archiveKey) ?: return
        val inputs = inputsSnapshot()
        inputJob = action {
            delay(250)
            vault.updateMetadata(key) { it.withInputs(inputs) }
        }
    }

    fun updateDraft(value: String) {
        if (!canType || draft == value) return
        draft = value
        draftRevision++
        scheduleInputs()
    }

    /** Adds shared text after what is written, and saves it before returning. */
    suspend fun addToDraft(text: String) {
        val key = selectedSession?.let(::archiveKey) ?: return
        updateDraft(SharedText.append(draft, text))
        inputJob?.cancel()
        val inputs = inputsSnapshot()
        vault.updateMetadata(key) { it.withInputs(inputs) }
    }

    private fun persistDraft() {
        inputJob?.cancel()
        if (!inputsReady) return
        val key = selectedSession?.let(::archiveKey) ?: return
        val inputs = inputsSnapshot()
        action { vault.updateMetadata(key) { it.withInputs(inputs) } }
    }

    fun updateUiDraft(message: Message, name: String, value: JsonElement) {
        val session = selectedSession ?: return
        if (!inputsReady || message.sessionId != session.id) return
        uiDrafts[message.id] = uiDrafts[message.id].orEmpty() + (name to value)
        formRevision++
        scheduleInputs()
    }

    fun loadOlder() = action {
        val session = selectedSession ?: return@action
        val before = olderSequence ?: return@action
        val client = rpc ?: return@action
        if (paging) return@action
        val current = sessionGeneration
        paging = true
        try {
            val page =
                client.call(
                    "session.messages.page",
                    obj(
                        "sessionId" to session.id.json(),
                        "beforeSequence" to before.json(),
                        "limit" to 100.json(),
                    ),
                )
            if (current == sessionGeneration) {
                transcript.prependPage(page, session.id)
                rebuildRows()
                olderSequence = transcript.olderSequence
            }
        } finally {
            if (current == sessionGeneration) paging = false
        }
    }

    fun send() = action {
        if (selectedSession == null || !inputsReady || sending || uploading || sharing.here.isNotEmpty() ||
            (draft.isBlank() && attachments.isEmpty()))
            return@action
        if (!AIConsent.request()) return@action
        val session = selectedSession ?: return@action
        if (!inputsReady || sending || uploading || (draft.isBlank() && attachments.isEmpty()))
            return@action
        val current = sessionGeneration
        val key = archiveKey(session)
        val text = draft
        val refs = attachments.toList()
        sending = true
        try {
            // Whatever can stop a cloud message from being sent says so before the composer lets go of it.
            val row = if (source is Source.Cloud) cloudRow(session, text.trim(), refs) else null
            if (current != sessionGeneration || draft != text) return@action
            inputJob?.cancel()
            draftRevision++
            val submittedInputs = inputsSnapshot().copy(draft = "")
            val sent: (SessionMetadata) -> SessionMetadata = {
                it.copy(attachments = it.attachments.filterNot { ref -> ref in refs }).withInputs(submittedInputs)
            }
            val archive =
                if (row != null) {
                    // Out of the composer before it is saved: whatever the outbox gives back comes after.
                    draft = ""
                    attachments.removeAll(refs.toSet())
                    try {
                        app.outbox.send(key, row, sent)
                    } catch (failure: Throwable) {
                        // Nothing was saved: the composer has it again.
                        if (current == sessionGeneration && draftRevision == submittedInputs.draftRevision) {
                            draft = text
                            attachments.addAll(0, refs)
                            scheduleInputs()
                        }
                        throw failure
                    }
                } else {
                    // Written while the agent works, it waits in the chat's queue for the turn to end.
                    val item =
                        PendingMessage(
                            uuid(),
                            uuid(),
                            session.id,
                            text.trim(),
                            attachments = refs,
                            followUp = activeTurnId != null && rpc?.canonical != false,
                            modelOptions = selectedModelOptions.ifEmpty { null },
                        )
                    vault.updateMetadata(key) { sent(it.copy(pending = it.pending + item)) }
                }
            if (current != sessionGeneration) return@action
            if (draftRevision == submittedInputs.draftRevision) draft = ""
            savedDraftRevision = maxOf(savedDraftRevision, archive.draftRevision)
            attachments.removeAll(refs.toSet())
            pending.clear()
            pending.addAll(archive.pending)
            showOutbox(archive.outbox)
        } finally {
            if (current == sessionGeneration) sending = false
        }
        if (current == sessionGeneration) {
            sends++
            flushOutbox()
        }
    }

    /**
     * Hands a cloud chat's message to the outbox, which saves it first and sends it until the server
     * answers, whatever is on screen. What it runs with is fixed here: the request is built once.
     */
    private suspend fun sendToCloud(
        session: Session,
        text: String,
        refs: List<JsonElement>,
        alongside: (SessionMetadata) -> SessionMetadata,
    ): SessionMetadata = app.outbox.send(archiveKey(session), cloudRow(session, text, refs), alongside)

    /**
     * How a cloud chat's next message is meant. While a turn runs, an Intern's chat always takes it
     * into that turn, whatever was picked for it: settings apply from the next turn. In any other
     * chat it waits for the turn to end.
     */
    private fun cloudIntent(session: Session): CloudMessages.Intent =
        when {
            activeTurnId == null -> CloudMessages.Intent.Run
            interns.owner(session.id) != null -> CloudMessages.Intent.JoinTurn
            else -> CloudMessages.Intent.Queue
        }

    private suspend fun cloudRow(session: Session, text: String, refs: List<JsonElement>): OutboxRow {
        val chat = (source as Source.Cloud).chat
        val messageId = uuid()
        // A file another device sent with the message this draft was is the server's already.
        val assets = refs.mapNotNull { (it as? JsonObject)?.get("asset") }
        val files = PendingMessage("", messageId, session.id, text, attachments = refs.filter { (it as? JsonObject)?.get("asset") == null }).files()
        // What was picked by now is this message's, whatever is picked while the settings are looked for.
        val picked = cloudPick(session)
        val settings = cloudSettings(session)
        val body =
            CloudMessages.submit(
                messageId,
                CloudMessages.content(text, files, assets),
                settings,
                cloudIntent(session),
            )
        return OutboxRow(
            messageId,
            chat.workspaceId,
            session.id,
            body,
            text,
            refs,
            System.currentTimeMillis(),
            account.workspace.organizationId,
            pick = picked.takeIf { settings == null },
        )
    }

    /** What is picked in the open cloud chat for its next message; null when nothing is. */
    private fun cloudPick(session: Session): JsonObject? {
        val chosen = cloudChoices.picked(session.id).orEmpty()
        val level = sessionModelOptions[archiveKey(session)]?.get("reasoning")
        val model = catalog.firstOrNull { it.id == session.providerId }?.models?.firstOrNull { it.id == session.model }
        // A level only goes with a model that has it, as far as that is known here.
        val fits = model == null || model.reasoning?.options.orEmpty().any { it.id == level }
        return JsonObject(if (level != null && fits) chosen + ("reasoning" to level.json()) else chosen).takeIf { it.isNotEmpty() }
    }

    private fun showOutbox(fresh: List<OutboxRow>) {
        if (outboxRows.toList() == fresh) return
        outboxRows.clear()
        outboxRows.addAll(fresh)
    }

    private suspend fun startOutbox() {
        if (!signedIn) return
        val owner = "${account.identity}|workspace:"
        app.outbox.start(owner)
        if (carrying?.isActive == true) return
        carrying =
            viewModelScope.launch {
                while (!carryReleased(owner)) delay(5_000)
            }
    }

    private var carrying: Job? = null

    /**
     * Hands the outbox what the released app left waiting for cloud chats. A message saved with
     * model options needs the chat's settings to be sent with them, which only the server has;
     * false when a chat's couldn't be read, to try again.
     */
    private suspend fun carryReleased(owner: String): Boolean {
        var all = true
        for ((conversation, held) in vault.releasedPending(owner)) {
            var settings: JsonElement? = null
            if (held.pending.any { !it.modelOptions.isNullOrEmpty() }) {
                val workspace = conversation.substringAfter("|workspace:").substringBefore("|")
                try {
                    settings = cloud.records(workspace, held.pending.first().sessionId, ids = held.pending.map { it.messageId }).settings?.settings
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    all = false
                    continue
                }
            }
            vault.carryPending(conversation, account.workspace.organizationId, settings)
        }
        app.outbox.start(owner)
        return all
    }

    /** What the outbox did with a message of the open chat. */
    private fun outboxChanged(event: OutboxEvent) {
        if (event is OutboxEvent.SettingsKept) return dropPicks(event)
        val session = selectedSession ?: return
        if (source !is Source.Cloud || event.conversation != archiveKey(session)) return
        when (event) {
            is OutboxEvent.Changed -> showOutbox(event.saved.outbox)
            is OutboxEvent.GivenBack -> {
                // Off the screen before its text is in the composer, so that nobody sends it twice.
                showOutbox(event.saved.outbox)
                (conversation ?: CloudConversation()).takingBack(event.row.messageId).let {
                    conversation = it
                    queue = it.queue
                }
                // Read with the chat when it is still opening, or was opened since.
                if (!inputsReady || event.saved.draftRevision <= savedDraftRevision) return
                val given = event.row
                if (given.text.isNotEmpty()) draft = if (draft.isBlank()) given.text else given.text + "\n\n" + draft
                attachments.addAll(0, given.attachments.filterNot { it in attachments })
                draftRevision = maxOf(draftRevision, event.saved.draftRevision) + 1
                savedDraftRevision = event.saved.draftRevision
                scheduleInputs()
            }
            is OutboxEvent.Answered -> followCloud(session.id, sessionGeneration)
            is OutboxEvent.SettingsKept -> {}
        }
    }

    /** The chat kept its own settings instead of those a message named: they show again. */
    private fun dropPicks(event: OutboxEvent.SettingsKept) {
        val before = cloudChoices
        updateCloudChoices { it.drop(event.sessionId, event.sent) }
        if (cloudChoices != before) conversation?.settings?.settings?.let { showNext(it, event.sessionId) }
    }

    /** Removes a message on its way, as it is shown: the server is asked to cancel it, and it is gone. */
    fun removeSending(row: OutboxRow) = action {
        val session = selectedSession ?: return@action
        app.outbox.cancel(archiveKey(session), row, discard = true)
    }

    /** Takes a message on its way, as it is shown, back into the composer, once the server has cancelled it. */
    fun rewriteSending(row: OutboxRow) = action {
        val session = selectedSession ?: return@action
        app.outbox.cancel(archiveKey(session), row)
        focusComposer = true
    }

    /** Stops saying that a message was refused. */
    fun dismissRefused(messageId: String) = action {
        val session = selectedSession ?: return@action
        app.outbox.dismiss(archiveKey(session), messageId)
    }

    /** Sends what waits for a computer this phone reaches directly. A cloud chat's go by the outbox. */
    fun flushOutbox(retryId: String? = null) = action {
        if (source is Source.Cloud) return@action
        val queued = pending.any { !it.attempted && it.rejected == null }
        if (!AIConsent.allowsFlush(retry = retryId != null, queued = queued)) return@action
        if (retryId != null) requestedRetries.add(retryId)
        // A message runs with the model and account picked before it was sent.
        modelChange?.join()
        if (sending) {
            flushRequested = true
            return@action
        }
        if (!synced) return@action
        val session = selectedSession ?: return@action
        val key = archiveKey(session)
        val current = sessionGeneration
        sending = true
        try {
            do {
                flushRequested = false
                val queued = vault.readMetadata(key).pending
                if (current != sessionGeneration || !synced) break
                pending.clear()
                pending.addAll(queued)
                for (item in queued) {
                    if (current != sessionGeneration || !synced) break
                    val retry = requestedRetries.remove(item.id)
                    // A refused message holds the queue so later messages cannot overtake it.
                    if (item.rejected != null && !retry) break
                    if (!retry && item.attempted) continue
                    val outcome =
                        PendingDelivery.attempt(
                            connection = { rpc },
                            prepare = { client -> if (client.canonical) CanonicalWorkspace(client).runCommand(item) else null },
                            open = { current == sessionGeneration },
                            markAttempted = {
                                showPending(updatePending(key, item.id) { it.copy(attempted = true, rejected = null) }, current)
                            },
                            send = { client, command ->
                                val workspace = CanonicalWorkspace(client)
                                when {
                                    command == null -> client.call("messages.send", item.payload)
                                    item.followUp -> workspace.queueMessage(session.id, command)
                                    else -> workspace.queue(session.id, command)
                                }
                            },
                        )
                    if (outcome is PendingDelivery.Refused) {
                        // Certainly not sent, so it can be retried as is.
                        keepRefused(key, item, outcome.failure, current)
                        // Later messages wait so they never arrive ahead of this one.
                        if (outcome.attempted) flushRequested = false
                    }
                    if (outcome != PendingDelivery.Sent) break
                    val updated =
                        vault.updateMetadata(key) {
                            it.copy(pending = it.pending.filterNot { p -> p.id == item.id })
                        }
                    if (current != sessionGeneration) continue
                    showPending(updated.pending, current)
                }
            } while (flushRequested && current == sessionGeneration && synced)
        } finally {
            if (current == sessionGeneration) sending = false
        }
    }

    private suspend fun updatePending(
        key: String,
        id: String,
        change: (PendingMessage) -> PendingMessage,
    ): List<PendingMessage> =
        vault.updateMetadata(key) { it.copy(pending = it.pending.map { old -> if (old.id == id) change(old) else old }) }
            .pending

    private fun showPending(fresh: List<PendingMessage>, current: UUID) {
        if (current != sessionGeneration) return
        pending.clear()
        pending.addAll(fresh)
    }

    /** Nobody took the message, so another try may ask for something else. */
    private suspend fun keepRefused(key: String, item: PendingMessage, failure: Exception, current: UUID) =
        showPending(
            updatePending(key, item.id) {
                it.copy(attempted = false, rejected = failure.message ?: "The message was not sent.")
            },
            current,
        )

    suspend fun respondToUi(message: Message, text: String) {
        AIConsent.require()
        val session = selectedSession ?: throw ClientException("Open this chat to respond.")
        require(inputsReady && session.id == message.sessionId && source != null) {
            "Open this chat on its connected device to respond."
        }
        require(text.length <= 64 * 1024) { "This response is too large." }
        val current = sessionGeneration
        val item = PendingMessage(uuid(), uuid(), session.id, text)
        formRevision++
        val submittedInputs = inputsSnapshot().copy(uiDrafts = uiDrafts.toMap() - message.id)
        val key = archiveKey(session)
        val updated =
            if (source is Source.Cloud) {
                if (vault.readMetadata(key).responses.containsKey(message.id)) vault.readMetadata(key)
                else
                    sendToCloud(session, text, emptyList()) {
                        it.copy(responses = it.responses + (message.id to item.id)).withInputs(submittedInputs)
                    }
            } else
                vault.updateMetadata(key) { record ->
                    if (record.responses.containsKey(message.id)) record
                    else
                        record
                            .copy(
                                pending = record.pending + item,
                                responses = record.responses + (message.id to item.id),
                            )
                            .withInputs(submittedInputs)
                }
        if (current == sessionGeneration) {
            pending.clear()
            pending.addAll(updated.pending)
            showOutbox(updated.outbox)
            respondedUi.clear()
            respondedUi.addAll(updated.responses.keys)
            uiDrafts.remove(message.id)
            flushOutbox()
        }
    }

    fun removePending(id: String) = action {
        if (sending) return@action
        val session = selectedSession ?: return@action
        val current = sessionGeneration
        val updated =
            vault.updateMetadata(archiveKey(session)) {
                it.copy(pending = it.pending.filterNot { p -> p.id == id })
            }
        if (current == sessionGeneration) {
            showPending(updated.pending, current)
            requestedRetries.remove(id)
            flushOutbox()
        }
    }

    /**
     * Changes what the open chat's next message runs on: another model, or another agent. A turn
     * under way keeps its own. The picks of a sheet are made one after another.
     */
    fun changeModel(agent: String, model: String) {
        if (source is Source.Cloud) return pickCloudModel(agent, model)
        val last = modelChange
        modelChange = action {
            last?.join()
            changeModelNow(agent, model)
        }
    }

    /** Done when it returns, so that a message sent next has it: the chat's settings may still be on their way. */
    private fun pickCloudModel(agent: String, model: String) {
        val session = selectedSession ?: return
        val saved = conversation?.settings?.settings
        updateCloudChoices {
            it.pick(CloudChatChoices.Field.Harness, agent, session.id, saved?.text("harness"))
                .pick(CloudChatChoices.Field.Model, model, session.id, saved?.text("model"))
        }
        selectedSession = session.copy(providerId = agent, model = model)
    }

    /** Moves the open chat to another account; its next message runs on it. */
    fun changeAccount(login: AgentLogin) {
        val session = selectedSession ?: return
        if (source is Source.Cloud) {
            updateCloudChoices { it.pick(login.id, login.agent, session.id, conversation?.settings?.settings) }
            selectedSession = session.copy(account = login.id)
            return
        }
        val last = modelChange
        modelChange = action {
            last?.join()
            val client = rpc?.takeIf { it.canonical && connected } ?: return@action
            val current = sessionGeneration
            CanonicalWorkspace(client).setAccount(session.id, login.id)
            if (current == sessionGeneration) selectedSession = selectedSession?.copy(account = login.id)
        }
    }

    private suspend fun changeModelNow(agent: String, model: String) {
        val session = selectedSession ?: return
        val current = sessionGeneration
        val client = rpc ?: return
        if (!connected) return
        if (client.canonical) {
            CanonicalWorkspace(client).changeModel(session.id, agent, model)
            if (current == sessionGeneration)
                selectedSession =
                    selectedSession?.let {
                        // Another agent starts on its own account.
                        it.copy(providerId = agent, model = model, account = it.account.takeIf { _ -> it.providerId == agent })
                    }
            return
        }
        val method = if (agent == session.providerId) "session.setModel" else "session.setProvider"
        client.call(
            method,
            obj(
                "sessionId" to session.id.json(),
                "model" to model.json(),
                "providerId" to if (agent != session.providerId) agent.json() else null,
            ),
        )
        if (current == sessionGeneration)
            selectedSession = session.copy(providerId = agent, model = model)
    }

    private fun updateCloudChoices(change: (CloudChatChoices) -> CloudChatChoices) {
        val next = change(cloudChoices)
        if (next == cloudChoices) return
        cloudChoices = next
        viewModelScope.launch {
            runCatching { vault.write("cloud-chat-choices", WireJson.encodeToString(next)) }
        }
    }

    /** A cloud chat as its next message runs: with the agent and model picked for it. */
    private fun withCloudChoice(session: Session): Session {
        if (source !is Source.Cloud) return session
        val (agent, model) = cloudChoices.agent(session.id, session.providerId, session.model)
        return session.copy(providerId = agent, model = model, account = cloudChoices.account(session.id) ?: session.account)
    }

    /** The current access level of a chat, or null when its computer has no per-chat access. */
    suspend fun currentAccess(session: Session): String? {
        return try {
            val config =
                if (source is Source.Cloud) cloudSettings(session) ?: return null
                else {
                    val client = rpc?.takeIf { it.canonical && connected } ?: return null
                    CanonicalWorkspace(client).chatConfig(session.id)
                }
            AccessLevel.sandbox(config.text("sandbox") ?: AccessLevel.ASK)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            null
        }
    }

    /** Changes a chat's access level; the next message runs under it. */
    fun setAccess(level: String, session: Session) = action {
        if (source is Source.Cloud) {
            val config = cloudConfig(session) ?: return@action
            updateCloudChoices {
                it.pick(
                    CloudChatChoices.Field.Sandbox,
                    AccessLevel.sandbox(level),
                    session.id,
                    config.text("sandbox").orEmpty(),
                )
            }
            return@action
        }
        val client = rpc?.takeIf { it.canonical && connected } ?: return@action
        CanonicalWorkspace(client).setAccess(session.id, level)
    }

    suspend fun readFile(path: String): List<String> {
        val session = selectedSession ?: throw ClientException("Open a chat first.")
        val epoch = generation
        val selection = sessionGeneration
        rpc?.takeIf { it.canonical }
            ?.let { client ->
                val file =
                    client.call(
                        "ReadWorkspaceFile",
                        obj("chatId" to session.id.json(), "path" to path.json()),
                    )
                val text =
                    file.text("text")
                        ?: throw ClientException("This file has no readable text content.")
                check(epoch == generation && selection == sessionGeneration) { "The selected chat changed." }
                if (file.flag("truncated")) error = "Showing the host's truncated file preview."
                val lines = withContext(Dispatchers.Default) { text.split('\n') }
                check(epoch == generation && selection == sessionGeneration) { "The selected chat changed." }
                return lines
            }
        val result =
            rpc?.call(
                "git.reviewFileContents",
                obj(
                    "folderId" to session.projectId.json(),
                    "path" to path.json(),
                    "worktreeId" to session.worktreeId?.json(),
                ),
            ) ?: throw ClientException("Reconnect to view this file.")
        val content =
            result.text("newContent")
                ?: throw ClientException("This file was removed or has no text content.")
        check(epoch == generation && selection == sessionGeneration) { "The selected chat changed." }
        val lines = withContext(Dispatchers.Default) { content.split('\n') }
        check(epoch == generation && selection == sessionGeneration) { "The selected chat changed." }
        return lines
    }

    suspend fun listDirectory(directory: String, cursor: String? = null): JsonElement {
        val session = selectedSession ?: throw ClientException("Open a chat first.")
        val client = rpc ?: throw ClientException("Reconnect to browse files.")
        require(client.canonical) { "File browsing requires the Rust host." }
        val epoch = generation
        val result = client.call("ListWorkspaceDirectory", obj("chatId" to session.id.json(), "directory" to directory.json(), "cursor" to cursor?.json()))
        check(epoch == generation && selectedSession?.id == session.id) { "The selected chat changed." }
        return result
    }

    /**
     * Sends one session command that isn't a message. A cloud chat's goes through the cloud API,
     * which admits it and hands it to the computer.
     */
    private suspend fun deliver(command: JsonElement, chatId: String, commandId: String, workspace: CanonicalWorkspace) {
        val cloudWorkspace = (source as? Source.Cloud)?.chat?.workspaceId
        if (cloudWorkspace != null)
            cloud.submitTaskCommand(cloudWorkspace, CloudTaskCommands.request(commandId, chatId, command))
        else workspace.queue(chatId, command)
    }

    private fun forgetConversation() {
        cloudJob?.cancel()
        conversation = null
        chatGone = null
        cloudRead = null
    }

    /** What the open cloud chat is saved with: by the server where it keeps that, else its computer. */
    private suspend fun cloudConfig(session: Session): JsonElement? {
        conversation?.takeIf { selectedSession?.id == session.id }?.settings?.settings?.let { return it }
        val client = rpc?.takeIf { it.canonical && connected } ?: return null
        return CanonicalWorkspace(client).chatConfig(session.id, addedTo(session))
    }

    /** What the open cloud chat's next message runs with; null when that is the chat's own to say. */
    private suspend fun cloudSettings(session: Session): JsonElement? =
        try {
            cloudConfig(session)?.let { withLevel(cloudChoices.applied(it, session.id), session) }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            null
        }

    /** [config] with the reasoning level picked here, when its model has that level. */
    private fun withLevel(config: JsonElement, session: Session): JsonElement {
        val level = sessionModelOptions[archiveKey(session)]?.get("reasoning") ?: return config
        val model = catalog.firstOrNull { it.id == config.text("harness") }?.models?.firstOrNull { it.id == config.text("model") }
        return if (model?.reasoning?.options.orEmpty().any { it.id == level }) config.setting("reasoning", level.json()) else config
    }

    /** Takes in what the server says of the open chat's messages and settings. */
    private fun show(fresh: CloudConversation, chat: String) {
        val before = conversation?.settings
        if (fresh != conversation) conversation = fresh
        if (fresh.queue != queue) queue = fresh.queue
        val config = fresh.settings?.takeIf { it != before }?.settings ?: return
        updateCloudChoices { it.settle(chat, config) }
        // A level picked here stands until the chat is saved with another model or level.
        fun saved(value: JsonElement?) = listOf("harness", "model", "reasoning").map { value?.text(it) }
        val known = before?.settings
        if (known != null && saved(known) != saved(config))
            selectedSession?.takeIf { it.id == chat }?.let { sessionModelOptions.remove(archiveKey(it)) }
        showNext(config, chat)
    }

    /** Shows the agent and model a cloud chat's next message runs on, given what the chat is saved with. */
    private fun showNext(config: JsonElement, chat: String) {
        val next = cloudChoices.applied(config, chat)
        val open = selectedSession?.takeIf { it.id == chat } ?: return
        val shown =
            open.copy(
                providerId = next.text("harness") ?: open.providerId,
                model = next.text("model") ?: open.model,
                account = next.account,
            )
        if (shown != open) selectedSession = shown
    }

    /**
     * Follows what the cloud keeps of the open chat, whether or not its computer is there: what
     * became of its messages, its settings and, until the computer answers, its transcript.
     */
    private fun followCloud(sessionId: String, current: UUID) {
        cloudJob?.cancel()
        val workspaceId = (source as? Source.Cloud)?.chat?.workspaceId ?: return
        if (catalogOf != workspaceId) {
            // Another chat's models, or a computer's.
            modelsJob?.cancel()
            modelsJob = null
            catalogOf = null
            catalog.clear()
            logins = null
            models.clear()
            modelsProblem = null
        }
        cloudJob =
            viewModelScope.launch {
                while (isActive && current == sessionGeneration) {
                    if (foreground && inputsReady && launches[sessionId] == null) {
                        if (catalogOf != workspaceId) refreshModels()
                        refreshCloudQueue(sessionId, current)
                    }
                    val lively =
                        !inputsReady ||
                            launches[sessionId] != null ||
                            activeTurnId != null ||
                            queue.rows.isNotEmpty() ||
                            outboxRows.isNotEmpty() ||
                            recordedMessages.isNotEmpty()
                    delay(if (!inputsReady) 100 else if (lively) 3_000 else 15_000)
                }
            }
    }

    /** Retries a message that ended unfinished, or stops showing it. */
    fun settle(notice: MessageRecord, retry: Boolean) = action {
        val workspaceId = (source as? Source.Cloud)?.chat?.workspaceId ?: return@action
        if (notice.messageId in actingOnQueue) return@action
        val current = sessionGeneration
        actingOnQueue.add(notice.messageId)
        try {
            val verb = if (retry) CloudMessages.Verb.Retry else CloudMessages.Verb.Dismiss
            cloud.act(workspaceId, selectedSession?.id ?: return@action, notice.messageId, verb)
        } finally {
            if (current == sessionGeneration) {
                actingOnQueue.remove(notice.messageId)
                selectedSession?.let { followCloud(it.id, current) }
            }
        }
    }

    /**
     * Keeps [queue] up to date with a computer's while the chat is open. Never throws: a host without
     * a queue just shows none.
     */
    private suspend fun followQueue(client: RpcClient, sessionId: String, current: UUID) {
        while (currentCoroutineContext().isActive && current == sessionGeneration) {
            try {
                client.stream("WatchQueue", obj("chatId" to sessionId.json())).collect { frame ->
                    if (current != sessionGeneration) throw CancellationException()
                    val fresh = MessageQueue.parse(frame)
                    if (fresh != queue) queue = fresh
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {}
            delay(5_000)
        }
    }

    /**
     * Reads the open chat from the cloud: what changed of its records since the last read, and, until
     * its computer answers, its transcript. True when the records were read.
     */
    private suspend fun refreshCloudQueue(sessionId: String, current: UUID): Boolean {
        val workspaceId = (source as? Source.Cloud)?.chat?.workspaceId ?: return false
        val key = selectedSession?.takeIf { it.id == sessionId }?.let(::archiveKey) ?: return false
        fun open() = current == sessionGeneration && selectedSession?.id == sessionId
        val answered =
            try {
                do {
                    val since = conversation?.revision
                    val page = cloud.records(workspaceId, sessionId, since)
                    if (!open()) return false
                    // Into what is known now: a message may have been taken back meanwhile.
                    val known = (conversation ?: CloudConversation()).merged(page)
                    show(known, sessionId)
                } while (page.more && known.revision != since)
                chatGone = null
                true
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (gone: ConversationGone) {
                if (open()) chatGone = gone.message
                false
            } catch (_: Exception) {
                false
            }
        // Once the computer answers, its transcript takes over.
        if (synced) return answered
        try {
            val last = cloudRead
            val read = cloud.history(workspaceId, sessionId, last)
            if (!open()) return answered
            cloudRead = read
            if (!synced && read.messages.isNotEmpty() && read.messages !== last?.messages) {
                val merged = CloudHistory.merge(vault.readHistory(key), read.messages)
                if (open() && !synced) {
                    transcript.restore(merged)
                    rebuildRows()
                }
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {}
        return answered
    }

    /** Sends a waiting message now, or removes it; true once it has left the queue. */
    suspend fun act(action: QueueAction, row: MessageQueue.Row): Boolean {
        val session = selectedSession ?: return false
        if (row.id in actingOnQueue) return false
        val current = sessionGeneration
        actingOnQueue.add(row.id)
        try {
            val workspaceId = (source as? Source.Cloud)?.chat?.workspaceId
            if (workspaceId == null)
                return CanonicalWorkspace(rpc ?: return false).act(action, row, session.id)
            if (action == QueueAction.Remove) {
                // Saved first: the server is asked to cancel it until it answers, and then it is gone.
                app.outbox.cancel(archiveKey(session), OutboxRow(row.messageId, workspaceId, session.id, "", row.text, organizationId = account.workspace.organizationId), discard = true)
                if (current == sessionGeneration) queue = queue.copy(rows = queue.rows.filterNot { it.id == row.id })
                return true
            }
            cloud.act(workspaceId, session.id, row.messageId, CloudMessages.Verb.JoinTurn)
            if (current == sessionGeneration) queue = queue.copy(rows = queue.rows.filterNot { it.id == row.id })
            return true
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            if (current == sessionGeneration) {
                error = failure.message ?: "The queued message could not be changed."
                refreshCloudQueue(session.id, current)
            }
            return false
        } finally {
            if (current == sessionGeneration) actingOnQueue.remove(row.id)
        }
    }

    fun actOnQueue(action: QueueAction, row: MessageQueue.Row) = action { act(action, row) }

    /** Takes a waiting message back into the composer, ahead of anything typed since. */
    fun rewrite(row: MessageQueue.Row) = action {
        val current = sessionGeneration
        val session = selectedSession ?: return@action
        (source as? Source.Cloud)?.chat?.let { chat ->
            // Saved first: once the server says it is cancelled, the outbox gives its text and files back.
            app.outbox.cancel(archiveKey(session), OutboxRow(row.messageId, chat.workspaceId, session.id, "", row.text, row.attachments, organizationId = account.workspace.organizationId))
            focusComposer = true
            return@action
        }
        if (!act(QueueAction.Remove, row) || current != sessionGeneration) return@action
        val typed = draft.trim()
        draft = if (typed.isEmpty()) row.text else row.text + "\n\n" + draft
        draftRevision++
        scheduleInputs()
        focusComposer = true
    }

    fun stop() = action {
        val session = selectedSession ?: return@action
        rpc?.takeIf { it.canonical }
            ?.let {
                deliver(CanonicalWorkspace.interruptCommand, session.id, uuid(), CanonicalWorkspace(it))
                return@action
            }
        val turn = activeTurnId ?: return@action
        rpc?.call(
            "messages.interrupt",
            obj(
                "sessionId" to session.id.json(),
                "commandId" to uuid().json(),
                "expectedTurnId" to turn.json(),
            ),
        )
    }

    /** The cloud chat [catalog] is of; null when it is a connected computer's, or empty. */
    private var catalogOf: String? = null
    private var modelsJob: Job? = null

    /** Why the open cloud chat's models can't be listed right now, when they can't. */
    var modelsProblem by mutableStateOf<String?>(null)
        private set

    /** Why the open chat's model can't be changed right now; null when it can. */
    val modelsBlocked: String?
        get() =
            when {
                // The cloud answers for the chat, whatever its computer is doing.
                source is Source.Cloud -> chatGone
                !synced -> "This computer isn’t connected. You can change the model once it is back."
                catalog.isEmpty() -> "This computer hasn’t listed its models yet."
                else -> null
            }

    /** The accounts the agents of [catalog] can run on; null until the computer or the cloud said. */
    var logins by mutableStateOf<List<AgentLogin>?>(null)
        private set

    /** Reads the open cloud chat's models again, or a computer's accounts: one may have been added since. */
    fun refreshModels() {
        if (modelsJob?.isActive == true) return
        modelsJob = viewModelScope.launch { if (source is Source.Cloud) loadModels() else loadLogins() }
    }

    private suspend fun loadLogins() {
        val epoch = generation
        val listed = rpc?.let { AgentLogin.load(it) } ?: return
        if (epoch == generation) logins = listed
    }

    private suspend fun loadModels() {
        val epoch = generation
        val chat = (source as? Source.Cloud)?.chat?.workspaceId
        var connected: List<AgentLogin>? = null
        val providers =
            if (chat != null)
                try {
                    // One list, awake or asleep: the server holds each message to it.
                    cloud.models(chat).also { connected = it.logins() }.listed().modelProviders()
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    if (epoch == generation && catalogOf != chat) modelsProblem = "Couldn’t load this chat’s models."
                    return
                }
            else
                ModelProvider.parse(
                    rpc?.let { if (it.canonical) CanonicalWorkspace(it).catalog() else it.call("model.catalog") } ?: return
                )
        if (epoch != generation) return
        catalogOf = chat
        modelsProblem = null
        this.catalog.clear()
        this.catalog.addAll(providers)
        logins = connected
        models.clear()
        models.addAll(
            providers.flatMap { provider ->
                provider.models.map { ModelChoice(provider.id, it.id, it.label) }
            }
        )
    }

    fun loadBranches() = action {
        val project = selectedProject ?: return@action
        branches.clear()
        val epoch = generation
        val result: List<Branch> =
            rpc?.let {
                if (it.canonical) CanonicalWorkspace(it).branches(project.id)
                else
                    it.call("git.branches", obj("folderId" to project.id.json()))
                        .decode<List<Branch>>()
            } ?: return@action
        if (epoch == generation && selectedProject?.id == project.id) {
            branches.clear()
            branches.addAll(result)
        }
    }

    private val checkoutModes = mutableStateMapOf<String, String>()

    /** The checkout mode a new chat in this project starts with. */
    fun checkoutMode(projectId: String?): CheckoutMode =
        CheckoutMode.default(projectId, checkoutModes)

    fun rememberCheckoutMode(projectId: String?, mode: CheckoutMode) {
        if (projectId == null || mode !in CheckoutMode.available(projectId)) return
        if (checkoutModes[projectId] == mode.name) return
        checkoutModes[projectId] = mode.name
        val snapshot = checkoutModes.toMap()
        action { vault.write("new-chat-modes", WireJson.encodeToString(snapshot)) }
    }

    /** What a new chat starts with besides its place and first message. */
    data class NewChatSetup(
        val agent: String,
        val model: String,
        val options: Map<String, String> = emptyMap(),
        val access: String = AccessLevel.ASK,
        val plan: Boolean = false,
        /** The account to run on, when one was picked. */
        val account: String? = null,
    )

    fun createChat(
        setup: NewChatSetup,
        branch: Branch?,
        fresh: Boolean,
        initialPrompt: String = "",
        done: () -> Unit,
    ) {
        if (busy) return
        createError = null
        viewModelScope.launch {
            busy = true
            try {
                if ((initialPrompt.isNotBlank() || newChatFiles.isNotEmpty()) && !AIConsent.request())
                    return@launch
                createChatNow(setup, branch, fresh, initialPrompt, done)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Throwable) {
                createError =
                    if (RequestOutcome.uncertain(failure) && branch != null && !branch.current)
                        "The connection dropped while checking out ${branch.name}. Try again; it will not be checked out or created twice."
                    else if (RequestOutcome.uncertain(failure))
                        "The connection dropped while creating the chat. Try again; it will not be created twice."
                    else failure.message ?: "Could not create the chat. Try again."
            } finally {
                busy = false
                creatingStep = null
            }
        }
    }

    private suspend fun createChatNow(
        setup: NewChatSetup,
        branch: Branch?,
        fresh: Boolean,
        initialPrompt: String,
        done: () -> Unit,
    ) {
        val project = selectedProject ?: throw ClientException("Choose a connected project.")
        val client = rpc ?: throw ClientException("Connecting to your computer. Try again in a moment.")
        val epoch = generation
        val archiveIdentity = identity()
        val isolated = fresh || (branch != null && !branch.current)
        // Refuse before recording an intent: a request that is never sent is not uncertain.
        require(!isolated || project.id != CanonicalWorkspace.PROJECTLESS) {
            "Choose a project to use a worktree or another branch."
        }
        // Branch selection is a server-side checkout; surface errors before creating a chat.
        if (!client.canonical && branch != null && !branch.current && !fresh)
            client.call(
                "git.switchBranch",
                obj(
                    "folderId" to project.id.json(),
                    "branch" to branch.name.json(),
                    "remote" to branch.remote?.json(),
                ),
            )
        val intentKey = "chat-create:$archiveIdentity:${project.id}"
        creatingStep = "files"
        val files = uploadNewChatFiles(client)
        if (epoch != generation) throw ClientException("The computer changed before the chat started.")
        creatingStep = "chat"
        val wanted =
            obj(
                "projectId" to project.id.json(),
                "providerId" to setup.agent.json(),
                "model" to setup.model.json(),
                "runtimeMode" to AccessLevel.cloudRuntimeMode(setup.access).json(),
                "sandbox" to if (client.canonical) AccessLevel.sandbox(setup.access).json() else null,
                "permissionMode" to (if (setup.plan) "plan" else "default").json(),
                "attachments" to if (files.isEmpty()) null else JsonArray(files),
                "modelOptions" to
                    (setup.options + setup.account?.let { mapOf(AgentLogin.OPTION to it) }.orEmpty())
                        .takeIf { it.isNotEmpty() }
                        ?.let { chosen -> JsonObject(chosen.mapValues { it.value.json() }) },
                "workspacePolicy" to obj("_tag" to (if (fresh) "fresh" else "main").json()),
            )
        // An earlier attempt may have reached the host before the connection dropped. When this
        // host can tell, a request that never landed is dropped; one that did is opened again.
        val stored = vault.read(intentKey)?.let(WireJson::parseToJsonElement)
        var body = wanted
        if (stored != null && stored.field("body") != wanted) {
            val landed =
                !client.canonical ||
                    CanonicalWorkspace(client).exists(requireNotNull(stored.text("id")))
            if (landed) body = stored.field("body").jsonObject else vault.write(intentKey, null)
        }
        val recovered = body != wanted
        val (request, savedPrompt) = vault.prepareChatIntent(intentKey, body, initialPrompt)
        val response =
            try {
                if (client.canonical)
                    obj(
                        "initialSession" to
                            WireJson.encodeToJsonElement(
                                CanonicalWorkspace(client)
                                    .create(
                                        request,
                                        branch.takeUnless { recovered },
                                        request.field("workspacePolicy").text("_tag") == "fresh",
                                    )
                            )
                    )
                else client.call("chat.create", request)
            } catch (failure: Throwable) {
                if (!RequestOutcome.uncertain(failure)) vault.write(intentKey, null)
                throw failure
            }
        val created: Session = response.field("initialSession").decode()
        val savedFiles = request.array("attachments")
        if (savedPrompt.isNotBlank() || savedFiles.isNotEmpty() || initialPrompt != savedPrompt) {
            val operation = requireNotNull(request.text("operationId"))
            val item =
                PendingMessage(
                    operation,
                    UUID.nameUUIDFromBytes(("initial:" + operation).toByteArray()).toString(),
                    created.id,
                    savedPrompt.trim(),
                    attachments = savedFiles,
                )
            val first = savedPrompt.isNotBlank() || savedFiles.isNotEmpty()
            vault.updateMetadata("$archiveIdentity|${created.id}") { record ->
                var updated =
                    if (!first || record.pending.any { it.id == item.id }) record
                    else record.copy(pending = record.pending + item)
                if (initialPrompt != savedPrompt)
                    updated =
                        updated.copy(
                            draftRevision = updated.draftRevision + 1,
                            draft = initialPrompt,
                        )
                updated
            }
        }
        vault.write(intentKey, null)
        NewChatMemory.update {
            it.pick(setup.agent, setup.model)
                .pick(project.id, project.remoteRepository ?: project.repositoryId, placeKey(source ?: return@update it))
                .copy(cloud = false)
        }
        if (epoch == generation) {
            clearNewChat()
            focusComposer = true
            newChatOpen = false
            selectSession(created)
            done()
            loadSessions()
            if (recovered || initialPrompt != savedPrompt)
                error =
                    if (initialPrompt != savedPrompt)
                        "Opened the chat from your earlier attempt. Your new message is in the composer."
                    else "Opened the chat from your earlier attempt."
        } else {
            done()
            error = "Chat created on the original computer. Open it there to continue."
        }
    }

    fun permission(id: String, allow: Boolean) = action {
        rpc?.call(
            "permission.decide",
            obj(
                "requestId" to id.json(),
                "decision" to obj("_tag" to (if (allow) "AllowOnce" else "Deny").json()),
            ),
        )
    }

    fun answer(id: String, answers: JsonArray) = action {
        selectedSession ?: return@action
        AIConsent.require()
        val session = selectedSession ?: return@action
        rpc?.takeIf { it.canonical }
            ?.let { client ->
                val interaction =
                    interactions.firstOrNull { it.text("id") == id }
                        ?: throw ClientException("This question is no longer pending.")
                deliver(
                    CanonicalWorkspace.answerCommand(id, interaction.array("questions"), answers),
                    session.id,
                    uuid(),
                    CanonicalWorkspace(client),
                )
                return@action
            }
        rpc?.call(
            "session.answerQuestion",
            obj(
                "sessionId" to session.id.json(),
                "commandId" to uuid().json(),
                "itemId" to id.json(),
                "answers" to answers,
            ),
        )
    }

    fun plan(id: String, outcome: String) = action {
        selectedSession ?: return@action
        // Declining a plan sends nothing you wrote.
        if (outcome == "approved") AIConsent.require()
        val session = selectedSession ?: return@action
        rpc?.call(
            "session.plan.respond",
            obj(
                "sessionId" to session.id.json(),
                "commandId" to uuid().json(),
                "toolCallId" to id.json(),
                "outcome" to outcome.json(),
            ),
        )
    }

    fun loadDiff(scope: String) {
        diffJob?.cancel()
        patches.clear()
        val session = selectedSession ?: return
        val client = rpc ?: return
        val current = sessionGeneration
        diffJob = action {
            diffLoading = true
            try {
                if (client.canonical) {
                    val snapshot = CanonicalWorkspace(client).diff(session.id, scope)
                    val loaded =
                        withContext(Dispatchers.Default) {
                            snapshot.array("files").map { file ->
                                val path = requireNotNull(file.text("path"))
                                val block =
                                    GitPatch.file(
                                        snapshot.text("patch").orEmpty(),
                                        path,
                                        file.text("oldPath"),
                                    )
                                Patch(
                                    path,
                                    DiffLine.parse(block.orEmpty()),
                                    scope,
                                    snapshot.flag("truncated"),
                                    if (block == null && !file.flag("binary"))
                                        "Patch unavailable for this file."
                                    else if (file.flag("binary")) "Binary file" else null,
                                )
                            }
                        }
                    if (current == sessionGeneration) patches.addAll(loaded)
                    return@action
                }

                client
                    .stream(
                        "git.reviewPatches",
                        obj(
                            "folderId" to session.projectId.json(),
                            "scope" to scope.json(),
                            "worktreeId" to session.worktreeId?.json(),
                        ),
                    )
                    .collect { frame ->
                        val result = frame.field("result")
                        val lines =
                            withContext(Dispatchers.Default) {
                                DiffLine.parse(result.text("patch").orEmpty())
                            }
                        if (current == sessionGeneration)
                            patches.add(
                                Patch(
                                    frame.text("path") ?: "Unknown file",
                                    lines,
                                    result.text("mode").orEmpty(),
                                    result.flag("truncated"),
                                    frame.text("error"),
                                )
                            )
                    }
            } finally {
                diffLoading = false
            }
        }
    }

    fun closeDiff() {
        diffJob?.cancel()
    }

    fun openAttachment(reference: JsonElement, sessionId: String) = action {
        require(selectedSession?.id == sessionId) { "Open this chat to view its attachments." }
        val client = rpc ?: throw ClientException("Reconnect to view this attachment.")
        var result =
            if (client.canonical) reference
            else
                client.call(
                    "attachments.read",
                    obj("id" to reference.field("id"), "sessionId" to sessionId.json()),
                ) ?: throw ClientException("Reconnect to view this attachment.")
        val encoded =
            if (client.canonical) ""
            else result.text("bytes") ?: throw ClientException("Missing attachment data.")
        require(encoded.length <= 100 * 1024 * 1024 * 4 / 3 + 8) {
            "Attachment exceeds the supported size."
        }
        val file =
            withContext(Dispatchers.IO) {
                val directory = java.io.File(app.cacheDir, "previews").apply { mkdirs() }
                directory
                    .listFiles()
                    ?.filter { System.currentTimeMillis() - it.lastModified() > 86_400_000 }
                    ?.forEach { it.delete() }
                val name =
                    (reference.text("originalName") ?: "Attachment")
                        .substringAfterLast('/')
                        .substringAfterLast('\\')
                        .takeLast(100)
                java.io.File(directory, "${uuid()}-$name").also {
                    try {
                        if (client.canonical)
                            it.outputStream().use { output ->
                                result =
                                    CanonicalWorkspace(client)
                                        .download(
                                            // A file sent from here is known by its path alone.
                                            (reference.text("path") ?: reference.text("id"))
                                                ?: throw ClientException(
                                                    "Missing host attachment path."
                                                ),
                                            output,
                                        )
                            }
                        else it.writeBytes(Base64.decode(encoded, Base64.DEFAULT))
                    } catch (failure: Throwable) {
                        it.delete()
                        throw failure
                    }
                }
            }
        val uri =
            androidx.core.content.FileProvider.getUriForFile(
                app,
                "${BuildConfig.APPLICATION_ID}.files",
                file,
            )
        val intent =
            android.content
                .Intent(android.content.Intent.ACTION_VIEW)
                .setDataAndType(
                    uri,
                    result.text("mimeType")
                        ?: reference.text("mimeType")
                        ?: "application/octet-stream",
                )
                .addFlags(
                    android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION or
                        android.content.Intent.FLAG_ACTIVITY_NEW_TASK
                )
        try {
            app.startActivity(intent)
        } catch (_: android.content.ActivityNotFoundException) {
            throw ClientException("No installed app can open this file type.")
        }
    }

    fun removeAttachment(ref: JsonElement) = action {
        attachments.remove(ref)
        val key = selectedSession?.let(::archiveKey) ?: return@action
        val refs = attachments.toList()
        vault.updateMetadata(key) { it.copy(attachments = refs) }
    }

    /** A picked file's name and type. */
    private fun describe(uri: Uri): Pair<String, String> {
        val resolver = app.contentResolver
        val name =
            resolver
                .query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                ?.use { if (it.moveToFirst()) it.getString(0) else null }
                ?: "Attachment"
        return name to (resolver.getType(uri) ?: "application/octet-stream")
    }

    /** Runs [use] on a file here: the shared one itself, or a copy of one another app holds. */
    private suspend fun <T> onThisPhone(uri: Uri, use: suspend (java.io.File) -> T): T {
        if (uri.scheme == "file") return use(java.io.File(requireNotNull(uri.path)))
        val cache = java.io.File.createTempFile("attachment", null, app.cacheDir)
        try {
            val input = app.contentResolver.openInputStream(uri) ?: throw ClientException("Could not open this file.")
            input.use { from ->
                cache.outputStream().use { to ->
                    val buffer = ByteArray(64 * 1024)
                    while (true) {
                        currentCoroutineContext().ensureActive()
                        val count = from.read(buffer)
                        if (count < 0) break
                        to.write(buffer, 0, count)
                    }
                }
            }
            return use(cache)
        } finally {
            cache.delete()
        }
    }

    /** Adds files to the open chat's message, one after another. */
    fun attach(uris: List<Uri>) = action {
        val current = sessionGeneration
        for (uri in uris) {
            if (current != sessionGeneration) return@action
            attaching { chat ->
                val (name, mime) = describe(uri)
                onThisPhone(uri) { upload(it, name, mime, chat) {} }
            }
        }
    }

    /** Adds a file of this app's to the open chat's message; false when the chat can't take one now. */
    suspend fun attach(file: java.io.File, name: String, mime: String, progress: (Float) -> Unit): Boolean =
        attaching { chat -> upload(file, name, mime, chat, progress) }

    /** The chat a file goes to, whatever is on screen by the time it is sent. */
    private class Receiver(val client: RpcClient, val session: Session, val cloud: Boolean)

    private suspend fun attaching(upload: suspend (Receiver) -> JsonElement): Boolean {
        if (uploading || !synced) return false
        val session = selectedSession ?: return false
        val key = archiveKey(session)
        val current = sessionGeneration
        val chat = Receiver(rpc ?: return false, session, source is Source.Cloud)
        uploading = true
        try {
            val ref = withContext(Dispatchers.IO) { upload(chat) }
            vault.updateMetadata(key) { it.copy(attachments = it.attachments + ref) }
            // Also when the chat was opened anew meanwhile, as a link to it does.
            if (selectedSession?.let(::archiveKey) == key) attachments.add(ref)
            return true
        } finally {
            if (current == sessionGeneration) uploading = false
        }
    }

    /** Sends a file to the chat's computer. Your own computers take any size. */
    private suspend fun upload(
        file: java.io.File,
        name: String,
        mime: String,
        chat: Receiver,
        progress: (Float) -> Unit,
    ): JsonElement {
        val client = chat.client
        if (chat.cloud && file.length() > CloudLaunchFiles.MAXIMUM_BYTES)
            throw ClientException("$name is too large. Cloud chats take files up to 20 MB.")
        if (client.canonical) return CanonicalWorkspace(client).upload(file, name, mime, progress)
        val total = file.length()
        if (total > 100L * 1024 * 1024) throw ClientException("Update Zuse on the computer to send it files over 100 MB.")
        val uploadId = uuid()
        val chunk = ByteArray(2 * 1024 * 1024)
        var offset = 0L
        var result: JsonElement = JsonNull
        file.inputStream().use { input ->
            do {
                currentCoroutineContext().ensureActive()
                var size = 0
                while (size < chunk.size) {
                    val read = input.read(chunk, size, chunk.size - size)
                    if (read < 0) break
                    size += read
                }
                val base =
                    obj(
                        "sessionId" to chat.session.id.json(),
                        "mimeType" to mime.json(),
                        "originalName" to name.json(),
                        "bytes" to Base64.encodeToString(chunk.copyOf(size), Base64.NO_WRAP).json(),
                    )
                result =
                    if (total <= chunk.size) client.call("attachments.upload", base)
                    else
                        client.call(
                            "attachments.uploadChunk",
                            JsonObject(
                                base +
                                    mapOf(
                                        "uploadId" to uploadId.json(),
                                        "offset" to offset.json(),
                                        "totalBytes" to total.json(),
                                    )
                            ),
                        )
                offset += size
                require((offset == total) == (result != JsonNull)) { "The file upload did not complete." }
            } while (offset < total)
        }
        require(result.text("id") != null)
        return obj("id" to result.field("id"), "mimeType" to mime.json(), "originalName" to name.json())
    }

    /**
     * Takes a computer off the list. [fromAccount] also ends its link to the account, for every
     * device; without it a paired computer that is linked too stays listed through the account.
     */
    fun removeComputer(key: String, fromAccount: Boolean, done: () -> Unit = {}) = action {
        if (drop(key, fromAccount)) done()
    }

    /**
     * Joins an older entry of a computer into its current one, which keeps its own pairing and
     * chats. The older one goes everywhere it was listed, or it would come back from the account.
     */
    fun mergeComputer(old: String, current: String, done: () -> Unit = {}) = action {
        val target = targetFor(current)
        if (old == current || target == null) return@action
        val wasOpen = currentPlace == old
        val wasFiltered = placeFilter == old
        if (!drop(old, fromAccount = true)) return@action
        if (wasFiltered) placeFilter = current
        if (wasOpen) connect(target)
        done()
    }

    /** Nothing changes here unless the account let go of the computer. */
    private suspend fun drop(key: String, fromAccount: Boolean): Boolean {
        val device = deviceFor(key)
        val linked =
            if (device == null) computers.firstOrNull { "computer:${it.environmentId}" == key } ?: return false
            else if (fromAccount) accountComputer(device)
            else null
        if (linked != null) {
            val epoch = account.identity
            cloud.unlinkEnvironment(linked.environmentId)
            if (epoch != account.identity) return false
            val linkedKey = "computer:${linked.environmentId}"
            unlinked += linked.environmentId
            if (currentPlace == linkedKey) disconnect()
            computers.removeAll { it.environmentId == linked.environmentId }
            lastSeen.remove(linkedKey)
            syncConnections()
            vault.write("catalog:$linkedKey", null)
            app.homeWidgets.forget { it == linkedKey }
            refreshCloud()
        }
        if (device != null) forget(device)
        return true
    }

    private suspend fun forget(device: SavedDevice) {
        if ((source as? Source.Device)?.device?.id == device.id) disconnect()
        tunnels.drop(device.id)
        val remaining = devices.filterNot { it.id == device.id }
        vault.write("devices", WireJson.encodeToString(remaining))
        devices.remove(device)
        lastSeen.remove("device:${device.id}")
        knownRoutes.remove(device.id)
        vault.write("catalog:device:${device.id}", null)
        app.homeWidgets.forget { it == "device:${device.id}" }
        syncConnections()
    }

    fun renameDevice(device: SavedDevice, label: String) = action {
        val name = label.trim()
        require(name.isNotEmpty() && name.length <= 80) { "Enter a name up to 80 characters." }
        val renamed = device.copy(label = name)
        val updated = devices.map { if (it.id == device.id) renamed else it }
        vault.write("devices", WireJson.encodeToString(updated))
        devices.clear()
        devices.addAll(updated)
        val current = source
        if (current is Source.Device && current.device.id == device.id) source = Source.Device(renamed)
        syncConnections()
    }

    /** Saves [device], replacing any entry for the same computer. */
    private suspend fun remember(device: SavedDevice, replacing: List<SavedDevice> = emptyList()) {
        val updated = devices.filterNot { saved -> saved.id == device.id || saved in replacing } + device
        vault.write("devices", WireJson.encodeToString(updated))
        devices.clear()
        devices.addAll(updated)
        syncConnections()
    }

    fun pair(link: String, label: String, pin: String? = null, done: () -> Unit) = action {
        if (busy) return@action
        busy = true
        try {
            if (Endpoint.isNativeInvitation(link)) {
                require(pin == null) {
                    "Native invitations use the server's trusted TLS certificate."
                }
                // Debug staging builds reach a local desktop's loopback through `adb reverse`.
                val loopbackReachable = BuildConfig.DEBUG && BuildConfig.DEPLOYMENT_PROFILE == "staging"
                if (!loopbackReachable && Invitation.parse(link)?.loopbackOnly == true) throw ClientException(LOOPBACK_LINK)
                val started =
                    withContext(Dispatchers.IO) {
                        NativePairing.request(
                            obj("op" to "start".json(), "link" to link.trim().json())
                        )
                    }
                val handle = requireNotNull(started.long("handle"))
                NativePairing.request(obj("op" to "close".json(), "handle" to handle.json()))
                val address = requireNotNull(started.text("url"))
                val verifier = RpcClient(address, pairingLink = link.trim())
                val identity = try {
                    verifier.connect()
                    requireNotNull(verifier.call("EngineInfo").text("deviceId"))
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (err: Throwable) {
                    val detail = err.message?.takeIf { it.isNotBlank() && it.contains("tried ") }
                    throw ClientException(unreachableHint(Invitation.parse(link), detail = detail))
                } finally { verifier.close() }
                val paired =
                    SavedDevice(
                        uuid(),
                        label.ifBlank { "Computer" },
                        address,
                        "",
                        environmentId = identity,
                        pairingLink = link.trim(),
                    )
                val replaced = SavedComputers.replacedBy(paired, devices)
                val device = paired.copy(id = replaced.firstOrNull()?.id ?: paired.id)
                remember(device, replaced)
                markSeen("device:${device.id}")
                connect(Source.Device(device))
                pairingLink = null
                done()
                return@action
            }

            val pairing = Endpoint.pairing(link)
            val deviceId = vault.read("device-id") ?: uuid().also { vault.write("device-id", it) }
            val result =
                withContext(Dispatchers.IO) {
                    val request =
                        Request.Builder()
                            .url(pairing.http + "/pair")
                            .post(
                                obj(
                                        "code" to pairing.code.json(),
                                        "deviceId" to deviceId.json(),
                                        "deviceLabel" to "Zuse Android".json(),
                                    )
                                    .toString()
                                    .toRequestBody("application/json".toMediaType())
                            )
                            .build()
                    pinnedHttp(pin)
                        .newBuilder()
                        .callTimeout(15, java.util.concurrent.TimeUnit.SECONDS)
                        .readTimeout(15, java.util.concurrent.TimeUnit.SECONDS)
                        .build()
                        .newCall(request)
                        .execute()
                        .use { response ->
                            require(response.isSuccessful) {
                                if (response.code == 410)
                                    "Pairing code expired. Generate a new code."
                                else "Pairing failed. Check the code and address."
                            }
                            WireJson.parseToJsonElement(response.body?.string().orEmpty())
                        }
                }
            val token = result.text("token") ?: throw ClientException("Missing pairing token.")
            require(token.startsWith("zt_"))
            val paired =
                SavedDevice(
                    uuid(),
                    label.ifBlank { "Computer" },
                    pairing.websocket,
                    token,
                    result.text("environmentId"),
                    pin,
                )
            val replaced = SavedComputers.replacedBy(paired, devices)
            val device = paired.copy(id = replaced.firstOrNull()?.id ?: paired.id)
            remember(device, replaced)
            connect(Source.Device(device))
            pairingLink = null
            done()
        } finally {
            busy = false
        }
    }


    // ---- Computers: connection status, SSH and pairing ----

    private val tunnels
        get() = app.tunnels

    /** This phone's connectivity, for explaining why a computer can't be reached. */
    val network: PhoneNetwork
        get() = app.network

    /** When each place last answered (epoch ms), keyed like [places]. */
    val lastSeen = mutableStateMapOf<String, Long>()

    /** The last reason each place couldn't be reached, cleared once it answers. */
    val failures = mutableStateMapOf<String, String>()

    private fun markSeen(key: String) {
        failures.remove(key)
        lastSeen[key] = System.currentTimeMillis()
        val snapshot = lastSeen.toMap()
        viewModelScope.launch {
            runCatching { vault.write("last-seen", WireJson.encodeToString(snapshot)) }
        }
    }

    private suspend fun loadLastSeen() {
        vault.read("last-seen")?.let {
            runCatching { WireJson.decodeFromString<Map<String, Long>>(it) }.getOrNull()?.let(lastSeen::putAll)
        }
    }

    /**
     * Opens a verified connection to a saved computer. SSH computers go through their tunnel
     * when they need one, and fall back to it when their direct routes don't answer.
     */
    private suspend fun deviceClient(
        device: SavedDevice,
        onRoute: ((PairedRouteStatus) -> Unit)? = null,
    ): RpcClient {
        suspend fun open(tunnelled: Boolean): RpcClient {
            val lease = if (tunnelled) tunnels.lease(device) else null
            val routed: ((PairedRouteStatus) -> Unit)? =
                onRoute?.let { report ->
                    { status ->
                        report(
                            if (lease != null && status.kind?.lowercase() == "loopback")
                                status.copy(kind = "ssh", label = RouteClass.Ssh.label)
                            else status
                        )
                    }
                }
            val client =
                try {
                    RpcClient(
                        device.address,
                        token = device.token,
                        http = pinnedHttp(device.certificatePin),
                        pairingLink = lease?.link ?: device.pairingLink,
                        // Every pairing with this computer shares the addresses that worked; over
                        // an SSH tunnel the route is the tunnel, so nothing is remembered.
                        place = if (lease == null) device.environmentId else null,
                        onRoute = routed,
                        onClosed = { lease?.close() },
                    )
                } catch (failure: Throwable) {
                    lease?.close()
                    throw failure
                }
            try {
                try {
                    client.connect()
                } catch (failure: Throwable) {
                    if (lease == null || failure is CancellationException) throw failure
                    throw SshException(
                        "Signed in to ${device.ssh?.display}, but Zuse isn’t answering there.",
                        SshException.Kind.NotRunning,
                    )
                }
                device.environmentId?.let { expected ->
                    val reported =
                        client
                            .call(if (client.canonical) "EngineInfo" else "connect.describe")
                            .text(if (client.canonical) "deviceId" else "environmentId")
                    require(reported == expected) { "The computer identity changed. Pair again." }
                }
            } catch (failure: Throwable) {
                client.close()
                throw failure
            }
            return client
        }
        val ssh = device.ssh
        if (ssh == null || device.tunnel) return open(ssh != null)
        return try {
            withTimeout(DIRECT_BEFORE_SSH_MS) { open(false) }
        } catch (cancelled: CancellationException) {
            if (cancelled !is TimeoutCancellationException) throw cancelled
            open(true)
        } catch (_: Throwable) {
            open(true)
        }
    }

    /** One plain sentence for a computer that didn't answer, based on this phone's network. */
    fun unreachableHint(
        invitation: Invitation?,
        name: String = "the computer",
        detail: String? = null,
    ): String {
        val net = network
        val suffix = detail?.let { " ($it)" } ?: ""
        return when {
            !net.online -> "This phone is offline. Connect to Wi-Fi or mobile data and try again."
            invitation?.routeClass == RouteClass.Tailnet && !net.vpn ->
                "Turn on Tailscale on this phone (Headscale works too), then try again."
            invitation?.routeClass == RouteClass.Lan && !net.wifi ->
                "$name is on your local network$suffix. Join the same Wi-Fi (or turn off mobile data briefly), or use Tailscale or SSH to reach it from anywhere."
            invitation?.routeClass == RouteClass.Lan ->
                "Can’t reach $name$suffix. Check that Zuse is open there, both devices are on the same Wi-Fi, and try disabling mobile data or VPN — or use Tailscale."
            else -> "Can’t reach $name$suffix. Check that it’s awake and Zuse is running."
        }
    }

    data class ComputerStatus(
        val state: ComputerState,
        /** Route in use, such as "Local network", with its round trip when known. */
        val route: String? = null,
        val rttMs: Long? = null,
        val lastSeen: Long? = null,
        val hint: String? = null,
    )

    /** Status of one place for the Computers screen, from its own connection. */
    fun computerStatus(key: String): ComputerStatus {
        val seen = lastSeen[key]
        val connection = connections[key]
        if (connection == null) {
            // A computer that isn't saved, such as a test fixture: only the open link knows.
            if (currentPlace != key) return ComputerStatus(ComputerState.Idle, lastSeen = seen)
            return when {
                connected -> ComputerStatus(ComputerState.Connected, ownRoute?.label, ownRoute?.rttMs, seen)
                connectionIssue != null -> ComputerStatus(ComputerState.Unreachable, lastSeen = seen)
                else -> ComputerStatus(ComputerState.Connecting, lastSeen = seen)
            }
        }
        val route = connection.route
        return when (connection.state) {
            ComputerState.Connected ->
                ComputerStatus(
                    ComputerState.Connected,
                    if (route == PairedRouteStatus.account) route.label
                    else if (connection.tunnelled) RouteClass.Ssh.label
                    else route?.label ?: (connection.target as? Source.Computer)?.let { "Zuse account" },
                    route?.rttMs?.takeIf { !connection.tunnelled },
                    seen,
                )
            ComputerState.Connecting ->
                ComputerStatus(
                    ComputerState.Connecting,
                    route = if (connection.interrupted) "Reconnecting…" else null,
                    lastSeen = seen,
                )
            ComputerState.Unreachable ->
                ComputerStatus(ComputerState.Unreachable, lastSeen = seen, hint = hintFor(key))
            ComputerState.Idle -> ComputerStatus(ComputerState.Idle, lastSeen = seen)
        }
    }

    /** Whether this phone's own Tailscale (or Headscale, which runs as the system VPN) is on. */
    val tailscaleOn: Boolean
        get() = network.vpn

    /** Every address this phone knows for a paired computer, best guess first. */
    private fun routesFor(device: SavedDevice): List<ComputerRoute> =
        connections["device:${device.id}"]?.route?.routes?.takeIf { it.isNotEmpty() }
            ?: knownRoutes[device.id]?.takeIf { it.isNotEmpty() }
            ?: device.pairingLink?.let(Invitation::parse)?.let {
                listOf(ComputerRoute(it.routeClass, ComputerRoute.bare(it.host)))
            }
            ?: emptyList()

    /** The ways to reach a paired computer, Wi-Fi and Tailscale both listed, and which is in use. */
    fun routeRows(key: String): List<ComputerRouteRow> {
        val device = deviceFor(key) ?: return emptyList()
        if (device.pairingLink == null || (device.ssh != null && device.tunnel)) return emptyList()
        val connection = connections[key]
        val current =
            connection?.route?.takeIf { connection.connected }?.let { RouteClass.from(it.kind, it.label) }
        return ComputerRouteRow.rows(routesFor(device), current, tailscaleOn)
    }

    private fun hintFor(key: String): String? {
        val device = devices.firstOrNull { "device:${it.id}" == key }
            ?: return connections[key]?.problem
        val ssh = device.ssh
        if (!network.online) return unreachableHint(null)
        if (ssh != null)
            return failures[key] ?: "Can’t reach ${ssh.display}. Check connection to find out why."
        val routes = routesFor(device)
        if (routes.isEmpty()) return unreachableHint(device.pairingLink?.let(Invitation::parse), device.label)
        return ComputerStatusText.unreachableTip(routes.map { it.kind }.toSet(), device.label, tailscaleOn)
            ?: unreachableHint(device.pairingLink?.let(Invitation::parse), device.label)
    }

    /** Overall dot for the home header: worst state across saved computers. */
    val overallState: ComputerState?
        get() {
            val keys = devices.map { "device:${it.id}" } + linkedComputerKeys
            if (keys.isEmpty()) return null
            val states = keys.map { computerStatus(it).state }
            return when {
                ComputerState.Connected in states && ComputerState.Unreachable !in states -> ComputerState.Connected
                ComputerState.Unreachable in states && ComputerState.Connected !in states -> ComputerState.Unreachable
                ComputerState.Unreachable in states -> ComputerState.Connecting
                ComputerState.Connecting in states -> ComputerState.Connecting
                else -> ComputerState.Idle
            }
        }

    private val linkedComputerKeys: List<String>
        get() = linkedComputers.map { "computer:${it.environmentId}" }

    fun deviceFor(key: String): SavedDevice? = devices.firstOrNull { "device:${it.id}" == key }

    /** Opens chats from one place on the home list, or switches the open computer. */
    fun showPlace(key: String) {
        placeFilter = key
    }

    // ---- Pairing over SSH ----

    enum class SshStep(val title: String) {
        SignIn("Sign in"),
        FindZuse("Find Zuse"),
        StartZuse("Zuse running"),
        Pair("Create pairing"),
        Connect("Connect"),
    }

    data class SshProgress(
        val target: SshTarget,
        val running: SshStep? = null,
        val done: Set<SshStep> = emptySet(),
        val failed: SshStep? = null,
        val message: String? = null,
        val hostKey: String? = null,
        val version: String? = null,
        /** Zuse is installed but not running; the screen offers to start it. */
        val needsStart: Boolean = false,
        /** The computer refused this phone's key; offer to copy it or use a password once. */
        val needsKey: Boolean = false,
        val finished: Boolean = false,
    )

    var sshProgress by mutableStateOf<SshProgress?>(null)
        private set

    var sshPublicKey by mutableStateOf<String?>(null)
        private set

    fun loadSshKey() = action { sshPublicKey = tunnels.identity().publicKey }

    fun resetSsh() {
        if (sshProgress?.running == null) sshProgress = null
    }

    private var sshJob: Job? = null

    /**
     * Signs in to [target], finds or starts Zuse, creates an invitation for this phone and connects,
     * tunnelling through SSH when the computer only listens on loopback.
     */
    fun pairOverSsh(
        target: SshTarget,
        label: String,
        password: String? = null,
        start: Boolean = false,
        keepRunning: Boolean = false,
        alwaysTunnel: Boolean = false,
        done: () -> Unit = {},
    ) {
        if (sshJob?.isActive == true) return
        var progress = SshProgress(target.copy(password = false))
        fun update(next: SshProgress) {
            progress = next
            sshProgress = next
        }
        fun begin(step: SshStep) = update(progress.copy(running = step, failed = null, message = null))
        fun finish(step: SshStep) = update(progress.copy(running = null, done = progress.done + step))
        update(progress)
        sshJob =
            viewModelScope.launch {
                var session: SshSession? = null
                try {
                    begin(SshStep.SignIn)
                    session =
                        try {
                            tunnels.signIn(target, password)
                        } catch (failure: SshException) {
                            if (failure.kind == SshException.Kind.Auth && password == null) {
                                sshPublicKey = tunnels.identity().publicKey
                                update(
                                    progress.copy(
                                        running = null,
                                        failed = SshStep.SignIn,
                                        needsKey = true,
                                        message = failure.message,
                                    )
                                )
                                return@launch
                            }
                            throw failure
                        }
                    val signedIn = session
                    if (password != null) ZuseOverSsh.authorize(signedIn, tunnels.identity().publicKey)
                    update(progress.copy(hostKey = signedIn.hostKey, needsKey = false))
                    finish(SshStep.SignIn)

                    begin(SshStep.FindZuse)
                    val version =
                        ZuseOverSsh.version(signedIn)
                            ?: throw SshException(
                                "Zuse isn’t installed on ${target.host}. Install the Zuse command there, then try again.",
                                SshException.Kind.NoZuse,
                            )
                    update(progress.copy(version = version))
                    val computerName = if (label.isBlank()) ZuseOverSsh.computerName(signedIn) else null
                    finish(SshStep.FindZuse)

                    begin(SshStep.StartZuse)
                    val name = "Zuse on ${android.os.Build.MODEL}"
                    val invitation =
                        try {
                            ZuseOverSsh.pair(signedIn, name)
                        } catch (failure: SshException) {
                            if (failure.kind != SshException.Kind.NotRunning) throw failure
                            if (!start) {
                                update(
                                    progress.copy(
                                        running = null,
                                        failed = SshStep.StartZuse,
                                        needsStart = true,
                                        message = "Zuse is installed but not running on ${target.host}.",
                                    )
                                )
                                return@launch
                            }
                            ZuseOverSsh.start(signedIn, keepRunning)
                            var created: Invitation? = null
                            val deadline = System.currentTimeMillis() + 20_000
                            while (created == null) {
                                delay(1_000)
                                created =
                                    try {
                                        ZuseOverSsh.pair(signedIn, name)
                                    } catch (retry: SshException) {
                                        if (
                                            retry.kind != SshException.Kind.NotRunning ||
                                                System.currentTimeMillis() > deadline
                                        )
                                            throw retry
                                        null
                                    }
                            }
                            created
                        }
                    update(progress.copy(needsStart = false))
                    finish(SshStep.StartZuse)
                    finish(SshStep.Pair)
                    signedIn.close()
                    session = null

                    begin(SshStep.Connect)
                    val existing =
                        devices.firstOrNull {
                            it.ssh?.host.equals(target.host, true) &&
                                it.ssh?.user == target.user &&
                                it.ssh?.port == target.port
                        }
                    var device =
                        SavedDevice(
                            existing?.id ?: uuid(),
                            label.trim().ifEmpty {
                                computerName
                                    ?: if (target.host.any { it.isLetter() } && ':' !in target.host)
                                        target.host.substringBefore('.')
                                    else target.host
                            },
                            invitation.origin,
                            "",
                            pairingLink = invitation.link,
                            ssh = target.copy(hostKey = signedIn.hostKey, password = false),
                            tunnel = alwaysTunnel || invitation.loopbackOnly,
                        )
                    val client = deviceClient(device)
                    val identity =
                        try {
                            requireNotNull(client.call("EngineInfo").text("deviceId"))
                        } finally {
                            client.close()
                        }
                    device = device.copy(environmentId = identity)
                    remember(device, devices.filter { it.environmentId == identity || it.id == existing?.id })
                    markSeen("device:${device.id}")
                    finish(SshStep.Connect)
                    update(progress.copy(finished = true))
                    connect(Source.Device(device))
                    done()
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (failure: Throwable) {
                    update(
                        progress.copy(
                            failed = progress.running ?: SshStep.Connect,
                            running = null,
                            message = failure.message ?: "Something went wrong over SSH.",
                        )
                    )
                } finally {
                    session?.close()
                }
            }
    }

    fun cancelSsh() {
        sshJob?.cancel()
        sshProgress = null
    }

    /** Checks one computer now, step by step, for the Check connection screen. */
    data class CheckStep(val title: String, val ok: Boolean?, val detail: String? = null)

    val checkSteps = mutableStateListOf<CheckStep>()
    var checking by mutableStateOf(false)
        private set

    /** Check connection found Zuse stopped on an SSH computer, which this phone can start. */
    var checkCanStart by mutableStateOf(false)
        private set

    /** Starts Zuse on an SSH computer and checks the connection again. */
    fun startZuse(device: SavedDevice, keepRunning: Boolean) {
        val ssh = device.ssh ?: return
        if (checking) return
        checking = true
        checkCanStart = false
        viewModelScope.launch {
            val started =
                runCatching {
                    tunnels.signIn(ssh, null).use { ZuseOverSsh.start(it, keepRunning) }
                }
            checking = false
            started
                .onSuccess {
                    delay(2_000)
                    if (currentPlace == "device:${device.id}") reconnect()
                    checkConnection(device)
                }
                .onFailure { checkSteps.add(CheckStep("Start Zuse", false, it.message)) }
        }
    }

    fun checkConnection(device: SavedDevice) {
        if (checking) return
        checking = true
        checkCanStart = false
        checkSteps.clear()
        viewModelScope.launch {
            fun add(step: CheckStep) = checkSteps.add(step)
            try {
                val net = network
                add(
                    CheckStep(
                        "Phone network",
                        net.online,
                        listOfNotNull(
                                if (net.wifi) "Wi-Fi" else if (net.online) "Mobile data" else "Offline",
                                if (net.vpn) "VPN on (Tailscale or Headscale)" else null,
                            )
                            .joinToString(" · "),
                    )
                )
                if (!net.online) return@launch
                device.ssh?.let { ssh ->
                    val started = System.nanoTime()
                    val ok =
                        runCatching { tunnels.signIn(ssh, null).close() }
                            .fold({ null }, { it.message ?: "SSH sign-in failed." })
                    add(
                        CheckStep(
                            "SSH to ${ssh.display}",
                            ok == null,
                            ok ?: "Signed in in ${(System.nanoTime() - started) / 1_000_000} ms",
                        )
                    )
                }
                val started = System.nanoTime()
                var route: PairedRouteStatus? = null
                val client =
                    runCatching {
                            withTimeout(30_000) { deviceClient(device) { route = it } }
                        }
                        .getOrElse {
                            val stopped = it is SshException && it.kind == SshException.Kind.NotRunning
                            checkCanStart = stopped
                            add(
                                CheckStep(
                                    "Reach Zuse",
                                    false,
                                    if (stopped) "${it.message} Start it from here." else if (device.ssh != null) it.message
                                    else hintFor("device:${device.id}") ?: it.message,
                                )
                            )
                            return@launch
                        }
                try {
                    val connectMs = (System.nanoTime() - started) / 1_000_000
                    add(CheckStep("Reach Zuse", true, "Verified this computer in $connectMs ms"))
                    val pingStarted = System.nanoTime()
                    client.call("EngineInfo")
                    val rtt = (System.nanoTime() - pingStarted) / 1_000_000
                    add(
                        CheckStep(
                            "Round trip",
                            true,
                            listOfNotNull(route?.label, "$rtt ms").joinToString(" · "),
                        )
                    )
                    markSeen("device:${device.id}")
                } finally {
                    client.close()
                }
            } finally {
                checking = false
            }
        }
    }

    companion object {
        const val CLOUD_PLACE = ChatList.CLOUD_PLACE
        /** How long computers stay connected after leaving the app, for a quick return. */
        private const val BACKGROUND_GRACE_MS = 120_000L
        private const val DIRECT_BEFORE_SSH_MS = 8_000L

        /** How long a chat a link names may take to be listed: its computer answers first. */
        private const val CHAT_LINK_WAIT_MS = 15_000L
        private const val LEAD_WAIT_MS = 4_000L

        /** The same for a paired computer that is on the account too. */
        private const val DIRECT_BEFORE_ACCOUNT_MS = 4_000L
        private const val SSH_BEFORE_ACCOUNT_MS = 20_000L
        const val LOOPBACK_LINK =
            "This link only works on that computer. On it, turn on Settings → Devices → Direct connections, or run zuse serve --lan, then create a new link. You can also connect with SSH."
    }

    override fun onCleared() {
        releaseRpc()
        allConnections.forEach { it.close() }
        app.progress.computers = { emptyList() }
        app.homeWidgets.computers = { emptyMap() }
        app.homeWidgets.openComputer = { null }
        super.onCleared()
    }

    // Last, so that everything above exists by the time any of this runs: a read that is answered
    // at once carries straight on.
    init {
        viewModelScope.launch { app.outbox.events.collect(::outboxChanged) }
        sharing.start()
        app.progress.computers = { connections.values.mapNotNull { it.client } }
        app.homeWidgets.computers = { connections.mapValues { it.value.client } }
        app.homeWidgets.openComputer = { currentPlace.takeIf { it != CLOUD_PLACE } }
        action {
            vault.read("devices")?.let {
                devices.addAll(WireJson.decodeFromString<List<SavedDevice>>(it))
            }
            loadLastSeen()
            vault.read("computer-routes")?.let {
                runCatching { WireJson.decodeFromString<Map<String, List<ComputerRoute>>>(it) }
                    .getOrNull()
                    ?.let(knownRoutes::putAll)
            }
            syncConnections()
            vault.read("cloud-chat-choices")?.let {
                runCatching { WireJson.decodeFromString<CloudChatChoices>(it) }
                    .getOrNull()
                    ?.let { saved -> cloudChoices = saved }
            }
            vault.read("new-chat-modes")?.let {
                checkoutModes.putAll(WireJson.decodeFromString<Map<String, String>>(it))
            }
            account.hydrate()
            signedIn = account.signedIn
            app.progress.refresh()
            startOutbox()
            // Records from before the vault kept an index join it, so deleting the account can
            // tell them apart.
            if (vault.hasUnindexed()) runCatching { vault.adopt(accountLegacyRecords()) }
            if (signedIn) refreshCloud()
            val previous = vault.read("last-source")?.let(WireJson::parseToJsonElement)
            // Whoever opened a chat meanwhile keeps it.
            if (previous != null && source == null) {
                val target: Source = previous.field("source").decode()
                if (
                    (target is Source.Device && devices.any { it.id == target.device.id }) ||
                        (signedIn &&
                            previous.text("account") ==
                                if (target is Source.Cloud) account.cloudIdentity else account.identity)
                )
                    // A cloud chat left open comes back without waking a computer that went to sleep.
                    connect(target, wake = false)
            }
        }
    }

    private fun action(block: suspend () -> Unit): Job =
        viewModelScope.launch {
            try {
                block()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Throwable) {
                error = failure.message ?: "The operation failed. Try again."
            }
        }
}
