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
import androidx.compose.material3.*
import androidx.compose.material3.adaptive.currentWindowAdaptiveInfo
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.rememberVectorPainter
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
    val needsYou = workspace.interns.interns.filter { it.status != InternStatus.Archived }.sumOf { it.needsYouCount }
    Row(
        modifier.semantics { contentDescription = "Tabs" }.glassSurface(CircleShape).padding(4.dp),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
            HomeTab.entries.forEach { tab ->
                val active = selected == tab
                val tint = if (active) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .75f)
                Box(
                    Modifier.size(52.dp, 42.dp)
                        .then(if (active) Modifier.glassLens(CircleShape) else Modifier.clip(CircleShape))
                        .selectable(active, role = Role.Tab, onClick = { if (!active) select(tab) })
                        .semantics {
                            contentDescription = if (tab == HomeTab.PRs) "Pull requests" else tab.title
                            if (tab == HomeTab.Interns && needsYou > 0) stateDescription = "$needsYou waiting for you"
                        },
                    contentAlignment = Alignment.Center,
                ) {
                    when (tab) {
                        HomeTab.Interns,
                        HomeTab.PRs ->
                            Icon(
                                if (tab == HomeTab.Interns) painterResource(R.drawable.ic_intern) else rememberVectorPainter(ZuseIcons.PullRequest),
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
                            else Icon(ZuseIcons.MoreHorizontal, null, Modifier.size(20.dp), tint = tint)
                        else -> Icon(tab.icon, null, Modifier.size(19.dp), tint = tint)
                    }
                    if (tab == HomeTab.Interns && needsYou > 0)
                        Box(
                            Modifier.align(Alignment.TopEnd)
                                .padding(top = 1.dp, end = 4.dp)
                                .heightIn(min = 18.dp)
                                .widthIn(min = 18.dp)
                                .clip(CircleShape)
                                .background(InternTint.attention)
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
 * Interns and recent chats.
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
    val store = workspace.interns
    val pulls = workspace.pullRequests
    val chats = workspace.chatRows()
    val results = remember(query, store.interns, chats, pulls.known.size) {
        SearchResults.find(query, store.interns, chats, pulls.known.values)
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
                    Icon(ZuseIcons.Magnifer, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                    Box(Modifier.weight(1f)) {
                        if (query.isEmpty())
                            Text(
                                "Search Interns, chats, issues and pull requests",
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
                            ZuseIcons.CloseCircle,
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
                        Box(contentAlignment = Alignment.Center) { Icon(ZuseIcons.Close, null, Modifier.size(18.dp)) }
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
                    NativeEmptyState(ZuseIcons.Magnifer, "No results", "Nothing matches “${results.needle}”.")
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
    val store = workspace.interns
    if (scope == null || scope == SearchScope.Interns) {
        val interns = store.interns.filter { it.status != InternStatus.Archived }
        if (interns.isNotEmpty()) {
            group("Interns")
            items(interns.take(SearchResults.RECENT_LIMIT), key = { "z:${it.id}" }) { internRow(workspace, it) }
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
        val issues = IssueBoard.entries(store.interns)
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
    if (results.shows(SearchScope.Interns, scope) && results.interns.isNotEmpty()) {
        group("Interns")
        items(results.interns, key = { "z:${it.id}" }) { internRow(workspace, it) }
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
private fun internRow(workspace: WorkspaceViewModel, intern: Intern) {
    Row(
        Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .clickable { workspace.interns.openConversation(intern) }
            .padding(vertical = 10.dp)
            .semantics(mergeDescendants = true) {},
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        InternTile(intern, 26.dp)
        Text(intern.config.name, Modifier.weight(1f, fill = false), fontSize = 17.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (intern.needsYouCount > 0) InternNeedsYouBadge(intern.needsYouCount)
        Spacer(Modifier.weight(1f))
    }
}

@Composable
private fun issueRow(workspace: WorkspaceViewModel, entry: IssueEntry, open: (IssueEntry) -> Unit) {
    IssueListRow(workspace, entry.issue, workspace.interns.intern(entry.internID)) { open(entry) }
}

@Composable
private fun pullRow(workspace: WorkspaceViewModel, item: PullRequestListItem) {
    PullRequestRow(item) { PullRequestLink.parse(item.url)?.let { workspace.pullRequests.linked = it } }
}

// MARK: Intern outline

/**
 * An Intern in a tablet's full-width list or the sidebar: face, name with a fold chevron when it has
 * threads, its latest line and the time at the far edge. Opening it opens its conversation.
 */
@Composable
internal fun InternOutlineHead(
    workspace: WorkspaceViewModel,
    row: InternOutlineRow.Head,
    compact: Boolean = false,
    selected: Boolean = false,
    toggle: () -> Unit,
    onLongClick: (() -> Unit)? = null,
    onClick: (() -> Unit)? = null,
) {
    val store = workspace.interns
    val intern = row.intern
    val coordinator = store.chats[intern.coordinatorChatId]
    val working = store.workingCount(intern)
    val detail = internRowDetail(intern, coordinator?.lastMessagePreview, working)
    val asks = intern.status == InternStatus.Active && intern.needsYouCount > 0
    val tile = if (compact) 28.dp else 40.dp
    val chevron by animateFloatAsState(if (row.expanded) 90f else 0f, label = "fold")
    Row(
        Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .background(if (selected) MaterialTheme.colorScheme.onSurface.copy(alpha = .07f) else Color.Transparent)
            .combinedClickable(onClick = onClick ?: { store.openConversation(intern) }, onLongClick = onLongClick)
            .padding(horizontal = if (compact) 8.dp else 0.dp, vertical = if (compact) 6.dp else 9.dp)
            .semantics(mergeDescendants = true) {
                contentDescription =
                    listOfNotNull(
                            intern.config.name,
                            detail,
                            intern.needsYouCount.takeIf { it > 0 }?.let { if (it == 1) "1 thing waiting for you" else "$it things waiting for you" },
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
        InternTile(intern, tile)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(if (compact) 0.dp else 4.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    intern.config.name,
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
                            ZuseIcons.AltArrowRight,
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
                if (compact && intern.needsYouCount > 0) InternNeedsYouBadge(intern.needsYouCount)
            }
            if (compact) {
                val status =
                    if (intern.status != InternStatus.Active) intern.status.label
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
                        // What the Intern asks of you reads in the accent colour, like an unread line.
                        color = if (asks) brandFill else MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Spacer(Modifier.weight(1f))
                    if (store.busy[intern.id] != null) CircularProgressIndicator(Modifier.size(12.dp), strokeWidth = 1.5.dp)
                    else if (intern.needsYouCount > 0) InternNeedsYouBadge(intern.needsYouCount)
                }
        }
    }
}

/**
 * One of an Intern's threads, indented under it: how it is doing, its title, then the issue it works
 * on, that issue's pull request and its age. A queued thread opens its Intern's overview instead.
 */
@Composable
internal fun InternOutlineThread(
    workspace: WorkspaceViewModel,
    row: InternOutlineRow.Thread,
    compact: Boolean = false,
    /** Runs as a thread opens, before its conversation is shown. */
    onOpen: () -> Unit = {},
    overview: () -> Unit,
) {
    val store = workspace.interns
    val intern = row.intern
    val worker = row.worker
    val title = store.title(worker.chatId, worker.objective)
    val issue = intern.issue(worker.chatId)
    val pull = issue?.pullRequests?.lastOrNull()?.let { PullRequestLink.parse(it.url) }
    val updated = store.chats[worker.chatId]?.lastMessageAt
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Row(
        Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .clickable {
                if (worker.queued) overview()
                else {
                    onOpen()
                    store.openChat(worker.chatId, worker.objective, stack = true)
                }
            }
            .padding(start = if (compact) 8.dp else 0.dp, end = 8.dp, top = if (compact) 4.dp else 8.dp, bottom = if (compact) 4.dp else 8.dp)
            .semantics(mergeDescendants = true) {
                contentDescription =
                    listOfNotNull(title, row.rank.label, issue?.code, pull?.let { "pull request ${it.number}" }).joinToString(", ")
            },
        verticalAlignment = Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(if (compact) 10.dp else 12.dp),
    ) {
        Box(Modifier.width(if (compact) 28.dp else 40.dp).height(22.dp), contentAlignment = Alignment.CenterEnd) {
            if (row.rank == InternThreadRank.Idle)
                Icon(
                    if (worker.deviceId.startsWith("cloud")) ZuseIcons.Cloud else ZuseIcons.Monitor,
                    null,
                    Modifier.size(14.dp),
                    tint = muted,
                )
            else InternThreadMark(row.rank)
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
                if (!compact) InternTile(intern, 16.dp)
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
                    Text(InternOutline.status(worker, row.rank), fontSize = 13.sp, color = muted, maxLines = 1)
                if (updated != null && !compact) {
                    Text("·", fontSize = 13.sp, color = muted.copy(alpha = .6f))
                    Text(CompactTime.label(updated), fontSize = 13.sp, color = muted)
                }
            }
        }
    }
}

/** The issue's state hints its pull request's until the pull request has been seen in a list. */
private fun issuePullState(issue: InternIssue): PullRequestState =
    when (issue.details.status) {
        InternIssueStatus.Done -> PullRequestState.Merged
        InternIssueStatus.Canceled -> PullRequestState.Closed
        else -> PullRequestState.Open
    }

// MARK: Regular shell

/** A place in the wide layout's sidebar: an Intern's conversation, or one of the app's lists. */
internal enum class ShellSection {
    /** The open chat belongs to an Intern: the sidebar sits beside its conversation and overview. */
    Intern,
    Chats,
    PullRequests,
    Issues,
    Computers,
    Settings,
    Search;

    /** Lists whose selection opens in the detail column in place of a conversation. */
    val ownsDetail: Boolean
        get() = this == PullRequests || this == Issues || this == Computers || this == Settings
}

/** What the wide layout shows, shared by its list and detail columns. */
@Stable
internal class RegularShell(
    section: ShellSection = ShellSection.Chats,
    pullRequest: String? = null,
    issuePath: List<String> = emptyList(),
    settingsPage: String = "account",
    computers: List<String> = listOf("list"),
    inspector: Boolean = true,
) {
    var section by mutableStateOf(section)
    /** The open pull request's URL. */
    var pullRequest by mutableStateOf(pullRequest)
    /** The open issue first, then pages pushed from it, as route keys. */
    var issuePath by mutableStateOf(issuePath)
    var settingsPage by mutableStateOf(settingsPage)
    /** The computers list's own stack. */
    var computers by mutableStateOf(computers)
    /** Whether an Intern's overview shows beside its conversation. */
    var inspector by mutableStateOf(inspector)

    /** Shows an Intern's conversation with its overview beside it. */
    fun openIntern(workspace: WorkspaceViewModel, intern: Intern, overview: Boolean = true) {
        section = ShellSection.Intern
        inspector = overview
        workspace.interns.openConversation(intern)
    }

    companion object {
        val Saver =
            listSaver<RegularShell, Any>(
                save = {
                    listOf(
                        it.section.name,
                        it.pullRequest.orEmpty(),
                        it.issuePath.joinToString("\u0000"),
                        it.settingsPage,
                        it.computers.joinToString("\u0000"),
                        it.inspector,
                    )
                },
                restore = {
                    fun list(value: Any) = (value as String).split("\u0000").filter(String::isNotEmpty)
                    RegularShell(
                        ShellSection.valueOf(it[0] as String),
                        (it[1] as String).ifEmpty { null },
                        list(it[2]),
                        it[3] as String,
                        list(it[4]).ifEmpty { listOf("list") },
                        it[5] as Boolean,
                    )
                },
            )
    }
}

@Composable
internal fun rememberRegularShell(): RegularShell = rememberSaveable(saver = RegularShell.Saver) { RegularShell() }

/** Narrow enough for the sidebar alone, beside an Intern's conversation. */
internal val RegularSidebarWidth = 272.dp

/**
 * The widest windows: a sidebar of Interns (their threads folded under each) and the app's lists,
 * then the chosen list. The list's selection opens in the pane beside it.
 */
@Composable
internal fun RegularHome(
    workspace: WorkspaceViewModel,
    shell: RegularShell,
    showSelection: Boolean,
    openUri: (android.net.Uri) -> Unit,
    onCloud: () -> Unit,
    onPair: () -> Unit,
    onSignIn: () -> Unit,
    onNewChat: () -> Unit,
    onOpen: (ChatRow) -> Unit,
) {
    var search by rememberSaveable { mutableStateOf("") }
    var before by rememberSaveable { mutableStateOf(ShellSection.Chats) }
    val section = shell.section
    // Typing in the sidebar's search field shows results; clearing it goes back.
    val setSearch = { text: String ->
        val searching = text.isNotBlank()
        if (searching && section != ShellSection.Search) {
            before = section
            shell.section = ShellSection.Search
        } else if (!searching && section == ShellSection.Search) shell.section = before
        search = text
    }
    Row(Modifier.fillMaxSize()) {
        RegularSidebar(
            workspace,
            shell,
            search,
            setSearch,
            select = {
                shell.section = it
                if (it != ShellSection.Search) search = ""
            },
            onSignIn = onSignIn,
            // Beside an Intern's conversation the sidebar is the whole list column.
            modifier = (if (section == ShellSection.Intern) Modifier.fillMaxWidth() else Modifier.width(RegularSidebarWidth)).fillMaxHeight(),
        )
        if (section == ShellSection.Intern) return@Row
        VerticalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        Box(Modifier.weight(1f).fillMaxHeight()) {
            when (section) {
                ShellSection.Intern -> {}
                ShellSection.Chats ->
                    ChatsPane(
                        workspace,
                        showSelection,
                        { shell.section = ShellSection.Settings },
                        { shell.section = ShellSection.Computers },
                        onPair,
                        onSignIn,
                        onNewChat,
                        onOpen,
                        // It has its row in the sidebar.
                        showLead = false,
                    )
                ShellSection.PullRequests ->
                    PullRequestListScreen(workspace, onPair, selectedUrl = shell.pullRequest) { shell.pullRequest = it.url }
                ShellSection.Issues -> IssuesScreen(workspace, { route -> shell.issuePath = listOf(route.key) }, null)
                ShellSection.Computers -> RegularComputers(workspace, shell, openUri, onCloud)
                ShellSection.Settings ->
                    Column(Modifier.fillMaxSize()) {
                        NativeNavigationHeader("Settings")
                        Column(
                            Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).padding(bottom = 24.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            SettingsHome(workspace, openUri, onCloud, { shell.section = ShellSection.Computers }, {}) {
                                shell.settingsPage = it
                            }
                        }
                    }
                ShellSection.Search ->
                    InternStack(workspace) { push ->
                        TabletSearch(
                            workspace,
                            search,
                            setSearch,
                            close = { setSearch("") },
                            openChat = onOpen,
                            openIssue = {
                                setSearch("")
                                shell.section = ShellSection.Issues
                                shell.issuePath = listOf(InternRoute.Issue(it.internID, it.issue.id).key)
                            },
                            bottomPadding = 24.dp,
                        )
                    }
            }
        }
    }
}

/** The computers list in the wide layout's list column, with its pages pushed in place. */
@Composable
private fun RegularComputers(workspace: WorkspaceViewModel, shell: RegularShell, openUri: (android.net.Uri) -> Unit, onCloud: () -> Unit) {
    val stack = shell.computers
    val page = stack.last()
    val go = { next: String -> shell.computers = stack + next }
    val back = { if (stack.size > 1) shell.computers = stack.dropLast(1) }
    LaunchedEffect(Unit) { workspace.syncConnections() }
    androidx.activity.compose.BackHandler(stack.size > 1) { back() }
    Column(Modifier.fillMaxSize()) {
        PaneHeader(
            computersTitle(workspace, page),
            leading = { if (stack.size > 1) RoundIconButton(ZuseIcons.ArrowLeft, "Back", back) },
            actions = { if (page == "list") RoundIconButton(ZuseIcons.Plus, "Add computer", { go("add") }) },
        )
        Column(
            Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).padding(bottom = 24.dp).imePadding(),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            key(page) {
                ComputersPage(workspace, openUri, page, go, back, onCloud) {
                    // Done adding, or showing a computer's chats: back to the chats.
                    shell.computers = listOf("list")
                    shell.section = ShellSection.Chats
                }
            }
        }
    }
}

/**
 * The detail column for lists whose selection isn't a conversation: the open pull request, the
 * open issue and pages pushed from it, a settings page, or a quiet placeholder.
 */
@Composable
internal fun RegularDetail(
    workspace: WorkspaceViewModel,
    shell: RegularShell,
    openUri: (android.net.Uri) -> Unit,
    onCloud: () -> Unit,
) {
    when (shell.section) {
        ShellSection.PullRequests -> {
            val link = shell.pullRequest?.let(PullRequestLink::parse)
            if (link == null)
                RegularEmpty(
                    rememberVectorPainter(ZuseIcons.PullRequest),
                    "No pull request selected",
                    "Pick one to read its conversation, review files and merge.",
                )
            else
                CompositionLocalProvider(LocalPullRequestOpener provides { shell.pullRequest = it.url }) {
                    key(link.url) { PullRequestDetailScreen(workspace.pullRequests, link) }
                }
        }
        ShellSection.Issues -> {
            val path = shell.issuePath
            val top = path.lastOrNull()?.let(InternRoute::parse)
            androidx.activity.compose.BackHandler(path.size > 1) { shell.issuePath = path.dropLast(1) }
            if (top == null)
                RegularEmpty(
                    rememberVectorPainter(ZuseIcons.Issue),
                    "No issue selected",
                    "Issues your Interns plan show up in the list. Pick one to read and answer it.",
                )
            else {
                val push: (InternRoute) -> Unit = { route ->
                    if (route is InternRoute.Overview) workspace.interns.intern(route.intern)?.let { shell.openIntern(workspace, it) }
                    else if (path.lastOrNull() != route.key) shell.issuePath = path + route.key
                }
                key(top.key) {
                    InternPage(
                        workspace,
                        top,
                        push,
                        onBack = if (path.size > 1) ({ shell.issuePath = path.dropLast(1) }) else null,
                        close = { shell.issuePath = path.dropLast(1) },
                    )
                }
            }
        }
        ShellSection.Computers ->
            RegularEmpty(
                rememberVectorPainter(ZuseIcons.Monitor),
                "Your computers",
                "Pick a computer to see its connection, or add another one.",
            )
        ShellSection.Settings -> {
            val page = shell.settingsPage
            // Once the account is gone, its delete page has nothing left to show.
            LaunchedEffect(workspace.signedIn) {
                if (!workspace.signedIn && page in listOf("delete-account", "workspace")) shell.settingsPage = "account"
            }
            Column(Modifier.fillMaxSize()) {
                PaneHeader(
                    settingsTitle(page),
                    leading = {
                        if (page == "delete-account" && !workspace.deletingAccount)
                            RoundIconButton(ZuseIcons.ArrowLeft, "Back", { shell.settingsPage = "account" })
                    },
                )
                Column(
                    Modifier.weight(1f)
                        .widthIn(max = 720.dp)
                        .align(Alignment.CenterHorizontally)
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 16.dp)
                        .padding(bottom = 24.dp)
                        .imePadding(),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    key(page) {
                        SettingsPage(
                            workspace,
                            openUri,
                            page,
                            onCloud,
                            { shell.section = ShellSection.Computers },
                            onOpenLead = { shell.openIntern(workspace, it, overview = shell.inspector) },
                        ) {
                            shell.settingsPage = "delete-account"
                        }
                    }
                }
            }
        }
        else -> {}
    }
}

@Composable
private fun RegularEmpty(icon: androidx.compose.ui.graphics.painter.Painter, title: String, detail: String) {
    Column(
        Modifier.fillMaxSize().padding(horizontal = 24.dp).padding(bottom = 40.dp),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Icon(icon, null, Modifier.size(34.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .5f))
        Text(title, Modifier.padding(top = 14.dp), fontSize = 20.sp, fontWeight = FontWeight.SemiBold)
        Text(
            detail,
            Modifier.widthIn(max = 320.dp).padding(top = 10.dp),
            fontSize = 15.sp,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
        )
    }
}

/**
 * An Intern's overview beside its conversation in the wide layout, like an inspector. Pages opened
 * from it (issues, documents) stack inside it; threads open on the Intern's stack in the
 * conversation column.
 */
@Composable
internal fun InternInspector(workspace: WorkspaceViewModel, internID: String, close: () -> Unit, modifier: Modifier = Modifier) {
    var stack by remember(internID) { mutableStateOf(listOf<String>()) }
    androidx.activity.compose.BackHandler(stack.isNotEmpty()) { stack = stack.dropLast(1) }
    val push: (InternRoute) -> Unit = { route ->
        if (route is InternRoute.Overview) stack = emptyList() else if (stack.lastOrNull() != route.key) stack = stack + route.key
    }
    Column(modifier.background(MaterialTheme.colorScheme.surface)) {
        CompositionLocalProvider(LocalInternBesideChat provides true) {
            val top = stack.lastOrNull()?.let(InternRoute::parse)
            if (top == null) {
                PaneHeader("Overview", actions = { RoundIconButton(ZuseIcons.Close, "Hide overview", close) })
                Box(Modifier.weight(1f)) { InternDetailScreen(workspace, internID, push, onBack = null, close = close, embedded = true) }
            } else
                key(top.key) {
                    InternPage(workspace, top, push, onBack = { stack = stack.dropLast(1) }, close = { stack = emptyList() })
                }
        }
    }
}

@Composable
private fun RegularSidebar(
    workspace: WorkspaceViewModel,
    shell: RegularShell,
    search: String,
    onSearch: (String) -> Unit,
    select: (ShellSection) -> Unit,
    onSignIn: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val store = workspace.interns
    val section = shell.section
    var expanded by rememberSaveable { mutableStateOf(listOf<String>()) }
    var creating by remember { mutableStateOf(false) }
    val active = store.interns.filter { it.status != InternStatus.Archived }
    val rows = InternOutline.rows(active, expanded.toSet(), store::rank)
    val issuesNeedingYou = active.sumOf { intern -> intern.issues.count { it.details.status == InternIssueStatus.NeedsYou } }
    val canCreate = store.available && store.connected
    // The Intern whose conversation (or thread) is open beside the sidebar.
    val openIntern = if (section == ShellSection.Intern) workspace.pagerChat?.id?.let(store::owner)?.id else null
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
            Icon(ZuseIcons.Magnifer, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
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
            if (search.isNotEmpty()) SmallIcon(ZuseIcons.Close, "Clear search", { onSearch("") })
        }
        LazyColumn(Modifier.weight(1f), contentPadding = PaddingValues(horizontal = 8.dp, vertical = 8.dp)) {
            item("computer") {
                Row(
                    Modifier.fillMaxWidth()
                        .clip(RoundedCornerShape(10.dp))
                        .clickable { select(ShellSection.Computers) }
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
                                else if (workspace.reconnecting) InternTint.attention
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
            item("lead") {
                LeadRow(workspace, selected = openIntern == Lead.INTERN_ID, compact = true) {
                    shell.openIntern(workspace, it, overview = shell.inspector)
                }
            }
            item("interns-header") { SidebarHeader("Interns") }
            items(rows, key = { it.key }) { row ->
                when (row) {
                    is InternOutlineRow.Head ->
                        InternOutlineHead(
                            workspace,
                            row,
                            compact = true,
                            selected = openIntern == row.intern.id,
                            toggle = {
                                val id = row.intern.id
                                expanded = if (id in expanded) expanded - id else expanded + id
                            },
                            onLongClick = { shell.openIntern(workspace, row.intern) },
                            onClick = { shell.openIntern(workspace, row.intern, overview = shell.inspector) },
                        )
                    is InternOutlineRow.Thread ->
                        InternOutlineThread(workspace, row, compact = true, onOpen = { shell.section = ShellSection.Intern }) {
                            shell.openIntern(workspace, row.intern)
                        }
                }
            }
            if (store.interns.isEmpty() && canCreate && store.loaded)
                item("invite") { InternSidebarInvite { creating = true } }
            else {
                if (active.isEmpty() && !store.available)
                    item("no-interns") {
                        Text(
                            "Interns run on your computer.",
                            Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                            fontSize = 13.sp,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                item("new-intern") {
                    SidebarRow(ZuseIcons.Plus, "New Intern", false, muted = true, enabled = canCreate) { creating = true }
                }
            }
            item("work-header") { SidebarHeader("Work") }
            item("chats") {
                SidebarRow(ZuseIcons.ChatRoundLine, "Chats", section == ShellSection.Chats) { select(ShellSection.Chats) }
            }
            item("pulls") {
                SidebarRow(
                    rememberVectorPainter(ZuseIcons.PullRequest),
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
                    ZuseIcons.Issue,
                    "Issues",
                    section == ShellSection.Issues,
                    trailing = { if (issuesNeedingYou > 0) InternNeedsYouBadge(issuesNeedingYou) },
                ) {
                    select(ShellSection.Issues)
                }
            }
            item("divider") { HorizontalDivider(Modifier.padding(vertical = 8.dp, horizontal = 12.dp), color = MaterialTheme.colorScheme.outlineVariant) }
            item("computers") {
                SidebarRow(ZuseIcons.Monitor, "Computers", section == ShellSection.Computers) { select(ShellSection.Computers) }
            }
            item("settings") {
                SidebarRow(ZuseIcons.Settings, "Settings", section == ShellSection.Settings) { select(ShellSection.Settings) }
            }
            item("account") {
                Row(
                    Modifier.fillMaxWidth()
                        .clip(RoundedCornerShape(10.dp))
                        .clickable {
                            if (workspace.signedIn) {
                                shell.settingsPage = "account"
                                select(ShellSection.Settings)
                            } else onSignIn()
                        }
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
    if (creating)
        NewInternSheet(workspace, null, onDismiss = { creating = false }) { id ->
            creating = false
            store.intern(id)?.let { shell.openIntern(workspace, it) }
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
    muted: Boolean = false,
    enabled: Boolean = true,
    onClick: () -> Unit,
) = SidebarRow(rememberVectorPainter(icon), title, selected, trailing, muted, enabled, onClick)

@Composable
private fun SidebarRow(
    icon: androidx.compose.ui.graphics.painter.Painter,
    title: String,
    selected: Boolean,
    trailing: @Composable () -> Unit = {},
    muted: Boolean = false,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    val tint =
        MaterialTheme.colorScheme.onSurface.copy(alpha = if (!enabled) .38f else if (muted) .6f else 1f)
    Row(
        Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .background(if (selected) MaterialTheme.colorScheme.onSurface.copy(alpha = .07f) else Color.Transparent)
            .selectable(selected, enabled = enabled, role = Role.Tab, onClick = onClick)
            .heightIn(min = 40.dp)
            .padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(icon, null, Modifier.size(18.dp), tint = tint.copy(alpha = tint.alpha * .75f))
        Text(title, Modifier.weight(1f), fontSize = 15.sp, maxLines = 1, color = tint)
        trailing()
    }
}
