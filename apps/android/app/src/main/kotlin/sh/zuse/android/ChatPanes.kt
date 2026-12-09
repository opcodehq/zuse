package sh.zuse.android

import androidx.compose.animation.*
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Article
import androidx.compose.material.icons.automirrored.outlined.MergeType
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch
import sh.zuse.core.*

val ChatPaneKind.defaultTitle: String
    get() =
        when (this) {
            ChatPaneKind.Session -> "Session"
            ChatPaneKind.Threads -> "Threads"
            ChatPaneKind.PullRequests -> "Pull requests"
            ChatPaneKind.Issues -> "Issues"
            ChatPaneKind.Terminal -> "Terminal"
            ChatPaneKind.Files -> "Files"
            ChatPaneKind.Docs -> "Docs"
            ChatPaneKind.Overview -> "Overview"
            ChatPaneKind.Changes -> "Changes"
            ChatPaneKind.PullRequest -> "Pull request"
            ChatPaneKind.File -> "File"
            ChatPaneKind.Document -> "Document"
            ChatPaneKind.Subagent -> "Agent"
        }

val ChatPaneKind.icon: ImageVector
    get() =
        when (this) {
            ChatPaneKind.Session -> Icons.Outlined.ChatBubbleOutline
            ChatPaneKind.Threads -> Icons.Outlined.Forum
            ChatPaneKind.PullRequests,
            ChatPaneKind.PullRequest -> Icons.AutoMirrored.Outlined.MergeType
            ChatPaneKind.Issues -> Icons.Outlined.Adjust
            ChatPaneKind.Terminal -> Icons.Outlined.Terminal
            ChatPaneKind.Files -> Icons.Outlined.FolderOpen
            ChatPaneKind.Docs,
            ChatPaneKind.Document -> Icons.Outlined.Description
            ChatPaneKind.Overview -> Icons.Outlined.Bolt
            ChatPaneKind.Changes -> Icons.Outlined.Difference
            ChatPaneKind.File -> Icons.AutoMirrored.Outlined.Article
            ChatPaneKind.Subagent -> Icons.Outlined.Groups
        }

/** Everything a chat's panes need from the chat page that hosts them. */
class ChatPaneScope(val workspace: WorkspaceViewModel, val chat: Session) {
    val store: ChatPaneStore
        get() = workspace.panes

    val chatId: String
        get() = chat.id

    fun open(kind: ChatPaneKind, target: String? = null, title: String = kind.defaultTitle): ChatPane =
        store.open(chatId, kind, target, title)

    fun close(pane: String) = store.close(chatId, pane)

    /** Adds a session to this chat and brings its pane to the front. */
    fun newSession() {
        if (!workspace.addsSessions || chatId in store.addingSession) return
        store.addingSession.add(chatId)
        workspace.viewModelScope.launch {
            try {
                val added = workspace.createSession(chat)
                open(ChatPaneKind.Session, added.id, added.title)
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                workspace.error = failure.message ?: "Couldn't add a session."
            } finally {
                store.addingSession.remove(chatId)
            }
        }
    }

    /** The session in one of this chat's panes. */
    fun session(pane: ChatPane): Session =
        workspace.addedSessions(chat).firstOrNull { it.id == pane.target }
            ?: Session(
                pane.target.orEmpty(),
                chat.projectId,
                pane.title,
                chat.providerId,
                chat.model,
                threadId = chat.id,
            )

    /** Sessions without a pane. */
    val closedSessions: List<Session>
        get() {
            val deck = store.deck(chatId)
            return workspace.addedSessions(chat).filter { deck.paneForSession(it.id) == null }
        }
}

/** A picker row another part of the app adds, like a Zapper's issues or a chat's pull request. */
data class ChatPaneTile(
    val kind: ChatPaneKind,
    val title: String,
    val count: Int? = null,
    val target: String? = null,
)

/**
 * Content for pane kinds that other parts of the app provide (pull requests and Zappers). Each
 * registers what its panes show and which tiles the picker offers for a chat; kinds nobody provides
 * show a quiet placeholder.
 */
object ChatPaneProviders {
    val content = mutableMapOf<ChatPaneKind, @Composable (ChatPaneScope, ChatPane) -> Unit>()
    val tiles = mutableListOf<(ChatPaneScope) -> List<ChatPaneTile>>()
}

/**
 * A chat's pages side by side: the chat first, then its other sessions, opened panes after them, and
 * the picker last. Swipe between them; the dots in the header show where you are.
 */
@Composable
fun ChatPaneHost(
    workspace: WorkspaceViewModel,
    chat: Session,
    modifier: Modifier = Modifier,
    conversation: @Composable (session: Session, front: Boolean) -> Unit,
) {
    val scope = remember(workspace, chat.id) { ChatPaneScope(workspace, chat) }
    val store = workspace.panes
    val deck = store.deck(chat.id)
    val pages = deck.pages
    val pager = rememberPagerState(initialPage = deck.focusIndex) { store.deck(chat.id).pages.size }
    val added = workspace.addedSessions(chat)
    val complete = workspace.knowsAllSessions()
    // Sessions started elsewhere get their pages here too.
    LaunchedEffect(chat.id, added, complete) { store.sync(chat.id, added, complete) }
    // A page opened or closed elsewhere comes into view.
    LaunchedEffect(chat.id, deck.focus, pages.size) {
        val target = store.deck(chat.id).focusIndex
        if (pager.currentPage != target && !pager.isScrollInProgress) pager.animateScrollToPage(target)
    }
    // A swipe that settles on another page brings it to the front.
    LaunchedEffect(chat.id, pager) {
        snapshotFlow { pager.settledPage }
            .distinctUntilChanged()
            .collect { page ->
                store.deck(chat.id).pageIds.getOrNull(page)?.let { store.focus(chat.id, it) }
            }
    }
    // The one live transcript and composer go to the session in front.
    LaunchedEffect(chat.id, deck.focus) {
        val current = store.deck(chat.id)
        val front =
            when {
                current.focus == ChatPaneDeck.MAIN -> chat
                current.focusedPane?.kind == ChatPaneKind.Session -> scope.session(current.focusedPane!!)
                else -> null
            }
        if (front != null && workspace.selectedSession?.id != front.id) workspace.selectSession(front)
    }
    // A closed pane takes its keyboard with it.
    val focus = androidx.compose.ui.platform.LocalFocusManager.current
    LaunchedEffect(deck.focus) { focus.clearFocus() }
    var hint by remember { mutableStateOf(false) }
    var openedCount by remember(chat.id) { mutableIntStateOf(deck.panes.size) }
    LaunchedEffect(deck.panes.size) {
        if (deck.panes.size > openedCount && !store.hintShown) {
            store.hintShown = true
            hint = true
            delay(4_000)
            hint = false
        }
        openedCount = deck.panes.size
    }
    Box(modifier) {
        val uriHandler = androidx.compose.ui.platform.LocalUriHandler.current
        // Pull requests linked from the chat open beside it, as their own pane.
        val openPullRequest: (PullRequestLink) -> Unit = { link ->
            if (workspace.pullRequests.available)
                scope.open(ChatPaneKind.PullRequest, link.url, "Pull request #${link.number}")
            else runCatching { uriHandler.openUri(link.url) }
        }
        CompositionLocalProvider(LocalChatPanes provides scope, LocalPullRequestOpener provides openPullRequest) {
        HorizontalPager(
            state = pager,
            modifier = Modifier.fillMaxSize(),
            key = { index -> store.deck(chat.id).pageIds.getOrElse(index) { "page:$index" } },
            pageSpacing = 8.dp,
        ) { index ->
            val page = store.deck(chat.id).pages.getOrNull(index) ?: return@HorizontalPager
            val selected = workspace.selectedSession?.id
            Box(
                Modifier.fillMaxSize().semantics {
                    // Only the page in front is read; the others are off screen.
                    if (page.id != store.deck(chat.id).focus) invisibleToUser()
                }
            ) {
                when (page) {
                    ChatPanePage.Main -> conversation(chat, chat.id == selected)
                    is ChatPanePage.Pane ->
                        if (page.pane.kind == ChatPaneKind.Session) {
                            val session = scope.session(page.pane)
                            conversation(session, session.id == selected)
                        } else ChatPaneContent(scope, page.pane)
                    ChatPanePage.Selection -> PaneSelection(scope)
                }
            }
        }
        }
        AnimatedVisibility(
            hint,
            Modifier.align(Alignment.CenterEnd),
            enter = fadeIn() + slideInHorizontally { it / 2 },
            exit = fadeOut(),
        ) {
            PaneEdgeHint { hint = false }
        }
    }
}

/** An edge cue the first time a pane opens: where the panes went. */
@Composable
private fun PaneEdgeHint(onDismiss: () -> Unit) {
    Row(
        Modifier.clickable(onClick = onDismiss)
            .background(
                androidx.compose.ui.graphics.Brush.horizontalGradient(
                    listOf(Color.Transparent, MaterialTheme.colorScheme.background.copy(alpha = .96f))
                )
            )
            .padding(start = 56.dp, end = 10.dp, top = 32.dp, bottom = 32.dp)
            .semantics(mergeDescendants = true) {},
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(
            "Swipe to see\nall panes",
            style = MaterialTheme.typography.bodyLarge,
            textAlign = TextAlign.End,
        )
        Box(
            Modifier.size(4.dp, 46.dp)
                .clip(CircleShape)
                .background(MaterialTheme.colorScheme.onSurface)
        )
    }
}

/** Dots under a chat's title: how many pages it has and which is in front. */
@Composable
fun ChatPageDots(count: Int, index: Int, onClick: (() -> Unit)? = null) {
    val shown = count.coerceAtMost(9)
    val place = index.coerceIn(0, (shown - 1).coerceAtLeast(0))
    Row(
        Modifier.clip(CircleShape)
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
            .padding(horizontal = 10.dp, vertical = 5.dp)
            .semantics(mergeDescendants = true) {
                contentDescription = "Page ${index + 1} of $count"
                if (onClick != null) role = Role.Button
            },
        horizontalArrangement = Arrangement.spacedBy(5.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        repeat(shown) { dot ->
            val current = dot == place
            Box(
                Modifier.size(6.dp)
                    .scale(if (current) 1f else .83f)
                    .clip(CircleShape)
                    .background(MaterialTheme.colorScheme.onSurface.copy(alpha = if (current) 1f else .25f))
            )
        }
    }
}

/** Every page of a chat, to jump to one or close the one in front. */
@Composable
fun ChatPagesMenu(workspace: WorkspaceViewModel, chat: Session, expanded: Boolean, onDismiss: () -> Unit) {
    val store = workspace.panes
    val deck = store.deck(chat.id)
    ZuseMenu(expanded, onDismiss, alignEnd = false, minWidth = 240.dp) {
        MenuLabel("Panes")
        deck.pages.forEach { page ->
            val (title, icon) =
                when (page) {
                    ChatPanePage.Main -> (chat.title.ifBlank { "Chat" }) to Icons.Outlined.ChatBubbleOutline
                    is ChatPanePage.Pane -> page.pane.title.ifBlank { page.pane.kind.defaultTitle } to page.pane.kind.icon
                    ChatPanePage.Selection -> "Open a pane…" to Icons.Outlined.Add
                }
            MenuItem(title, icon, selected = page.id == deck.focus) { store.focus(chat.id, page.id) }
        }
        deck.focusedPane?.let { pane ->
            MenuDivider()
            MenuItem("Close ${pane.title.ifBlank { pane.kind.defaultTitle }}", Icons.Outlined.Close) {
                store.close(chat.id, pane.id)
            }
        }
    }
}

// MARK: Picker

/** The last page: the panes this chat can open. */
@Composable
private fun PaneSelection(scope: ChatPaneScope) {
    val workspace = scope.workspace
    // Shells this chat already has, refreshed whenever the picker comes into view.
    var terminals by remember(scope.chatId) { mutableStateOf<List<TerminalSessionInfo>>(emptyList()) }
    val client = workspace.paneClient.takeIf { workspace.connected }
    LaunchedEffect(client, scope.store.deck(scope.chatId).focus) {
        if (scope.store.deck(scope.chatId).focus != ChatPaneDeck.SELECTION) return@LaunchedEffect
        terminals =
            client?.let { runCatching { TerminalClient(it).list(scope.chatId) }.getOrNull() } ?: emptyList()
    }
    // A Zapper's conversation has no checkout of its own to review.
    val zapperChat = workspace.zappers.keepsChat(scope.chatId)
    val tiles = buildList {
        if (workspace.connected && !zapperChat) add(ChatPaneTile(ChatPaneKind.Changes, "Changes"))
        // Terminals and files need the current engine protocol.
        if (client != null) {
            add(ChatPaneTile(ChatPaneKind.Terminal, "Terminals", terminals.size.takeIf { it > 0 }))
            add(ChatPaneTile(ChatPaneKind.Files, "Files"))
        }
        ChatPaneProviders.tiles.forEach { addAll(it(scope)) }
    }
    LazyColumn(
        Modifier.fillMaxSize().widthIn(max = 560.dp),
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 24.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterVertically),
    ) {
        // A Zapper's conversation is its only session.
        if (workspace.addsSessions && !zapperChat) {
            item("new-session") {
                val adding = scope.chatId in scope.store.addingSession
                PaneTile(
                    Icons.Outlined.Add,
                    "New session",
                    accent = true,
                    busy = adding,
                    enabled = !adding,
                    onClick = scope::newSession,
                )
            }
        }
        items(scope.closedSessions, key = { "session:${it.id}" }) { session ->
            PaneTile(ChatPaneKind.Session.icon, session.title.ifBlank { "New chat" }) {
                scope.open(ChatPaneKind.Session, session.id, session.title)
            }
        }
        items(tiles, key = { "tile:${it.kind}:${it.target}" }) { tile ->
            PaneTile(tile.kind.icon, tile.title, count = tile.count) { openTile(scope, tile, terminals) }
        }
        if (tiles.isEmpty() && !workspace.connected)
            item("offline") {
                Text(
                    "Connect to your computer to open terminals and files beside this chat.",
                    Modifier.fillMaxWidth().padding(top = 40.dp),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }
    }
}

private fun openTile(scope: ChatPaneScope, tile: ChatPaneTile, terminals: List<TerminalSessionInfo>) {
    when (tile.kind) {
        ChatPaneKind.Terminal -> {
            // Pick up a shell this chat already has before opening another.
            val attached = scope.store.attachedTerminals(scope.chatId)
            val free = terminals.firstOrNull { it.id !in attached }
            if (free != null) scope.open(ChatPaneKind.Terminal, free.id, free.label)
            else scope.open(ChatPaneKind.Terminal, title = "Terminal")
        }
        ChatPaneKind.PullRequest -> scope.open(tile.kind, tile.target, tile.title)
        else -> scope.open(tile.kind, tile.target, tile.kind.defaultTitle)
    }
}

/** One full-width picker row: an accent-tinted icon, the name, and an optional count. */
@Composable
private fun PaneTile(
    icon: ImageVector,
    title: String,
    count: Int? = null,
    accent: Boolean = false,
    busy: Boolean = false,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    val primary = MaterialTheme.colorScheme.primary
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 64.dp)
            .clip(RoundedCornerShape(18.dp))
            .background(MaterialTheme.colorScheme.onSurface.copy(alpha = .06f))
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 14.dp)
            .semantics(mergeDescendants = true) {
                contentDescription = count?.let { "$title, $it" } ?: title
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Box(
            Modifier.size(40.dp).clip(RoundedCornerShape(11.dp)).background(primary.copy(alpha = .14f)),
            contentAlignment = Alignment.Center,
        ) {
            if (busy) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
            else Icon(icon, null, Modifier.size(20.dp), tint = primary)
        }
        Text(
            title,
            Modifier.weight(1f),
            style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
            color = if (accent) primary else MaterialTheme.colorScheme.onSurface,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        if (count != null)
            Text(
                "$count",
                Modifier.clip(CircleShape)
                    .background(MaterialTheme.colorScheme.onSurface.copy(alpha = .08f))
                    .padding(horizontal = 8.dp, vertical = 2.dp),
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
    }
}

// MARK: Pane chrome

/** A pane's title row: what it is, its own actions, and a close button. */
@Composable
fun PaneTitleBar(pane: ChatPane, onClose: () -> Unit, actions: @Composable RowScope.() -> Unit = {}) {
    Row(
        Modifier.fillMaxWidth().height(52.dp).padding(start = 18.dp, end = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(pane.kind.icon, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(
            pane.title.ifBlank { pane.kind.defaultTitle },
            Modifier.weight(1f).semantics { heading() },
            style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold, fontSize = 17.sp),
            maxLines = 1,
            overflow = TextOverflow.MiddleEllipsis,
        )
        actions()
        IconButton(onClick = onClose, modifier = Modifier.size(36.dp)) {
            Box(
                Modifier.size(30.dp).clip(CircleShape).background(MaterialTheme.colorScheme.onSurface.copy(alpha = .07f)),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    Icons.Outlined.Close,
                    "Close ${pane.title.ifBlank { pane.kind.defaultTitle }}",
                    Modifier.size(16.dp),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

/** One opened pane: its header and content. */
@Composable
private fun ChatPaneContent(scope: ChatPaneScope, pane: ChatPane) {
    val uri = androidx.compose.ui.platform.LocalUriHandler.current
    Column(Modifier.fillMaxSize()) {
        PaneTitleBar(pane, { scope.close(pane.id) }) {
            val link = pane.target
            if (pane.kind == ChatPaneKind.PullRequest && link != null)
                SmallIcon(Icons.Outlined.OpenInBrowser, "Open on GitHub", { runCatching { uri.openUri(link) } })
        }
        Box(Modifier.weight(1f).fillMaxWidth()) {
            val target = pane.target
            val provided = ChatPaneProviders.content[pane.kind]
            when {
                provided != null -> provided(scope, pane)
                pane.kind == ChatPaneKind.Changes ->
                    ChangesPane(scope.workspace) { path ->
                        scope.open(ChatPaneKind.File, path, path.substringAfterLast('/'))
                    }
                pane.kind == ChatPaneKind.Terminal ->
                    TerminalPane(
                        scope.store.terminal(pane, scope.chatId),
                        scope.workspace.paneClient.takeIf { scope.workspace.connected },
                    )
                pane.kind == ChatPaneKind.Subagent && target != null ->
                    SubagentPane(target, scope.workspace.paneClient.takeIf { scope.workspace.connected })
                pane.kind == ChatPaneKind.Files ->
                    FilesPane(scope.store.fileTree(pane, scope.chatId), scope.workspace.paneClient.takeIf { scope.workspace.connected }) { entry ->
                        scope.open(ChatPaneKind.File, entry.path, entry.name)
                    }
                pane.kind == ChatPaneKind.File && target != null ->
                    FileContentsPane(scope.workspace, scope.chatId, target)
                pane.kind == ChatPaneKind.PullRequest ->
                    PaneUnavailable(
                        pane.kind.icon,
                        "Pull requests open in the Pull requests tab for now. Use the button above to see this one on GitHub.",
                    )
                else ->
                    PaneUnavailable(pane.kind.icon, "This pane isn't available on Android yet.")
            }
        }
    }
}

@Composable
fun PaneUnavailable(icon: ImageVector, text: String, action: String? = null, onAction: () -> Unit = {}) {
    Column(
        Modifier.fillMaxSize().padding(32.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Icon(icon, null, Modifier.size(30.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
        Text(
            text,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        if (action != null) OutlinedButton(onClick = onAction) { Text(action) }
    }
}
