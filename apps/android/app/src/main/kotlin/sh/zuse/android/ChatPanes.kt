package sh.zuse.android

import androidx.compose.animation.*
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.composed
import androidx.compose.ui.draw.scale
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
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
            ChatPaneKind.Session -> ZuseIcons.ChatRoundLine
            ChatPaneKind.Threads -> ZuseIcons.ChatRoundLine
            ChatPaneKind.PullRequests,
            ChatPaneKind.PullRequest -> ZuseIcons.PullRequest
            ChatPaneKind.Issues -> ZuseIcons.Issue
            ChatPaneKind.Terminal -> ZuseIcons.Terminal
            ChatPaneKind.Files -> ZuseIcons.FolderOpen
            ChatPaneKind.Docs,
            ChatPaneKind.Document -> ZuseIcons.Document
            ChatPaneKind.Overview -> ZuseIcons.ToolIntern
            ChatPaneKind.Changes -> ZuseIcons.DiffPlusMinus
            ChatPaneKind.File -> ZuseIcons.Document
            ChatPaneKind.Subagent -> ZuseIcons.SummaryAgents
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

/** A picker row another part of the app adds, like an Intern's issues or a chat's pull request. */
data class ChatPaneTile(
    val kind: ChatPaneKind,
    val title: String,
    val count: Int? = null,
    val target: String? = null,
)

/**
 * Content for pane kinds that other parts of the app provide (pull requests and Interns). Each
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
    // The lead's chat has nothing to add, only what a link in it opened.
    val adds = workspace.interns.coordinating(chat.id)?.lead == null
    fun shown(): List<ChatPanePage> = store.deck(chat.id).pages.filter { adds || it != ChatPanePage.Selection }
    val pages = shown()
    val pager = rememberPagerState(initialPage = deck.focusIndex.coerceAtMost(pages.lastIndex)) { shown().size }
    val added = workspace.addedSessions(chat)
    val complete = workspace.knowsAllSessions()
    // Sessions started elsewhere get their pages here too.
    LaunchedEffect(chat.id, added, complete) { store.sync(chat.id, added, complete) }
    // A page opened or closed elsewhere comes into view.
    LaunchedEffect(chat.id, deck.focus, pages.size) {
        // Pages are keyed, so an opened pane shifts the one in view on the next layout; wait for it.
        androidx.compose.runtime.withFrameNanos {}
        val target = store.deck(chat.id).focusIndex
        if (pager.currentPage != target && !pager.isScrollInProgress) pager.animateScrollToPage(target)
    }
    // A swipe that settles on another page brings it to the front. Only a scroll that ends counts:
    // opening a pane shifts the picker's index without one, and must keep the new pane in front.
    LaunchedEffect(chat.id, pager) {
        snapshotFlow { pager.isScrollInProgress }
            .distinctUntilChanged()
            .collect { scrolling ->
                if (!scrolling)
                    store.deck(chat.id).pageIds.getOrNull(pager.settledPage)?.let { store.focus(chat.id, it) }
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
    // Pinch (or "All panes" in the dots menu) zooms out to cards; Back zooms in again.
    val overview = store.isOverview(chat.id)
    var magnification by remember(chat.id) { mutableStateOf<Float?>(null) }
    var lift by remember(chat.id) { mutableStateOf<Pair<String, Float>?>(null) }
    var leaving by remember(chat.id) { mutableStateOf<String?>(null) }
    val motion = rememberCoroutineScope()
    androidx.activity.compose.BackHandler(overview) { store.setOverview(chat.id, false) }
    fun bringForward(id: String) {
        store.focus(chat.id, id)
        store.setOverview(chat.id, false)
    }
    BoxWithConstraints(
        modifier.pinchToZoomOut(
                changed = { magnification = it },
                ended = { amount ->
                    magnification = null
                    if (amount != null)
                        store.setOverview(chat.id, if (overview) amount < 1.12f else amount < .9f)
                },
            )
    ) {
        val density = androidx.compose.ui.platform.LocalDensity.current
        val width = constraints.maxWidth.toFloat()
        val height = constraints.maxHeight.toFloat()
        val pageWidth = maxWidth
        val small = paneOverviewScale(maxWidth.value)
        val target = paneScale(magnification, overview, small)
        val scale by
            androidx.compose.animation.core.animateFloatAsState(
                target,
                if (magnification != null) androidx.compose.animation.core.snap()
                else androidx.compose.animation.core.spring(dampingRatio = .82f, stiffness = 420f),
                label = "pane-scale",
            )
        val progress = ((1 - scale) / (1 - small)).coerceIn(0f, 1f)
        val gap = with(density) { 18.dp.toPx() }
        val spacing = with(density) { 8.dp.toPx() }
        val raise = with(density) { 24.dp.toPx() }
        val labelGap = with(density) { 26.dp.toPx() }
        val surface = MaterialTheme.colorScheme.background
        // The overview sits on a slightly lifted surface.
        Box(Modifier.matchParentSize().background(MaterialTheme.colorScheme.onSurface.copy(alpha = .05f * progress)))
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
            // As cards, the neighbours come into view.
            beyondViewportPageCount = if (progress > 0f) 2 else 0,
            userScrollEnabled = magnification == null,
        ) { index ->
            val page = shown().getOrNull(index) ?: return@HorizontalPager
            val selected = workspace.selectedSession?.id
            val lifted = lift?.takeIf { it.first == page.id }?.second ?: 0f
            val picker = page == ChatPanePage.Selection
            // Where this page sits against the one in front, so cards close up to each other.
            fun shift(): Float {
                val position = index - (pager.currentPage + pager.currentPageOffsetFraction)
                return position * ((width * scale + gap * progress) - (width + spacing))
            }
            Box(Modifier.fillMaxSize()) {
                Box(
                    Modifier.fillMaxSize()
                        .graphicsLayer {
                            translationX = shift()
                            translationY = -raise * progress + lifted
                            scaleX = scale
                            scaleY = scale
                            alpha = if (leaving == page.id) 0f else 1f
                            if (progress > 0f && !picker) {
                                shape = RoundedCornerShape((22f * progress / scale).dp)
                                clip = true
                                shadowElevation = 18.dp.toPx() * progress
                            }
                        }
                        .then(if (progress > 0f && !picker) Modifier.background(surface) else Modifier)
                        .semantics {
                            // Full screen, only the page in front is read; the others are off screen.
                            if (!overview && page.id != store.deck(chat.id).focus) invisibleToUser()
                        }
                ) {
                    Box(
                        Modifier.fillMaxSize().graphicsLayer {
                            // As a card, the page draws a little inside its edges.
                            val inset = if (picker) 1f else 1f - .07f * progress
                            scaleX = inset
                            scaleY = inset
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
                    // In the overview a card is a picture of its page; only the picker stays live.
                    if (overview && !picker)
                        PaneCardCover(
                            title = paneLabel(page, chat)?.first ?: "Pane",
                            closable = page is ChatPanePage.Pane,
                            scale = { scale },
                            open = { bringForward(page.id) },
                            close = { store.close(chat.id, page.id) },
                            changed = { lift = page.id to it },
                            ended = { offset, velocity ->
                                val flung = offset < -height * .22f || (velocity < -700f * density.density && offset < -30f * density.density)
                                motion.launch {
                                    if (!flung) {
                                        androidx.compose.animation.core.animate(offset, 0f) { value, _ -> lift = page.id to value }
                                        lift = null
                                        return@launch
                                    }
                                    androidx.compose.animation.core.animate(
                                        offset,
                                        -(height + 120f * density.density),
                                        animationSpec = androidx.compose.animation.core.tween(220),
                                    ) { value, _ -> lift = page.id to value }
                                    leaving = page.id
                                    store.close(chat.id, page.id)
                                    lift = null
                                    leaving = null
                                }
                            },
                        )
                }
                val label = paneLabel(page, chat)
                if (label != null && progress > .01f)
                    Row(
                        Modifier.align(Alignment.Center)
                            .graphicsLayer {
                                translationX = shift()
                                translationY = height * scale / 2 + labelGap - raise * progress
                                alpha = progress * (1 - (kotlin.math.abs(lifted) / (200f * density.density)).coerceAtMost(1f))
                            }
                            .widthIn(max = pageWidth * scale)
                            .clip(CircleShape)
                            .background(MaterialTheme.colorScheme.onSurface.copy(alpha = .08f))
                            .height(30.dp)
                            .padding(horizontal = 12.dp)
                            .clearAndSetSemantics {},
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(7.dp),
                    ) {
                        Icon(label.second, null, Modifier.size(13.dp), tint = MaterialTheme.colorScheme.primary)
                        Text(
                            label.first,
                            style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold, fontSize = 14.sp),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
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

/** Cards are about 60% of the page on a phone and nearer half on a tablet. */
private fun paneOverviewScale(widthDp: Float): Float =
    if (widthDp <= 0f) .72f else (460f / widthDp).coerceIn(.42f, .74f)

/** The cards' scale: 1 is full screen and [small] the overview, following a pinch live. */
private fun paneScale(magnification: Float?, overview: Boolean, small: Float): Float {
    if (magnification == null) return if (overview) small else 1f
    val live = if (overview) small * magnification else 1 - (1 - magnification) * 1.15f
    return live.coerceIn(small, 1f)
}

/** The name and icon under a card in the overview. The picker has none. */
private fun paneLabel(page: ChatPanePage, chat: Session): Pair<String, ImageVector>? =
    when (page) {
        ChatPanePage.Main -> chat.title.ifBlank { "Chat" } to ZuseIcons.ChatRoundLine
        is ChatPanePage.Pane -> page.pane.title.ifBlank { page.pane.kind.defaultTitle } to page.pane.kind.icon
        ChatPanePage.Selection -> null
    }

/**
 * Two-finger pinch over the pages. It watches before the pages do, so a single finger still scrolls
 * them, and takes the gesture only once the fingers have clearly pinched. A pinch that ends with
 * no fingers lifted cleanly reports null.
 */
private fun Modifier.pinchToZoomOut(changed: (Float) -> Unit, ended: (Float?) -> Unit): Modifier =
    composed {
        val onChanged by rememberUpdatedState(changed)
        val onEnded by rememberUpdatedState(ended)
        pointerInput(Unit) {
            awaitEachGesture {
                awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                var zoom = 1f
                var pinching = false
                try {
                    while (true) {
                        val event = awaitPointerEvent(PointerEventPass.Initial)
                        val pressed = event.changes.count { it.pressed }
                        if (pressed >= 2) {
                            zoom *= event.calculateZoom()
                            if (!pinching && kotlin.math.abs(zoom - 1f) > .04f) pinching = true
                            if (pinching) {
                                onChanged(zoom)
                                event.changes.forEach { it.consume() }
                            }
                        } else if (pinching || pressed == 0) break
                    }
                    if (pinching) onEnded(zoom)
                } catch (cancelled: kotlinx.coroutines.CancellationException) {
                    if (pinching) onEnded(null)
                    throw cancelled
                }
            }
        }
    }

/**
 * Over a card in the overview: a tap brings it back, a swipe up closes it, and for accessibility it
 * is one button with a Close action.
 */
@Composable
private fun BoxScope.PaneCardCover(
    title: String,
    closable: Boolean,
    scale: () -> Float,
    open: () -> Unit,
    close: () -> Unit,
    changed: (Float) -> Unit,
    ended: (offset: Float, velocity: Float) -> Unit,
) {
    val onChanged by rememberUpdatedState(changed)
    val onEnded by rememberUpdatedState(ended)
    Box(
        Modifier.matchParentSize()
            .pointerInput(Unit) { detectTapGestures { open() } }
            .pointerInput(closable) {
                if (!closable) return@pointerInput
                // The card moves and shrinks under the finger, so its own coordinates don't say how
                // far the finger went: undo the card's scale and lift.
                var finger = 0f
                var lastLift = 0f
                val tracker = androidx.compose.ui.input.pointer.util.VelocityTracker()
                // Pulling down only stretches a little.
                fun offset() = if (finger < 0) finger else finger * .18f
                detectVerticalDragGestures(
                    onDragStart = {
                        finger = 0f
                        lastLift = 0f
                        tracker.resetTracking()
                    },
                    onDragEnd = { onEnded(offset(), tracker.calculateVelocity().y) },
                    onDragCancel = { onEnded(0f, 0f) },
                ) { change, amount ->
                    change.consume()
                    val lift = offset()
                    finger += amount * scale() + (lift - lastLift)
                    lastLift = lift
                    tracker.addPosition(change.uptimeMillis, androidx.compose.ui.geometry.Offset(0f, finger))
                    onChanged(offset())
                }
            }
            .clearAndSetSemantics {
                contentDescription = title
                role = Role.Button
                onClick { open(); true }
                if (closable) customActions = listOf(CustomAccessibilityAction("Close") { close(); true })
            }
    )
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
            "Swipe or pinch\nto see all panes",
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
                    ChatPanePage.Main -> (chat.title.ifBlank { "Chat" }) to ZuseIcons.ChatRoundLine
                    is ChatPanePage.Pane -> page.pane.title.ifBlank { page.pane.kind.defaultTitle } to page.pane.kind.icon
                    ChatPanePage.Selection -> "Open a pane…" to ZuseIcons.Plus
                }
            MenuItem(title, icon, selected = page.id == deck.focus) { store.focus(chat.id, page.id) }
        }
        if (deck.pages.size > 1) {
            MenuDivider()
            MenuItem("All panes", ZuseIcons.AutomationTemplates) { store.setOverview(chat.id, true) }
        }
        deck.focusedPane?.let { pane ->
            MenuDivider()
            MenuItem("Close ${pane.title.ifBlank { pane.kind.defaultTitle }}", ZuseIcons.Close) {
                store.close(chat.id, pane.id)
            }
        }
    }
}

// MARK: Picker

/** What a chat can open beside it, and the shells it already has (to reuse before adding one). */
@Composable
private fun paneChoices(scope: ChatPaneScope, load: Boolean): Pair<List<ChatPaneTile>, List<TerminalSessionInfo>> {
    val workspace = scope.workspace
    var terminals by remember(scope.chatId) { mutableStateOf<List<TerminalSessionInfo>>(emptyList()) }
    val client = workspace.paneClient.takeIf { workspace.connected }
    LaunchedEffect(client, load) {
        if (!load) return@LaunchedEffect
        terminals =
            client?.let { runCatching { TerminalClient(it).list(scope.chatId) }.getOrNull() } ?: emptyList()
    }
    // An Intern's conversation has no checkout of its own to review.
    val internChat = workspace.interns.keepsChat(scope.chatId)
    val tiles = buildList {
        if (workspace.connected && !internChat) add(ChatPaneTile(ChatPaneKind.Changes, "Changes"))
        // Terminals and files need the current engine protocol.
        if (client != null) {
            add(ChatPaneTile(ChatPaneKind.Terminal, "Terminals", terminals.size.takeIf { it > 0 }))
            add(ChatPaneTile(ChatPaneKind.Files, "Files"))
        }
        ChatPaneProviders.tiles.forEach { addAll(it(scope)) }
    }
    return tiles to terminals
}

/**
 * The header's + sheet: every pane this chat can open, sessions first, with the panes already open
 * listed so one can be brought forward.
 */
@Composable
fun OpenPaneSheet(workspace: WorkspaceViewModel, chat: Session, onDismiss: () -> Unit) {
    val scope = remember(workspace, chat.id) { ChatPaneScope(workspace, chat) }
    val (tiles, terminals) = paneChoices(scope, true)
    var query by remember { mutableStateOf("") }
    fun shown(title: String) = query.isBlank() || title.contains(query.trim(), ignoreCase = true)
    val deck = scope.store.deck(chat.id)
    val internChat = workspace.interns.keepsChat(chat.id)
    val adding = chat.id in scope.store.addingSession
    ZuseSheet("Open", onDismiss) {
        val searchable =
            tiles.isNotEmpty() || scope.closedSessions.isNotEmpty() || (workspace.addsSessions && !internChat)
        if (searchable) SheetSearchField(query, { query = it })
        val opened = deck.pages.filterIsInstance<ChatPanePage.Pane>().filter {
            shown(it.pane.title.ifBlank { it.pane.kind.defaultTitle })
        }
        if (opened.isNotEmpty())
            GroupedSection("Open now") {
                opened.forEach { page ->
                    GroupedRow(
                        page.pane.title.ifBlank { page.pane.kind.defaultTitle },
                        page.pane.kind.icon,
                        selected = page.id == deck.focus,
                    ) {
                        scope.store.focus(chat.id, page.id)
                        onDismiss()
                    }
                }
            }
        val newSession = workspace.addsSessions && !internChat && shown("New session")
        val sessions = scope.closedSessions.filter { shown(it.title.ifBlank { "New chat" }) }
        if (newSession || sessions.isNotEmpty())
            GroupedSection {
                if (newSession)
                    GroupedRow("New session", ZuseIcons.Plus, accent = true, busy = adding, enabled = !adding) {
                        scope.newSession()
                        onDismiss()
                    }
                sessions.forEach { session ->
                    GroupedRow(session.title.ifBlank { "New chat" }, ChatPaneKind.Session.icon) {
                        scope.open(ChatPaneKind.Session, session.id, session.title)
                        onDismiss()
                    }
                }
            }
        val choices = tiles.filter { shown(it.title) }
        if (choices.isNotEmpty())
            GroupedSection {
                choices.forEach { tile ->
                    GroupedRow(tile.title, tile.kind.icon, value = tile.count?.toString(), chevron = true) {
                        openTile(scope, tile, terminals)
                        onDismiss()
                    }
                }
            }
        val allPanes = deck.pages.size > 2 && shown("All panes")
        if (query.isNotBlank() && opened.isEmpty() && !newSession && sessions.isEmpty() && choices.isEmpty() && !allPanes)
            Text(
                "Nothing called “${query.trim()}”.",
                Modifier.fillMaxWidth().padding(vertical = 24.dp),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
        if (allPanes)
            GroupedSection {
                GroupedRow("All panes", ZuseIcons.AutomationTemplates, chevron = true) {
                    scope.store.setOverview(chat.id, true)
                    onDismiss()
                }
            }
        if (tiles.isEmpty() && !workspace.connected)
            Text(
                "Connect to your computer to open terminals and files beside this chat.",
                Modifier.fillMaxWidth().padding(vertical = 24.dp),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
    }
}

/** The last page: the panes this chat can open. */
@Composable
private fun PaneSelection(scope: ChatPaneScope) {
    val workspace = scope.workspace
    val internChat = workspace.interns.keepsChat(scope.chatId)
    // Shells this chat already has, refreshed whenever the picker comes into view.
    val (tiles, terminals) =
        paneChoices(scope, scope.store.deck(scope.chatId).focus == ChatPaneDeck.SELECTION)
    LazyColumn(
        Modifier.fillMaxSize().widthIn(max = 560.dp),
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 24.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterVertically),
    ) {
        // An Intern's conversation is its only session.
        if (workspace.addsSessions && !internChat) {
            item("new-session") {
                val adding = scope.chatId in scope.store.addingSession
                PaneTile(
                    ZuseIcons.Plus,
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
fun PaneTitleBar(pane: ChatPane, onClose: () -> Unit, action: (@Composable () -> Unit)? = null) {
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
        JoinedButtons {
            action?.invoke()
            JoinedIconButton(
                ZuseIcons.Close,
                "Close ${pane.title.ifBlank { pane.kind.defaultTitle }}",
                if (action != null) Joined.End else Joined.Alone,
                onClose,
            )
        }
    }
}

/** One opened pane: its header and content. */
@Composable
private fun ChatPaneContent(scope: ChatPaneScope, pane: ChatPane) {
    val uri = androidx.compose.ui.platform.LocalUriHandler.current
    Column(Modifier.fillMaxSize()) {
        val link = pane.target.takeIf { pane.kind == ChatPaneKind.PullRequest }
        PaneTitleBar(
            pane,
            { scope.close(pane.id) },
            action =
                link?.let {
                    { JoinedIconButton(ZuseIcons.ArrowUpRight, "Open on GitHub", Joined.Start, { runCatching { uri.openUri(it) } }) }
                },
        )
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
