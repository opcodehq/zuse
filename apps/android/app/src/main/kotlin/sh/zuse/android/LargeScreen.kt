package sh.zuse.android

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.material3.adaptive.currentWindowAdaptiveInfo
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.window.core.layout.WindowWidthSizeClass
import kotlinx.coroutines.delay
import sh.zuse.core.*

/**
 * How the home screen is laid out for the window it has. Phones keep their tab bar; tablets get
 * full-width lists under a floating tab pill; the widest windows get a sidebar beside each list.
 */
internal enum class ShellLayout {
    Phone,
    Tablet,
    Regular,
}

/** Wide enough for a sidebar, a list and a conversation at once. */
private const val REGULAR_MIN_WIDTH = 1100

@Composable
internal fun rememberShellLayout(): ShellLayout {
    val size = currentWindowAdaptiveInfo().windowSizeClass
    val width = LocalConfiguration.current.screenWidthDp
    return when {
        size.windowWidthSizeClass == WindowWidthSizeClass.COMPACT -> ShellLayout.Phone
        width >= REGULAR_MIN_WIDTH -> ShellLayout.Regular
        else -> ShellLayout.Tablet
    }
}

/** The longest a line runs in a tablet list before it truncates, so a preview reads at a glance. */
internal val TabletLine = 920.dp

/** Room a tablet list leaves under its last row so it scrolls clear of the tab pill. */
internal val TabletBarClearance = 72.dp

/**
 * The tablet tab bar: icon-only, on one floating capsule. The selected tab takes the accent colour
 * on a soft pill; More is your account picture once signed in.
 */
@Composable
internal fun TabletTabBar(
    workspace: WorkspaceViewModel,
    selected: HomeTab,
    modifier: Modifier = Modifier,
    select: (HomeTab) -> Unit,
) {
    val needsYou = workspace.zappers.zappers.filter { it.status != ZapperStatus.Archived }.sumOf { it.needsYouCount }
    Surface(
        modifier = modifier.semantics { contentDescription = "Tabs" },
        shape = CircleShape,
        color = MaterialTheme.colorScheme.surfaceContainer,
        border = BorderStroke(.5.dp, MaterialTheme.colorScheme.outlineVariant),
        shadowElevation = 8.dp,
    ) {
        Row(Modifier.padding(4.dp), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
            HomeTab.entries.forEach { tab ->
                val active = selected == tab
                val tint = if (active) brandFill else MaterialTheme.colorScheme.onSurface
                Box(
                    Modifier.size(52.dp, 42.dp)
                        .clip(CircleShape)
                        .background(if (active) MaterialTheme.colorScheme.onSurface.copy(alpha = .09f) else Color.Transparent)
                        .selectable(active, role = Role.Tab, onClick = { if (!active) select(tab) })
                        .semantics {
                            contentDescription = if (tab == HomeTab.PRs) "Pull requests" else tab.title
                            if (tab == HomeTab.Zappers && needsYou > 0) stateDescription = "$needsYou waiting for you"
                        },
                    contentAlignment = Alignment.Center,
                ) {
                    when (tab) {
                        HomeTab.Zappers,
                        HomeTab.PRs ->
                            Icon(
                                painterResource(if (tab == HomeTab.Zappers) R.drawable.ic_zapper else R.drawable.ic_pull_request),
                                null,
                                Modifier.size(19.dp),
                                tint = tint,
                            )
                        HomeTab.More ->
                            if (workspace.signedIn)
                                Box(
                                    Modifier.then(
                                        if (active) Modifier.border(2.dp, brandFill, CircleShape).padding(3.dp) else Modifier
                                    )
                                ) {
                                    AccountAvatar(workspace, 24.dp)
                                }
                            else Icon(Icons.Outlined.MoreHoriz, null, Modifier.size(20.dp), tint = tint)
                        else -> Icon(tab.icon, null, Modifier.size(19.dp), tint = tint)
                    }
                    if (tab == HomeTab.Zappers && needsYou > 0)
                        Box(
                            Modifier.align(Alignment.TopEnd)
                                .padding(top = 1.dp, end = 4.dp)
                                .heightIn(min = 18.dp)
                                .widthIn(min = 18.dp)
                                .clip(CircleShape)
                                .background(ZapperTint.attention)
                                .padding(horizontal = 5.dp)
                                .clearAndSetSemantics {},
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                if (needsYou > 99) "99+" else "$needsYou",
                                fontSize = 11.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = Color.White,
                            )
                        }
                }
            }
        }
    }
}

/** The tab pill floating over a tablet tab, stepping aside for pages and the keyboard. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun BoxScope.TabletTabBarOverlay(
    workspace: WorkspaceViewModel,
    selected: HomeTab,
    shown: Boolean,
    select: (HomeTab) -> Unit,
) {
    val typing = WindowInsets.isImeVisible
    AnimatedVisibility(
        shown && !typing,
        Modifier.align(Alignment.BottomCenter).padding(bottom = 10.dp),
        enter = fadeIn() + slideInVertically { it / 2 },
        exit = fadeOut() + slideOutVertically { it / 2 },
    ) {
        TabletTabBar(workspace, selected, select = select)
    }
}

// MARK: Search

/**
 * Search on a tablet: a full-width field with a close button, chips that narrow it to one kind,
 * and results grouped by kind, across every computer and Zuse Cloud. Before you type it lists your
 * Zappers and recent chats.
 */
@Composable
internal fun TabletSearch(
    workspace: WorkspaceViewModel,
    query: String,
    onQuery: (String) -> Unit,
    close: (() -> Unit)?,
    openChat: (ChatRow) -> Unit,
    openIssue: (IssueEntry) -> Unit,
    bottomPadding: androidx.compose.ui.unit.Dp = TabletBarClearance,
) {
    var scope by rememberSaveable { mutableStateOf<SearchScope?>(null) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) {
        // Search opens ready to type, unless it opened on a query.
        if (query.isEmpty()) {
            delay(350)
            runCatching { focus.requestFocus() }
        }
    }
    val store = workspace.zappers
    val pulls = workspace.pullRequests
    val chats = workspace.chatRows()
    val results = remember(query, store.zappers, chats, pulls.known.size) {
        SearchResults.find(query, store.zappers, chats, pulls.known.values)
    }
    Column(Modifier.fillMaxSize()) {
        Column(
            Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 8.dp, bottom = 10.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Row(
                    Modifier.weight(1f)
                        .height(44.dp)
                        .clip(CircleShape)
                        .background(MaterialTheme.colorScheme.onSurface.copy(alpha = .06f))
                        .border(.5.dp, MaterialTheme.colorScheme.onSurface.copy(alpha = .07f), CircleShape)
                        .padding(horizontal = 16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Icon(Icons.Outlined.Search, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                    Box(Modifier.weight(1f)) {
                        if (query.isEmpty())
                            Text(
                                "Search Zappers, chats, issues and pull requests",
                                fontSize = 17.sp,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        BasicTextField(
                            query,
                            onQuery,
                            Modifier.fillMaxWidth().focusRequester(focus).semantics { contentDescription = "Search" },
                            singleLine = true,
                            textStyle = TextStyle(fontSize = 17.sp, color = MaterialTheme.colorScheme.onSurface),
                            cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                        )
                    }
                    if (query.isNotEmpty())
                        Icon(
                            Icons.Outlined.Cancel,
                            "Clear text",
                            Modifier.size(18.dp).clip(CircleShape).clickable {
                                onQuery("")
                                runCatching { focus.requestFocus() }
                            },
                            tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .7f),
                        )
                }
                if (close != null)
                    Surface(
                        onClick = close,
                        shape = CircleShape,
                        color = MaterialTheme.colorScheme.onSurface.copy(alpha = .06f),
                        modifier = Modifier.size(44.dp).semantics { contentDescription = "Close search" },
                    ) {
                        Box(contentAlignment = Alignment.Center) { Icon(Icons.Outlined.Close, null, Modifier.size(18.dp)) }
                    }
            }
            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                SearchScope.entries.forEach { option ->
                    FilterChip(
                        selected = scope == option,
                        onClick = { scope = if (scope == option) null else option },
                        label = { Text(option.label) },
                        shape = CircleShape,
                    )
                }
            }
        }
        LazyColumn(
            Modifier.fillMaxSize(),
            contentPadding = PaddingValues(start = 20.dp, end = 20.dp, bottom = bottomPadding),
        ) {
            if (results.needle.isEmpty()) recent(workspace, scope, chats, openChat, openIssue)
            else if (results.isEmpty)
                item("none") {
                    NativeEmptyState(Icons.Outlined.Search, "No results", "Nothing matches “${results.needle}”.")
                }
            else found(workspace, results, scope, openChat, openIssue)
        }
    }
}

private fun LazyListScope.group(title: String) {
    item("group:$title") {
        Text(
            title,
            Modifier.fillMaxWidth().padding(top = 14.dp, bottom = 2.dp).heightIn(min = 34.dp).semantics { heading() },
            fontSize = 14.sp,
            fontWeight = FontWeight.Medium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

private fun LazyListScope.recent(
    workspace: WorkspaceViewModel,
    scope: SearchScope?,
    chats: List<ChatRow>,
    openChat: (ChatRow) -> Unit,
    openIssue: (IssueEntry) -> Unit,
) {
    val store = workspace.zappers
    if (scope == null || scope == SearchScope.Zappers) {
        val zappers = store.zappers.filter { it.status != ZapperStatus.Archived }
        if (zappers.isNotEmpty()) {
            group("Zappers")
            items(zappers.take(SearchResults.RECENT_LIMIT), key = { "z:${it.id}" }) { zapperRow(workspace, it) }
        }
    }
    if (scope == null || scope == SearchScope.Chats) {
        val recent = SearchResults.recentChats(chats)
        if (recent.isNotEmpty()) {
            group("Recent chats")
            items(recent, key = { "c:${it.key}" }) { row -> ChatListRow(row, workspace.isOpen(row)) { openChat(row) } }
        }
    }
    if (scope == SearchScope.Issues) {
        val issues = IssueBoard.entries(store.zappers)
        if (issues.isNotEmpty()) {
            group("Issues")
            items(issues.take(SearchResults.RECENT_LIMIT * 2), key = { "i:${it.id}" }) { issueRow(workspace, it, openIssue) }
        }
    }
    if (scope == SearchScope.PullRequests) {
        val pulls = workspace.pullRequests.known.values.sortedByDescending { it.updatedAt }
        if (pulls.isNotEmpty()) {
            group("Recent pull requests")
            items(pulls.take(SearchResults.RECENT_LIMIT * 2), key = { "p:${it.url}" }) { pullRow(workspace, it) }
        }
    }
}

private fun LazyListScope.found(
    workspace: WorkspaceViewModel,
    results: SearchResults,
    scope: SearchScope?,
    openChat: (ChatRow) -> Unit,
    openIssue: (IssueEntry) -> Unit,
) {
    if (results.shows(SearchScope.Zappers, scope) && results.zappers.isNotEmpty()) {
        group("Zappers")
        items(results.zappers, key = { "z:${it.id}" }) { zapperRow(workspace, it) }
    }
    if (results.shows(SearchScope.Chats, scope) && results.chats.isNotEmpty()) {
        group("Chats")
        items(results.chats, key = { "c:${it.key}" }) { row -> ChatListRow(row, workspace.isOpen(row)) { openChat(row) } }
    }
    if (results.shows(SearchScope.Issues, scope) && results.issues.isNotEmpty()) {
        group("Issues")
        items(results.issues.take(30), key = { "i:${it.id}" }) { issueRow(workspace, it, openIssue) }
    }
    if (results.shows(SearchScope.PullRequests, scope) && results.pullRequests.isNotEmpty()) {
        group("Pull requests")
        items(results.pullRequests.take(30), key = { "p:${it.url}" }) { pullRow(workspace, it) }
    }
}

@Composable
private fun zapperRow(workspace: WorkspaceViewModel, zapper: Zapper) {
    Row(
        Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .clickable { workspace.zappers.openConversation(zapper) }
            .padding(vertical = 10.dp)
            .semantics(mergeDescendants = true) {},
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        ZapperTile(zapper, 26.dp)
        Text(zapper.config.name, Modifier.weight(1f, fill = false), fontSize = 17.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (zapper.needsYouCount > 0) ZapperNeedsYouBadge(zapper.needsYouCount)
        Spacer(Modifier.weight(1f))
    }
}

@Composable
private fun issueRow(workspace: WorkspaceViewModel, entry: IssueEntry, open: (IssueEntry) -> Unit) {
    IssueListRow(workspace, entry.issue, workspace.zappers.zapper(entry.zapperID)) { open(entry) }
}

@Composable
private fun pullRow(workspace: WorkspaceViewModel, item: PullRequestListItem) {
    PullRequestRow(item) { PullRequestLink.parse(item.url)?.let { workspace.pullRequests.linked = it } }
}

// MARK: Zapper outline

/**
 * A Zapper in a tablet's full-width list or the sidebar: face, name with a fold chevron when it has
 * threads, its latest line and the time at the far edge. Opening it opens its conversation.
 */
@Composable
internal fun ZapperOutlineHead(
    workspace: WorkspaceViewModel,
    row: ZapperOutlineRow.Head,
    compact: Boolean = false,
    selected: Boolean = false,
    toggle: () -> Unit,
    onLongClick: (() -> Unit)? = null,
) {
    val store = workspace.zappers
    val zapper = row.zapper
    val coordinator = store.chats[zapper.coordinatorChatId]
    val working = store.workingCount(zapper)
    val detail = zapperRowDetail(zapper, coordinator?.lastMessagePreview, working)
    val asks = zapper.status == ZapperStatus.Active && zapper.needsYouCount > 0
    val tile = if (compact) 28.dp else 40.dp
    val chevron by animateFloatAsState(if (row.expanded) 90f else 0f, label = "fold")
    Row(
        Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .background(if (selected) MaterialTheme.colorScheme.onSurface.copy(alpha = .07f) else Color.Transparent)
            .combinedClickable(onClick = { store.openConversation(zapper) }, onLongClick = onLongClick)
            .padding(horizontal = if (compact) 8.dp else 0.dp, vertical = if (compact) 6.dp else 9.dp)
            .semantics(mergeDescendants = true) {
                contentDescription =
                    listOfNotNull(
                            zapper.config.name,
                            detail,
                            zapper.needsYouCount.takeIf { it > 0 }?.let { if (it == 1) "1 thing waiting for you" else "$it things waiting for you" },
                            row.threads.takeIf { it > 0 }?.let { if (it == 1) "1 thread" else "$it threads" },
                        )
                        .joinToString(", ")
                if (row.threads > 0)
                    customActions =
                        listOf(
                            CustomAccessibilityAction(if (row.expanded) "Hide threads" else "Show threads") {
                                toggle()
                                true
                            }
                        )
            },
        verticalAlignment = if (compact) Alignment.CenterVertically else Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(if (compact) 10.dp else 12.dp),
    ) {
        ZapperTile(zapper, tile)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(if (compact) 0.dp else 4.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    zapper.config.name,
                    Modifier.weight(1f, fill = false),
                    fontSize = if (compact) 15.sp else 17.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (row.threads > 0)
                    Box(
                        Modifier.size(28.dp, 22.dp).clip(RoundedCornerShape(6.dp)).clickable(onClick = toggle).clearAndSetSemantics {},
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            Icons.Outlined.ChevronRight,
                            null,
                            Modifier.size(14.dp).rotate(chevron),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f),
                        )
                    }
                Spacer(Modifier.weight(1f))
                if (!compact)
                    coordinator?.lastMessageAt?.let {
                        Text(CompactTime.label(it), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                if (compact && zapper.needsYouCount > 0) ZapperNeedsYouBadge(zapper.needsYouCount)
            }
            if (compact) {
                val status =
                    if (zapper.status != ZapperStatus.Active) zapper.status.label
                    else if (working == 1) "1 thread working"
                    else if (working > 1) "$working threads working"
                    else null
                if (status != null)
                    Text(status, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
            } else
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        detail,
                        Modifier.weight(1f, fill = false).widthIn(max = TabletLine),
                        fontSize = 15.sp,
                        // What the Zapper asks of you reads in the accent colour, like an unread line.
                        color = if (asks) brandFill else MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Spacer(Modifier.weight(1f))
                    if (store.busy[zapper.id] != null) CircularProgressIndicator(Modifier.size(12.dp), strokeWidth = 1.5.dp)
                    else if (zapper.needsYouCount > 0) ZapperNeedsYouBadge(zapper.needsYouCount)
                }
        }
    }
}

/**
 * One of a Zapper's threads, indented under it: how it is doing, its title, then the issue it works
 * on, that issue's pull request and its age. A queued thread opens its Zapper's overview instead.
 */
@Composable
internal fun ZapperOutlineThread(
    workspace: WorkspaceViewModel,
    row: ZapperOutlineRow.Thread,
    compact: Boolean = false,
    overview: () -> Unit,
) {
    val store = workspace.zappers
    val zapper = row.zapper
    val worker = row.worker
    val title = store.title(worker.chatId, worker.objective)
    val issue = zapper.issue(worker.chatId)
    val pull = issue?.pullRequests?.lastOrNull()?.let { PullRequestLink.parse(it.url) }
    val updated = store.chats[worker.chatId]?.lastMessageAt
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Row(
        Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .clickable { if (worker.queued) overview() else store.openChat(worker.chatId, worker.objective, stack = true) }
            .padding(start = if (compact) 8.dp else 0.dp, end = 8.dp, top = if (compact) 4.dp else 8.dp, bottom = if (compact) 4.dp else 8.dp)
            .semantics(mergeDescendants = true) {
                contentDescription =
                    listOfNotNull(title, row.rank.label, issue?.code, pull?.let { "pull request ${it.number}" }).joinToString(", ")
            },
        verticalAlignment = Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(if (compact) 10.dp else 12.dp),
    ) {
        Box(Modifier.width(if (compact) 28.dp else 40.dp).height(22.dp), contentAlignment = Alignment.CenterEnd) {
            if (row.rank == ZapperThreadRank.Idle)
                Icon(
                    if (worker.deviceId.startsWith("cloud")) Icons.Outlined.CloudQueue else Icons.Outlined.Computer,
                    null,
                    Modifier.size(14.dp),
                    tint = muted,
                )
            else ZapperThreadMark(row.rank)
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(if (compact) 1.dp else 4.dp)) {
            Text(
                title,
                Modifier.widthIn(max = TabletLine),
                fontSize = if (compact) 14.sp else 17.sp,
                color = MaterialTheme.colorScheme.onSurface.copy(alpha = .9f),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                if (!compact) ZapperTile(zapper, 16.dp)
                if (issue != null) {
                    Text(issue.code, fontSize = 13.sp, fontFamily = FontFamily.Monospace, color = muted)
                    if (pull != null) {
                        val known = workspace.pullRequests.known[pull.url]
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(2.dp)) {
                            PullRequestGlyph(known?.state ?: issuePullState(issue), known?.isDraft ?: false, 11.dp)
                            Text("#${pull.number}", fontSize = 13.sp, fontWeight = FontWeight.Medium, color = muted)
                        }
                    }
                } else
                    Text(ZapperOutline.status(worker, row.rank), fontSize = 13.sp, color = muted, maxLines = 1)
                if (updated != null && !compact) {
                    Text("·", fontSize = 13.sp, color = muted.copy(alpha = .6f))
                    Text(CompactTime.label(updated), fontSize = 13.sp, color = muted)
                }
            }
        }
    }
}

/** The issue's state hints its pull request's until the pull request has been seen in a list. */
private fun issuePullState(issue: ZapperIssue): PullRequestState =
    when (issue.details.status) {
        ZapperIssueStatus.Done -> PullRequestState.Merged
        ZapperIssueStatus.Canceled -> PullRequestState.Closed
        else -> PullRequestState.Open
    }

// MARK: Regular shell

/** A place in the wide layout's sidebar: one of the app's lists. Zappers open their conversation. */
internal enum class ShellSection {
    Chats,
    PullRequests,
    Issues,
    Search,
}

/**
 * The widest windows: a sidebar of Zappers (their threads folded under each) and the app's lists,
 * then the chosen list. The list's selection opens in the pane beside it.
 */
@Composable
internal fun RegularHome(
    workspace: WorkspaceViewModel,
    showSelection: Boolean,
    onSettings: (String) -> Unit,
    onComputers: () -> Unit,
    onPair: () -> Unit,
    onSignIn: () -> Unit,
    onNewChat: () -> Unit,
    onOpen: (ChatRow) -> Unit,
) {
    var section by rememberSaveable { mutableStateOf(ShellSection.Chats) }
    var search by rememberSaveable { mutableStateOf("") }
    var before by rememberSaveable { mutableStateOf(ShellSection.Chats) }
    // Typing in the sidebar's search field shows results; clearing it goes back.
    val setSearch = { text: String ->
        val searching = text.isNotBlank()
        if (searching && section != ShellSection.Search) {
            before = section
            section = ShellSection.Search
        } else if (!searching && section == ShellSection.Search) section = before
        search = text
    }
    Row(Modifier.fillMaxSize()) {
        RegularSidebar(
            workspace,
            section,
            search,
            setSearch,
            select = {
                section = it
                if (it != ShellSection.Search) search = ""
            },
            onSettings = onSettings,
            onComputers = onComputers,
            onSignIn = onSignIn,
            modifier = Modifier.width(272.dp).fillMaxHeight(),
        )
        VerticalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        Box(Modifier.weight(1f).fillMaxHeight()) {
            when (section) {
                ShellSection.Chats ->
                    ChatsPane(
                        workspace,
                        showSelection,
                        { onSettings("home") },
                        onComputers,
                        onPair,
                        onSignIn,
                        onNewChat,
                        onOpen,
                    )
                ShellSection.PullRequests -> PullRequestsTab(workspace, onPair)
                ShellSection.Issues -> ZapperStack(workspace) { push -> IssuesScreen(workspace, push, null) }
                ShellSection.Search ->
                    ZapperStack(workspace) { push ->
                        TabletSearch(
                            workspace,
                            search,
                            setSearch,
                            close = { setSearch("") },
                            openChat = onOpen,
                            openIssue = { push(ZapperRoute.Issue(it.zapperID, it.issue.id)) },
                            bottomPadding = 24.dp,
                        )
                    }
            }
        }
    }
}

@Composable
private fun RegularSidebar(
    workspace: WorkspaceViewModel,
    section: ShellSection,
    search: String,
    onSearch: (String) -> Unit,
    select: (ShellSection) -> Unit,
    onSettings: (String) -> Unit,
    onComputers: () -> Unit,
    onSignIn: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val store = workspace.zappers
    var expanded by rememberSaveable { mutableStateOf(listOf<String>()) }
    var overview by remember { mutableStateOf<String?>(null) }
    val active = store.zappers.filter { it.status != ZapperStatus.Archived }
    val rows = ZapperOutline.rows(active, expanded.toSet(), store::rank)
    val issuesNeedingYou = active.sumOf { zapper -> zapper.issues.count { it.details.status == ZapperIssueStatus.NeedsYou } }
    val open = workspace.selectedSession?.id
    Column(modifier.background(MaterialTheme.colorScheme.surfaceContainerLowest)) {
        Text(
            "Zuse",
            Modifier.padding(start = 20.dp, top = 16.dp, bottom = 8.dp).semantics { heading() },
            fontSize = 22.sp,
            fontWeight = FontWeight.SemiBold,
        )
        Row(
            Modifier.padding(horizontal = 12.dp)
                .fillMaxWidth()
                .clip(RoundedCornerShape(10.dp))
                .background(MaterialTheme.colorScheme.onSurface.copy(alpha = .06f))
                .padding(start = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(Icons.Outlined.Search, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            Box(Modifier.weight(1f).padding(horizontal = 8.dp, vertical = 9.dp)) {
                if (search.isEmpty()) Text("Search", fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                BasicTextField(
                    search,
                    onSearch,
                    Modifier.fillMaxWidth().semantics { contentDescription = "Search" },
                    singleLine = true,
                    textStyle = TextStyle(fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurface),
                    cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                )
            }
            if (search.isNotEmpty()) SmallIcon(Icons.Outlined.Close, "Clear search", { onSearch("") })
        }
        LazyColumn(Modifier.weight(1f), contentPadding = PaddingValues(horizontal = 8.dp, vertical = 8.dp)) {
            item("computer") {
                Row(
                    Modifier.fillMaxWidth()
                        .clip(RoundedCornerShape(10.dp))
                        .clickable(onClick = onComputers)
                        .padding(horizontal = 12.dp, vertical = 8.dp)
                        .semantics(mergeDescendants = true) { contentDescription = "Computer: ${workspace.sourceLabel}" },
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Box(
                        Modifier.size(8.dp)
                            .clip(CircleShape)
                            .background(
                                if (workspace.connected) brandFill
                                else if (workspace.reconnecting) ZapperTint.attention
                                else MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .5f)
                            )
                    )
                    Text(
                        if (workspace.source == null) "Not connected" else workspace.sourceLabel,
                        fontSize = 13.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            item("zappers-header") { SidebarHeader("Zappers") }
            items(rows, key = { it.key }) { row ->
                when (row) {
                    is ZapperOutlineRow.Head ->
                        ZapperOutlineHead(
                            workspace,
                            row,
                            compact = true,
                            selected = open == row.zapper.coordinatorChatId,
                            toggle = {
                                val id = row.zapper.id
                                expanded = if (id in expanded) expanded - id else expanded + id
                            },
                            onLongClick = { overview = row.zapper.id },
                        )
                    is ZapperOutlineRow.Thread ->
                        ZapperOutlineThread(workspace, row, compact = true) { overview = row.zapper.id }
                }
            }
            if (active.isEmpty())
                item("no-zappers") {
                    Text(
                        if (store.available) "Zappers you make show up here." else "Zappers run on your computer.",
                        Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                        fontSize = 13.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            item("work-header") { SidebarHeader("Work") }
            item("chats") {
                SidebarRow(Icons.Outlined.ChatBubbleOutline, "Chats", section == ShellSection.Chats) { select(ShellSection.Chats) }
            }
            item("pulls") {
                SidebarRow(
                    painterResource(R.drawable.ic_pull_request),
                    "Pull requests",
                    section == ShellSection.PullRequests,
                    trailing = {
                        workspace.pullRequests.openCount?.takeIf { it > 0 }?.let {
                            Text("$it", fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    },
                ) {
                    select(ShellSection.PullRequests)
                }
            }
            item("issues") {
                SidebarRow(
                    Icons.Outlined.Adjust,
                    "Issues",
                    section == ShellSection.Issues,
                    trailing = { if (issuesNeedingYou > 0) ZapperNeedsYouBadge(issuesNeedingYou) },
                ) {
                    select(ShellSection.Issues)
                }
            }
            item("divider") { HorizontalDivider(Modifier.padding(vertical = 8.dp, horizontal = 12.dp), color = MaterialTheme.colorScheme.outlineVariant) }
            item("computers") { SidebarRow(Icons.Outlined.Computer, "Computers", false, onClick = onComputers) }
            item("settings") { SidebarRow(Icons.Outlined.Settings, "Settings", false) { onSettings("home") } }
            item("account") {
                Row(
                    Modifier.fillMaxWidth()
                        .clip(RoundedCornerShape(10.dp))
                        .clickable { if (workspace.signedIn) onSettings("account") else onSignIn() }
                        .heightIn(min = 44.dp)
                        .padding(horizontal = 12.dp)
                        .semantics(mergeDescendants = true) { contentDescription = if (workspace.signedIn) "Account" else "Sign in" },
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    AccountAvatar(workspace, 26.dp)
                    Text(
                        if (workspace.signedIn) workspace.account.displayName ?: workspace.account.email ?: "Zuse account" else "Sign in",
                        fontSize = 15.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
    overview?.let { id ->
        // A Zapper's overview opens over the window, as on a phone.
        androidx.compose.ui.window.Dialog(
            onDismissRequest = { overview = null },
            properties = androidx.compose.ui.window.DialogProperties(usePlatformDefaultWidth = false),
        ) {
            Surface(
                Modifier.widthIn(max = 640.dp).fillMaxWidth(.9f).fillMaxHeight(.9f),
                shape = RoundedCornerShape(16.dp),
                color = MaterialTheme.colorScheme.background,
            ) {
                ZapperStack(workspace) { push ->
                    ZapperPage(workspace, ZapperRoute.Overview(id), push, onBack = { overview = null }, close = { overview = null })
                }
            }
        }
    }
}

@Composable
private fun SidebarHeader(title: String) {
    Text(
        title,
        Modifier.padding(start = 12.dp, top = 16.dp, bottom = 4.dp).semantics { heading() },
        fontSize = 13.sp,
        fontWeight = FontWeight.SemiBold,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

@Composable
private fun SidebarRow(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    title: String,
    selected: Boolean,
    trailing: @Composable () -> Unit = {},
    onClick: () -> Unit,
) = SidebarRow(androidx.compose.ui.graphics.vector.rememberVectorPainter(icon), title, selected, trailing, onClick)

@Composable
private fun SidebarRow(
    icon: androidx.compose.ui.graphics.painter.Painter,
    title: String,
    selected: Boolean,
    trailing: @Composable () -> Unit = {},
    onClick: () -> Unit,
) {
    Row(
        Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .background(if (selected) MaterialTheme.colorScheme.onSurface.copy(alpha = .07f) else Color.Transparent)
            .selectable(selected, role = Role.Tab, onClick = onClick)
            .heightIn(min = 40.dp)
            .padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(icon, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurface.copy(alpha = .75f))
        Text(title, Modifier.weight(1f), fontSize = 15.sp, maxLines = 1)
        trailing()
    }
}
