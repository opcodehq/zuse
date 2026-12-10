@file:OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)

package sh.zuse.android

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Reply
import androidx.compose.material.icons.automirrored.outlined.Undo
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import sh.zuse.core.*

enum class ZapperSection(val title: String) {
    Overview("Overview"),
    Issues("Issues"),
    Threads("Threads"),
    Drive("Drive"),
}

private enum class ManageAction {
    Stop,
    Archive,
    Delete,
    Fresh,
}

/**
 * One Zapper's overview: what needs you, threads in flight, reports, issues, Drive and setup. Beside
 * a conversation ([embedded]) it leaves the header to the pane.
 */
@Composable
internal fun ZapperDetailScreen(
    workspace: WorkspaceViewModel,
    zapperID: String,
    push: (ZapperRoute) -> Unit,
    onBack: (() -> Unit)?,
    close: () -> Unit,
    embedded: Boolean = false,
) {
    val store = workspace.zappers
    val zapper = store.zapper(zapperID)
    Column(Modifier.fillMaxSize()) {
        if (!embedded)
            ZapperPageHeader(zapper?.config?.name ?: "Zapper", onBack) { if (zapper != null) ManageMenu(store, zapper, close) }
        Box(Modifier.weight(1f).fillMaxWidth()) {
            when {
                zapper != null -> ZapperOverview(workspace, zapper, push, close, embedded)
                store.loaded ->
                    NativeEmptyState(
                        Icons.Outlined.Delete,
                        "Zapper removed",
                        "This Zapper is no longer on ${workspace.sourceLabel}.",
                    ) {
                        TextButton(onClick = close) { Text("Back to Zappers") }
                    }
                !store.connected ->
                    NativeEmptyState(Icons.Outlined.CloudOff, "Not connected", "Connect to your computer to see this Zapper.")
                else -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
            }
        }
    }
}

@Composable
private fun ManageMenu(store: ZapperStore, zapper: Zapper, close: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    var confirmation by remember { mutableStateOf<ManageAction?>(null) }
    val scope = rememberCoroutineScope()
    Box {
        SmallIcon(Icons.Outlined.MoreHoriz, "Manage", { menu = true }, enabled = store.busy[zapper.id] == null)
        ZuseMenu(menu, { menu = false }) {
            if (zapper.status == ZapperStatus.Active)
                MenuItem("Pause", Icons.Outlined.Pause) {
                    scope.launch { store.perform(ZapperAction.SetStatus(ZapperStatus.Paused), zapper, "Pause") }
                }
            else
                MenuItem("Resume", Icons.Outlined.PlayArrow) {
                    scope.launch { store.perform(ZapperAction.SetStatus(ZapperStatus.Active), zapper, "Resume") }
                }
            MenuItem("Start a fresh conversation", Icons.Outlined.RestartAlt) { confirmation = ManageAction.Fresh }
            MenuDivider()
            if (zapper.status != ZapperStatus.Stopped && zapper.status != ZapperStatus.Archived)
                MenuItem("Stop Zapper", Icons.Outlined.StopCircle) { confirmation = ManageAction.Stop }
            if (zapper.status != ZapperStatus.Archived)
                MenuItem("Archive Zapper and threads", Icons.Outlined.Archive) { confirmation = ManageAction.Archive }
            MenuItem("Delete Zapper…", Icons.Outlined.Delete, destructive = true) { confirmation = ManageAction.Delete }
        }
    }
    val name = zapper.config.name
    confirmation?.let { action ->
        ZapperConfirm(
            title =
                when (action) {
                    ManageAction.Stop -> "Stop $name?"
                    ManageAction.Archive -> "Archive $name?"
                    ManageAction.Delete -> "Delete $name?"
                    ManageAction.Fresh -> "Start a fresh conversation?"
                },
            message =
                when (action) {
                    ManageAction.Stop ->
                        "Messages waiting to send are cancelled and running threads are interrupted. You can resume it later."
                    ManageAction.Archive -> "Its threads are archived too. You can resume the Zapper later."
                    ManageAction.Delete -> "Its threads and documents are kept."
                    ManageAction.Fresh ->
                        "$name keeps its threads, documents and decisions. The current conversation moves to Earlier conversations."
                },
            action =
                when (action) {
                    ManageAction.Stop -> "Stop Zapper"
                    ManageAction.Archive -> "Archive Zapper and threads"
                    ManageAction.Delete -> "Delete Zapper"
                    ManageAction.Fresh -> "Start fresh"
                },
            destructive = action != ManageAction.Fresh,
            onDismiss = { confirmation = null },
        ) {
            scope.launch {
                when (action) {
                    ManageAction.Stop -> store.perform(ZapperAction.SetStatus(ZapperStatus.Stopped), zapper, "Stop")
                    ManageAction.Archive -> store.perform(ZapperAction.SetStatus(ZapperStatus.Archived), zapper, "Archive")
                    ManageAction.Fresh -> store.perform(ZapperAction.FreshConversation, zapper, "Fresh conversation")
                    ManageAction.Delete -> if (store.perform(ZapperAction.Delete, zapper, "Delete")) close()
                }
            }
        }
    }
}

@Composable
private fun ZapperOverview(
    workspace: WorkspaceViewModel,
    zapper: Zapper,
    push: (ZapperRoute) -> Unit,
    close: () -> Unit,
    embedded: Boolean,
) {
    val store = workspace.zappers
    var section by rememberSaveable { mutableStateOf(ZapperSection.Overview) }
    var events by remember(zapper.id) { mutableStateOf<List<ZapperEvent>>(emptyList()) }
    var files by remember(zapper.id) { mutableStateOf<List<ZapperFile>>(emptyList()) }
    var answering by remember { mutableStateOf<ZapperDecision?>(null) }
    var messaging by remember { mutableStateOf<ZapperWorker?>(null) }
    var showsAllReports by remember { mutableStateOf(false) }
    var showsClosedIssues by remember { mutableStateOf(false) }
    var refreshing by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    suspend fun reload() {
        val loadedEvents = scope.async { runCatching { store.events(zapper.id) }.getOrNull() }
        val loadedFiles = scope.async { runCatching { store.files(zapper.id) }.getOrNull() }
        loadedEvents.await()?.let { events = it }
        loadedFiles.await()?.let { files = it }
    }
    fun acknowledge(ids: List<String>) {
        scope.launch {
            store.acknowledge(zapper.id, ids)
            events = events.map { if (it.id in ids) it.copy(acknowledged = true) else it }
        }
    }
    LaunchedEffect(zapper.id, zapper.revision, zapper.activityRevision, store.connected) { reload() }
    val beside = LocalZapperBesideChat.current
    val openChat: (String, String) -> Unit = { chat, fallback -> store.openChat(chat, fallback, stack = beside) }
    PullToRefreshBox(
        refreshing,
        {
            scope.launch {
                refreshing = true
                try {
                    reload()
                } finally {
                    refreshing = false
                }
            }
        },
        Modifier.fillMaxSize(),
    ) {
        LazyColumn(
            Modifier.fillMaxSize(),
            contentPadding = PaddingValues(top = 4.dp, bottom = 32.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            item("hero") {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Hero(store, zapper)
                    if (embedded)
                        Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp), horizontalArrangement = Arrangement.End) {
                            ManageMenu(store, zapper, close)
                        }
                }
            }
            store.unconfirmed[zapper.id]?.let { pending -> item("unconfirmed") { UnconfirmedRow(store, pending) } }
            item("sections") { SectionPicker(section) { section = it } }
            when (section) {
                ZapperSection.Overview ->
                    overview(
                        workspace,
                        zapper,
                        events,
                        showsAllReports,
                        { showsAllReports = !showsAllReports },
                        push,
                        openChat,
                        answer = { answering = it },
                        message = { messaging = it },
                        acknowledge = ::acknowledge,
                        showSection = { section = it },
                    )
                ZapperSection.Issues ->
                    issues(workspace, zapper, showsClosedIssues, { showsClosedIssues = !showsClosedIssues }, push)
                ZapperSection.Threads -> threads(store, zapper, openChat) { messaging = it }
                ZapperSection.Drive -> drive(zapper, files, push)
            }
        }
    }
    answering?.let { decision ->
        ZapperAnswerSheet(
            "Answer",
            decision.question,
            "Your answer",
            "Send answer",
            onDismiss = { answering = null },
        ) { text ->
            store.perform(ZapperAction.Decide(decision.copy(answer = text)), zapper, "Answer")
        }
    }
    messaging?.let { worker ->
        ZapperAnswerSheet(
            "Message thread",
            store.title(worker.chatId, worker.objective),
            "What should this thread do next?",
            "Send",
            footnote = "Your message becomes the thread’s new objective.",
            onDismiss = { messaging = null },
        ) { text ->
            store.perform(ZapperAction.MessageWorker(worker.chatId, text, automatic = false), zapper, "Message")
        }
    }
    ZapperFailureAlert(store, zapper.id, "Couldn’t update ${zapper.config.name}")
}

@Composable
private fun Hero(store: ZapperStore, zapper: Zapper) {
    var expanded by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val busy = store.busy[zapper.id]
    val working = store.workingCount(zapper)
    val status =
        when {
            zapper.status != ZapperStatus.Active -> zapper.status.label
            working == 0 -> "Active"
            working == 1 -> "1 thread working"
            else -> "$working threads working"
        }
    Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
            ZapperTile(zapper, 56.dp)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(zapper.config.name, fontSize = 20.sp, fontWeight = FontWeight.Bold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Box(Modifier.size(7.dp).clip(CircleShape).background(ZapperTint.status(zapper.status)))
                    Text(status, fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            if (zapper.status == ZapperStatus.Active || zapper.status == ZapperStatus.Paused) {
                val next = if (zapper.status == ZapperStatus.Active) ZapperStatus.Paused else ZapperStatus.Active
                OutlinedButton(
                    onClick = {
                        scope.launch {
                            store.perform(ZapperAction.SetStatus(next), zapper, if (next == ZapperStatus.Paused) "Pause" else "Resume")
                        }
                    },
                    enabled = busy == null,
                    contentPadding = PaddingValues(horizontal = 14.dp),
                    modifier = Modifier.heightIn(min = 36.dp),
                ) {
                    if (busy == "Pause" || busy == "Resume") CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp)
                    else {
                        Icon(if (next == ZapperStatus.Paused) Icons.Outlined.Pause else Icons.Outlined.PlayArrow, null, Modifier.size(16.dp))
                        Spacer(Modifier.width(4.dp))
                        Text(if (next == ZapperStatus.Paused) "Pause" else "Resume", fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                    }
                }
            }
        }
        val purpose = zapper.config.purpose.trim()
        if (purpose.isNotEmpty())
            Text(
                purpose,
                Modifier.animateContentSize().clickable { expanded = !expanded },
                fontSize = 15.sp,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = if (expanded) Int.MAX_VALUE else 3,
                overflow = TextOverflow.Ellipsis,
            )
    }
}

@Composable
private fun SectionPicker(section: ZapperSection, onSection: (ZapperSection) -> Unit) {
    Row(
        Modifier.fillMaxWidth()
            .padding(horizontal = 16.dp)
            .clip(RoundedCornerShape(12.dp))
            .background(MaterialTheme.colorScheme.surfaceContainerHigh)
            .padding(3.dp),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        ZapperSection.entries.forEach { option ->
            val selected = option == section
            Box(
                Modifier.weight(1f)
                    .heightIn(min = 36.dp)
                    .clip(RoundedCornerShape(9.dp))
                    .background(if (selected) MaterialTheme.colorScheme.surface else Color.Transparent)
                    .selectable(selected, role = Role.Tab) { onSection(option) },
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    option.title,
                    fontSize = 14.sp,
                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                    maxLines = 1,
                )
            }
        }
    }
}

@Composable
private fun UnconfirmedRow(store: ZapperStore, pending: UnconfirmedZapperCommand) {
    val scope = rememberCoroutineScope()
    ZapperGroup {
        Row(Modifier.padding(14.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Icon(Icons.Outlined.SyncProblem, null, Modifier.size(20.dp), tint = ZapperTint.attention)
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text("Couldn’t confirm “${pending.label}”", fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
                Text(
                    "Your computer may already have applied it. Retrying is safe: it sends the same request.",
                    fontSize = 13.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    TextButton(
                        onClick = { scope.launch { store.retry(pending) } },
                        enabled = store.busy[pending.command.zapperId] == null,
                    ) {
                        Text("Retry", fontWeight = FontWeight.SemiBold)
                    }
                    TextButton(onClick = { store.dismiss(pending) }) {
                        Text("Dismiss", color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
        }
    }
}

/** A tappable row with a leading icon, used across the overview's groups. */
@Composable
internal fun ZapperRow(
    title: String,
    detail: String? = null,
    leading: @Composable () -> Unit,
    trailing: (@Composable () -> Unit)? = null,
    chevron: Boolean = true,
    onLongClick: (() -> Unit)? = null,
    onClick: (() -> Unit)?,
) {
    Row(
        Modifier.fillMaxWidth()
            .then(
                if (onClick != null || onLongClick != null)
                    Modifier.combinedClickable(onClick = { onClick?.invoke() }, onLongClick = onLongClick)
                else Modifier
            )
            .heightIn(min = 48.dp)
            .padding(horizontal = 16.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Box(Modifier.width(22.dp), contentAlignment = Alignment.Center) { leading() }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, fontSize = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (!detail.isNullOrEmpty())
                Text(detail, fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        trailing?.invoke()
        if (chevron && onClick != null)
            Icon(Icons.Outlined.ChevronRight, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
    }
}

@Composable
private fun RowIcon(icon: ImageVector, tint: Color = MaterialTheme.colorScheme.onSurfaceVariant) {
    Icon(icon, null, Modifier.size(19.dp), tint = tint)
}

private fun LazyListScope.overview(
    workspace: WorkspaceViewModel,
    zapper: Zapper,
    events: List<ZapperEvent>,
    showsAllReports: Boolean,
    toggleReports: () -> Unit,
    push: (ZapperRoute) -> Unit,
    openChat: (String, String) -> Unit,
    answer: (ZapperDecision) -> Unit,
    message: (ZapperWorker) -> Unit,
    acknowledge: (List<String>) -> Unit,
    showSection: (ZapperSection) -> Unit,
) {
    val store = workspace.zappers
    val asks = zapper.needsYouItems
    if (asks.isNotEmpty())
        item("needs") {
            ZapperGroup(title = "Needs you", titleColor = ZapperTint.attention) {
                asks.forEachIndexed { index, item ->
                    if (index > 0) ZapperDivider(48.dp)
                    Row(
                        Modifier.fillMaxWidth()
                            .clickable {
                                when (item) {
                                    is ZapperNeedsYouItem.Decision -> answer(item.decision)
                                    is ZapperNeedsYouItem.Issue -> push(ZapperRoute.Issue(zapper.id, item.issueId))
                                }
                            }
                            .padding(horizontal = 16.dp, vertical = 12.dp),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        RowIcon(
                            if (item is ZapperNeedsYouItem.Decision) Icons.Outlined.HelpOutline else Icons.Outlined.PersonSearch,
                            ZapperTint.attention,
                        )
                        Text(item.label.split("\n\n").first(), Modifier.weight(1f), fontSize = 15.sp, maxLines = 4, overflow = TextOverflow.Ellipsis)
                        Text("Answer", fontSize = 15.sp, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.primary)
                    }
                }
            }
        }
    val live = store.orderedThreads(zapper).filter { store.rank(it) != ZapperThreadRank.Idle }
    if (live.isNotEmpty())
        item("live") {
            ZapperGroup(title = "In flight") {
                live.take(4).forEachIndexed { index, worker ->
                    if (index > 0) ZapperDivider(48.dp)
                    ThreadRow(store, zapper, worker, openChat, message)
                }
                if (live.size > 4) {
                    ZapperDivider(48.dp)
                    ZapperRow("See all ${live.size} threads", leading = {}, onClick = { showSection(ZapperSection.Threads) })
                }
            }
        }
    if (events.isNotEmpty())
        item("reports") {
            val newest = events.reversed()
            val shown = if (showsAllReports) newest else newest.take(5)
            val unread = events.filter { !it.acknowledged }.map { it.id }
            ZapperGroup(
                title = "Reports",
                trailing = {
                    if (unread.isNotEmpty()) TextButton(onClick = { acknowledge(unread) }) { Text("Mark all as read", fontSize = 13.sp) }
                },
            ) {
                shown.forEachIndexed { index, event ->
                    if (index > 0) ZapperDivider(36.dp)
                    ReportRow(
                        event,
                        reportSource(store, event, zapper),
                        onMarkRead = if (event.acknowledged) null else ({ acknowledge(listOf(event.id)) }),
                    ) {
                        acknowledge(listOf(event.id))
                        val code = event.issueCode
                        if (event.workerChatId.isNotEmpty()) openChat(event.workerChatId, "Thread")
                        else if (code != null) push(ZapperRoute.Issue(zapper.id, code))
                    }
                }
                if (newest.size > 5) {
                    ZapperDivider(36.dp)
                    ZapperRow(
                        if (showsAllReports) "Show fewer" else "Show all ${newest.size} reports",
                        leading = {},
                        chevron = false,
                        onClick = toggleReports,
                    )
                }
            }
        }
    val open = zapper.issues.filter { !it.details.status.terminal }
    if (open.isNotEmpty())
        item("issues") {
            ZapperGroup(title = "Issues") {
                ZapperIssueStatus.board.filter { !it.terminal }.mapNotNull { status ->
                    open.count { it.details.status == status }.takeIf { it > 0 }?.let { status to it }
                }.forEachIndexed { index, (status, count) ->
                    if (index > 0) ZapperDivider(48.dp)
                    ZapperRow(
                        status.label,
                        leading = { IssueStatusIcon(status) },
                        trailing = { Text("$count", fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurfaceVariant) },
                        onClick = { showSection(ZapperSection.Issues) },
                    )
                }
            }
        }
    if (zapper.config.repositories.isNotEmpty())
        item("repositories") {
            ZapperGroup(title = "Repositories") {
                zapper.config.repositories.forEachIndexed { index, repository ->
                    if (index > 0) ZapperDivider(48.dp)
                    ZapperRow(
                        workspace.projects.firstOrNull { it.id == repository.spaceId }?.name ?: "Repository",
                        leading = { RowIcon(Icons.Outlined.Folder) },
                        onClick = null,
                    )
                }
            }
        }
    item("setup") {
        ZapperGroup(title = "Setup") {
            val model = zapper.config.coordinatorModel
            Fact("Coordinator", zapperHarnessName(model.harness) + (model.model?.takeIf { it.isNotEmpty() }?.let { " · $it" } ?: ""))
            ZapperDivider()
            Fact("Threads at once", "${zapper.config.maxConcurrentWorkers}")
            ZapperDivider()
            Fact("Automatic follow-ups", "${zapper.config.maxFollowups}")
        }
    }
}

@Composable
private fun Fact(title: String, value: String) {
    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(title, Modifier.weight(1f), fontSize = 16.sp)
        Text(value, fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

/** Who a report is from: its thread, or the issue it is about. */
private fun reportSource(store: ZapperStore, event: ZapperEvent, zapper: Zapper): String {
    if (event.workerChatId.isEmpty()) return event.issueCode ?: zapper.config.name
    return store.title(event.workerChatId, zapper.workers.firstOrNull { it.chatId == event.workerChatId }?.objective ?: "Thread")
}

@Composable
private fun ReportRow(event: ZapperEvent, source: String, onMarkRead: (() -> Unit)?, open: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    val (icon, tint) =
        when (event.kind) {
            "settled" -> Icons.Outlined.CheckCircle to ZapperTint.working
            "needsInput" -> Icons.Outlined.HelpOutline to ZapperTint.attention
            "failed" -> Icons.Outlined.Error to ZapperTint.blocked
            "interrupted" -> Icons.Outlined.PauseCircle to MaterialTheme.colorScheme.onSurfaceVariant
            else -> Icons.Outlined.Info to MaterialTheme.colorScheme.onSurfaceVariant
        }
    Box {
        SwipeActionsRow(
            trailing =
                listOfNotNull(onMarkRead?.let { SwipeAction("Mark as read", Icons.Outlined.Done, MaterialTheme.colorScheme.primary, it) })
        ) {
        Row(
            Modifier.fillMaxWidth()
                .combinedClickable(onClick = open, onLongClick = { if (onMarkRead != null) menu = true })
                .padding(horizontal = 14.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Box(
                Modifier.padding(top = 6.dp)
                    .size(8.dp)
                    .clip(CircleShape)
                    .background(if (event.acknowledged) Color.Transparent else MaterialTheme.colorScheme.primary)
            )
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Icon(icon, null, Modifier.size(14.dp), tint = tint)
                    Text(
                        event.title,
                        fontSize = 15.sp,
                        fontWeight = if (event.acknowledged) FontWeight.Normal else FontWeight.SemiBold,
                    )
                }
                Text(source, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                val code = event.issueCode
                val summary = (if (code != null) event.summary.drop(code.length + 1) else event.summary).trim()
                if (summary.isNotEmpty())
                    Text(summary, fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3, overflow = TextOverflow.Ellipsis)
            }
            if (onMarkRead != null)
                Icon(
                    Icons.Outlined.Done,
                    "Mark as read",
                    Modifier.size(32.dp).clip(CircleShape).clickable(onClick = onMarkRead).padding(7.dp),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
        }
        }
        ZuseMenu(menu, { menu = false }) {
            if (onMarkRead != null) MenuItem("Mark as read", Icons.Outlined.Done, onClick = onMarkRead)
        }
    }
}

@Composable
private fun ThreadRow(
    store: ZapperStore,
    zapper: Zapper,
    worker: ZapperWorker,
    openChat: (String, String) -> Unit,
    message: (ZapperWorker) -> Unit,
) {
    val rank = store.rank(worker)
    val title = store.title(worker.chatId, worker.objective)
    var menu by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val state =
        when {
            worker.queuePosition != null ->
                if (worker.queuePosition == 1) "Queued · starts next" else "Queued · #${worker.queuePosition} in line"
            rank == ZapperThreadRank.Idle && store.chats[worker.chatId]?.lastMessageAt == null -> "Hasn’t started yet"
            else -> rank.label
        }
    val archive = { scope.launch { store.perform(ZapperAction.ArchiveWorker(worker.chatId), zapper, "Archive") }; Unit }
    val stop = { scope.launch { store.perform(ZapperAction.StopWorker(worker.chatId), zapper, "Stop") }; Unit }
    Box {
        SwipeActionsRow(
            leading = listOf(SwipeAction("Message", Icons.AutoMirrored.Outlined.Reply, MaterialTheme.colorScheme.primary) { message(worker) }),
            trailing =
                listOf(
                    SwipeAction("Archive", Icons.Outlined.Archive, Color.Gray, archive),
                    SwipeAction("Stop", Icons.Outlined.Stop, ZapperTint.attention, stop),
                ),
        ) {
            ZapperRow(
                title,
                if (title == worker.objective) state else "$state · ${worker.objective}",
                leading = { ZapperThreadMark(rank) },
                onLongClick = { menu = true },
                onClick = if (worker.queued) null else ({ openChat(worker.chatId, worker.objective) }),
            )
        }
        ZuseMenu(menu, { menu = false }) {
            MenuItem("Message…", Icons.AutoMirrored.Outlined.Reply) { message(worker) }
            MenuItem("Stop", Icons.Outlined.Stop, onClick = stop)
            MenuItem("Release from Zapper", Icons.AutoMirrored.Outlined.Undo) {
                scope.launch { store.perform(ZapperAction.ReleaseWorker(worker.chatId), zapper, "Release") }
            }
            MenuItem("Archive", Icons.Outlined.Archive, destructive = true, onClick = archive)
        }
    }
}

private fun LazyListScope.threads(
    store: ZapperStore,
    zapper: Zapper,
    openChat: (String, String) -> Unit,
    message: (ZapperWorker) -> Unit,
) {
    val ordered = store.orderedThreads(zapper)
    item("threads") {
        if (ordered.isEmpty())
            ZapperGroup {
                ZapperEmpty(
                    Icons.Outlined.Forum,
                    "No threads yet",
                    "Ask ${zapper.config.name} to start on something. Its threads show up here.",
                )
            }
        else
            ZapperGroup(
                title = "Threads",
                footer =
                    "Up to ${zapper.config.maxConcurrentWorkers} run at once. Swipe or touch and hold a thread to message, stop, release or archive it.",
            ) {
                ordered.forEachIndexed { index, worker ->
                    if (index > 0) ZapperDivider(48.dp)
                    ThreadRow(store, zapper, worker, openChat, message)
                }
            }
    }
    val finished = zapper.finishedThreads.filter { store.chats[it]?.archived != true }
    if (finished.isNotEmpty())
        item("finished") {
            ZapperGroup(title = "Finished") {
                finished.forEachIndexed { index, chat ->
                    if (index > 0) ZapperDivider(48.dp)
                    val title = store.title(chat, "Finished thread")
                    ZapperRow(title, leading = { RowIcon(Icons.Outlined.CheckCircle) }, onClick = { openChat(chat, title) })
                }
            }
        }
    if (zapper.previousCoordinatorChats.isNotEmpty())
        item("earlier") {
            ZapperGroup(title = "Earlier conversations") {
                zapper.previousCoordinatorChats.reversed().forEachIndexed { index, chat ->
                    if (index > 0) ZapperDivider(48.dp)
                    val title = store.title(chat, zapper.config.name)
                    ZapperRow(title, leading = { RowIcon(Icons.Outlined.History) }, onClick = { openChat(chat, title) })
                }
            }
        }
}

private fun LazyListScope.issues(
    workspace: WorkspaceViewModel,
    zapper: Zapper,
    showsClosed: Boolean,
    toggleClosed: () -> Unit,
    push: (ZapperRoute) -> Unit,
) {
    val board = zapper.issueBoard()
    val open = board.filter { !it.first.terminal }
    val closed = board.filter { it.first.terminal }
    if (board.isEmpty())
        item("no-issues") {
            ZapperGroup {
                ZapperEmpty(Icons.Outlined.Checklist, "No issues yet", "${zapper.config.name} tracks its work here as it plans.")
            }
        }
    fun group(status: ZapperIssueStatus, issues: List<ZapperIssue>) =
        item("group:${status.wire}") {
            ZapperGroup(title = "${status.label}  ${issues.size}") {
                issues.forEachIndexed { index, issue ->
                    if (index > 0) ZapperDivider(48.dp)
                    IssueListRow(workspace, issue, zapper, Modifier.padding(horizontal = 16.dp)) {
                        push(ZapperRoute.Issue(zapper.id, issue.id))
                    }
                }
            }
        }
    open.forEach { (status, issues) -> group(status, issues) }
    if (closed.isNotEmpty()) {
        val count = closed.sumOf { it.second.size }
        item("closed-toggle") {
            ZapperGroup {
                ZapperRow(
                    if (showsClosed) "Hide closed issues" else "Show $count closed issue${if (count == 1) "" else "s"}",
                    leading = {},
                    chevron = false,
                    onClick = toggleClosed,
                )
            }
        }
        if (showsClosed) closed.forEach { (status, issues) -> group(status, issues) }
    }
}

private fun LazyListScope.drive(zapper: Zapper, files: List<ZapperFile>, push: (ZapperRoute) -> Unit) {
    val documents = files.filter(ZapperDrive::isDocument)
    item("drive") {
        if (documents.isEmpty())
            ZapperGroup {
                ZapperEmpty(
                    Icons.Outlined.Folder,
                    "Nothing in Drive yet",
                    "Notes, the digest and thread rules appear here once ${zapper.config.name} writes them.",
                )
            }
        else
            ZapperGroup(footer = "Every edit keeps a version you can restore.") {
                documents.forEachIndexed { index, file ->
                    if (index > 0) ZapperDivider(48.dp)
                    ZapperRow(
                        ZapperDrive.title(file.path) + "  v${file.version}",
                        ZapperDrive.preview(file.content),
                        leading = { RowIcon(Icons.Outlined.Description) },
                        onClick = { push(ZapperRoute.Document(zapper.id, file.path)) },
                    )
                }
            }
    }
}
