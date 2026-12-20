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

enum class InternSection(val title: String) {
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
 * One Intern's overview: what needs you, threads in flight, reports, issues, Drive and setup. Beside
 * a conversation ([embedded]) it leaves the header to the pane.
 */
@Composable
internal fun InternDetailScreen(
    workspace: WorkspaceViewModel,
    internID: String,
    push: (InternRoute) -> Unit,
    onBack: (() -> Unit)?,
    close: () -> Unit,
    embedded: Boolean = false,
) {
    val store = workspace.interns
    val intern = store.intern(internID)
    Column(Modifier.fillMaxSize()) {
        if (!embedded)
            InternPageHeader(intern?.config?.name ?: "Intern", onBack) { if (intern != null) ManageMenu(store, intern, close) }
        Box(Modifier.weight(1f).fillMaxWidth()) {
            when {
                intern != null -> InternOverview(workspace, intern, push, close, embedded)
                store.loaded ->
                    NativeEmptyState(
                        Icons.Outlined.Delete,
                        "Intern removed",
                        "This Intern is no longer on ${workspace.sourceLabel}.",
                    ) {
                        TextButton(onClick = close) { Text("Back to Interns") }
                    }
                !store.connected ->
                    NativeEmptyState(Icons.Outlined.CloudOff, "Not connected", "Connect to your computer to see this Intern.")
                else -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
            }
        }
    }
}

@Composable
private fun ManageMenu(store: InternStore, intern: Intern, close: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    var confirmation by remember { mutableStateOf<ManageAction?>(null) }
    val scope = rememberCoroutineScope()
    Box {
        SmallIcon(Icons.Outlined.MoreHoriz, "Manage", { menu = true }, enabled = store.busy[intern.id] == null)
        ZuseMenu(menu, { menu = false }) {
            if (intern.status == InternStatus.Active)
                MenuItem("Pause", Icons.Outlined.Pause) {
                    scope.launch { store.perform(InternAction.SetStatus(InternStatus.Paused), intern, "Pause") }
                }
            else
                MenuItem("Resume", Icons.Outlined.PlayArrow) {
                    scope.launch { store.perform(InternAction.SetStatus(InternStatus.Active), intern, "Resume") }
                }
            MenuItem("Start a fresh conversation", Icons.Outlined.RestartAlt) { confirmation = ManageAction.Fresh }
            MenuDivider()
            if (intern.status != InternStatus.Stopped && intern.status != InternStatus.Archived)
                MenuItem("Stop Intern", Icons.Outlined.StopCircle) { confirmation = ManageAction.Stop }
            if (intern.status != InternStatus.Archived)
                MenuItem("Archive Intern and threads", Icons.Outlined.Archive) { confirmation = ManageAction.Archive }
            MenuItem("Delete Intern…", Icons.Outlined.Delete, destructive = true) { confirmation = ManageAction.Delete }
        }
    }
    val name = intern.config.name
    confirmation?.let { action ->
        InternConfirm(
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
                    ManageAction.Archive -> "Its threads are archived too. You can resume the Intern later."
                    ManageAction.Delete -> "Its threads and documents are kept."
                    ManageAction.Fresh ->
                        "$name keeps its threads, documents and decisions. The current conversation moves to Earlier conversations."
                },
            action =
                when (action) {
                    ManageAction.Stop -> "Stop Intern"
                    ManageAction.Archive -> "Archive Intern and threads"
                    ManageAction.Delete -> "Delete Intern"
                    ManageAction.Fresh -> "Start fresh"
                },
            destructive = action != ManageAction.Fresh,
            onDismiss = { confirmation = null },
        ) {
            scope.launch {
                when (action) {
                    ManageAction.Stop -> store.perform(InternAction.SetStatus(InternStatus.Stopped), intern, "Stop")
                    ManageAction.Archive -> store.perform(InternAction.SetStatus(InternStatus.Archived), intern, "Archive")
                    ManageAction.Fresh -> store.perform(InternAction.FreshConversation, intern, "Fresh conversation")
                    ManageAction.Delete -> if (store.perform(InternAction.Delete, intern, "Delete")) close()
                }
            }
        }
    }
}

@Composable
private fun InternOverview(
    workspace: WorkspaceViewModel,
    intern: Intern,
    push: (InternRoute) -> Unit,
    close: () -> Unit,
    embedded: Boolean,
) {
    val store = workspace.interns
    var section by rememberSaveable { mutableStateOf(InternSection.Overview) }
    var events by remember(intern.id) { mutableStateOf<List<InternEvent>>(emptyList()) }
    var files by remember(intern.id) { mutableStateOf<List<InternFile>>(emptyList()) }
    var answering by remember { mutableStateOf<InternDecision?>(null) }
    var messaging by remember { mutableStateOf<InternWorker?>(null) }
    var showsAllReports by remember { mutableStateOf(false) }
    var showsClosedIssues by remember { mutableStateOf(false) }
    var refreshing by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    suspend fun reload() {
        val loadedEvents = scope.async { runCatching { store.events(intern.id) }.getOrNull() }
        val loadedFiles = scope.async { runCatching { store.files(intern.id) }.getOrNull() }
        loadedEvents.await()?.let { events = it }
        loadedFiles.await()?.let { files = it }
    }
    fun acknowledge(ids: List<String>) {
        scope.launch {
            store.acknowledge(intern.id, ids)
            events = events.map { if (it.id in ids) it.copy(acknowledged = true) else it }
        }
    }
    LaunchedEffect(intern.id, intern.revision, intern.activityRevision, store.connected) { reload() }
    val beside = LocalInternBesideChat.current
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
                    Hero(store, intern)
                    if (embedded)
                        Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp), horizontalArrangement = Arrangement.End) {
                            ManageMenu(store, intern, close)
                        }
                }
            }
            store.unconfirmed[intern.id]?.let { pending -> item("unconfirmed") { UnconfirmedRow(store, pending) } }
            item("sections") { SectionPicker(section) { section = it } }
            when (section) {
                InternSection.Overview ->
                    overview(
                        workspace,
                        intern,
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
                InternSection.Issues ->
                    issues(workspace, intern, showsClosedIssues, { showsClosedIssues = !showsClosedIssues }, push)
                InternSection.Threads -> threads(store, intern, openChat) { messaging = it }
                InternSection.Drive -> drive(intern, files, push)
            }
        }
    }
    answering?.let { decision ->
        InternAnswerSheet(
            "Answer",
            decision.question,
            "Your answer",
            "Send answer",
            onDismiss = { answering = null },
        ) { text ->
            store.perform(InternAction.Decide(decision.copy(answer = text)), intern, "Answer")
        }
    }
    messaging?.let { worker ->
        InternAnswerSheet(
            "Message thread",
            store.title(worker.chatId, worker.objective),
            "What should this thread do next?",
            "Send",
            footnote = "Your message becomes the thread’s new objective.",
            onDismiss = { messaging = null },
        ) { text ->
            store.perform(InternAction.MessageWorker(worker.chatId, text, automatic = false), intern, "Message")
        }
    }
    InternFailureAlert(store, intern.id, "Couldn’t update ${intern.config.name}")
}

@Composable
private fun Hero(store: InternStore, intern: Intern) {
    var expanded by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val busy = store.busy[intern.id]
    val working = store.workingCount(intern)
    val status =
        when {
            intern.status != InternStatus.Active -> intern.status.label
            working == 0 -> "Active"
            working == 1 -> "1 thread working"
            else -> "$working threads working"
        }
    Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
            InternTile(intern, 56.dp)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(intern.config.name, fontSize = 20.sp, fontWeight = FontWeight.Bold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Box(Modifier.size(7.dp).clip(CircleShape).background(InternTint.status(intern.status)))
                    Text(status, fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            if (intern.status == InternStatus.Active || intern.status == InternStatus.Paused) {
                val next = if (intern.status == InternStatus.Active) InternStatus.Paused else InternStatus.Active
                OutlinedButton(
                    onClick = {
                        scope.launch {
                            store.perform(InternAction.SetStatus(next), intern, if (next == InternStatus.Paused) "Pause" else "Resume")
                        }
                    },
                    enabled = busy == null,
                    contentPadding = PaddingValues(horizontal = 14.dp),
                    modifier = Modifier.heightIn(min = 36.dp),
                ) {
                    if (busy == "Pause" || busy == "Resume") CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp)
                    else {
                        Icon(if (next == InternStatus.Paused) Icons.Outlined.Pause else Icons.Outlined.PlayArrow, null, Modifier.size(16.dp))
                        Spacer(Modifier.width(4.dp))
                        Text(if (next == InternStatus.Paused) "Pause" else "Resume", fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                    }
                }
            }
        }
        val purpose = intern.config.purpose.trim()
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
private fun SectionPicker(section: InternSection, onSection: (InternSection) -> Unit) {
    Row(
        Modifier.fillMaxWidth()
            .padding(horizontal = 16.dp)
            .clip(RoundedCornerShape(12.dp))
            .background(MaterialTheme.colorScheme.surfaceContainerHigh)
            .padding(3.dp),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        InternSection.entries.forEach { option ->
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
private fun UnconfirmedRow(store: InternStore, pending: UnconfirmedInternCommand) {
    val scope = rememberCoroutineScope()
    InternGroup {
        Row(Modifier.padding(14.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Icon(Icons.Outlined.SyncProblem, null, Modifier.size(20.dp), tint = InternTint.attention)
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
                        enabled = store.busy[pending.command.internId] == null,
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
internal fun InternRow(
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
    intern: Intern,
    events: List<InternEvent>,
    showsAllReports: Boolean,
    toggleReports: () -> Unit,
    push: (InternRoute) -> Unit,
    openChat: (String, String) -> Unit,
    answer: (InternDecision) -> Unit,
    message: (InternWorker) -> Unit,
    acknowledge: (List<String>) -> Unit,
    showSection: (InternSection) -> Unit,
) {
    val store = workspace.interns
    val asks = intern.needsYouItems
    if (asks.isNotEmpty())
        item("needs") {
            InternGroup(title = "Needs you", titleColor = InternTint.attention) {
                asks.forEachIndexed { index, item ->
                    if (index > 0) InternDivider(48.dp)
                    Row(
                        Modifier.fillMaxWidth()
                            .clickable {
                                when (item) {
                                    is InternNeedsYouItem.Decision -> answer(item.decision)
                                    is InternNeedsYouItem.Issue -> push(InternRoute.Issue(intern.id, item.issueId))
                                }
                            }
                            .padding(horizontal = 16.dp, vertical = 12.dp),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        RowIcon(
                            if (item is InternNeedsYouItem.Decision) Icons.Outlined.HelpOutline else Icons.Outlined.PersonSearch,
                            InternTint.attention,
                        )
                        Text(item.label.split("\n\n").first(), Modifier.weight(1f), fontSize = 15.sp, maxLines = 4, overflow = TextOverflow.Ellipsis)
                        Text("Answer", fontSize = 15.sp, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.primary)
                    }
                }
            }
        }
    val live = store.orderedThreads(intern).filter { store.rank(it) != InternThreadRank.Idle }
    if (live.isNotEmpty())
        item("live") {
            InternGroup(title = "In flight") {
                live.take(4).forEachIndexed { index, worker ->
                    if (index > 0) InternDivider(48.dp)
                    ThreadRow(store, intern, worker, openChat, message)
                }
                if (live.size > 4) {
                    InternDivider(48.dp)
                    InternRow("See all ${live.size} threads", leading = {}, onClick = { showSection(InternSection.Threads) })
                }
            }
        }
    if (events.isNotEmpty())
        item("reports") {
            val newest = events.reversed()
            val shown = if (showsAllReports) newest else newest.take(5)
            val unread = events.filter { !it.acknowledged }.map { it.id }
            InternGroup(
                title = "Reports",
                trailing = {
                    if (unread.isNotEmpty()) TextButton(onClick = { acknowledge(unread) }) { Text("Mark all as read", fontSize = 13.sp) }
                },
            ) {
                shown.forEachIndexed { index, event ->
                    if (index > 0) InternDivider(36.dp)
                    ReportRow(
                        event,
                        reportSource(store, event, intern),
                        onMarkRead = if (event.acknowledged) null else ({ acknowledge(listOf(event.id)) }),
                    ) {
                        acknowledge(listOf(event.id))
                        val code = event.issueCode
                        if (event.workerChatId.isNotEmpty()) openChat(event.workerChatId, "Thread")
                        else if (code != null) push(InternRoute.Issue(intern.id, code))
                    }
                }
                if (newest.size > 5) {
                    InternDivider(36.dp)
                    InternRow(
                        if (showsAllReports) "Show fewer" else "Show all ${newest.size} reports",
                        leading = {},
                        chevron = false,
                        onClick = toggleReports,
                    )
                }
            }
        }
    val open = intern.issues.filter { !it.details.status.terminal }
    if (open.isNotEmpty())
        item("issues") {
            InternGroup(title = "Issues") {
                InternIssueStatus.board.filter { !it.terminal }.mapNotNull { status ->
                    open.count { it.details.status == status }.takeIf { it > 0 }?.let { status to it }
                }.forEachIndexed { index, (status, count) ->
                    if (index > 0) InternDivider(48.dp)
                    InternRow(
                        status.label,
                        leading = { IssueStatusIcon(status) },
                        trailing = { Text("$count", fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurfaceVariant) },
                        onClick = { showSection(InternSection.Issues) },
                    )
                }
            }
        }
    if (intern.config.repositories.isNotEmpty())
        item("repositories") {
            InternGroup(title = "Repositories") {
                intern.config.repositories.forEachIndexed { index, repository ->
                    if (index > 0) InternDivider(48.dp)
                    InternRow(
                        workspace.projects.firstOrNull { it.id == repository.spaceId }?.name ?: "Repository",
                        leading = { RowIcon(Icons.Outlined.Folder) },
                        onClick = null,
                    )
                }
            }
        }
    item("setup") {
        InternGroup(title = "Setup") {
            val model = intern.config.coordinatorModel
            Fact("Coordinator", internHarnessName(model.harness) + (model.model?.takeIf { it.isNotEmpty() }?.let { " · $it" } ?: ""))
            InternDivider()
            Fact("Threads at once", "${intern.config.maxConcurrentWorkers}")
            InternDivider()
            Fact("Automatic follow-ups", "${intern.config.maxFollowups}")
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
private fun reportSource(store: InternStore, event: InternEvent, intern: Intern): String {
    if (event.workerChatId.isEmpty()) return event.issueCode ?: intern.config.name
    return store.title(event.workerChatId, intern.workers.firstOrNull { it.chatId == event.workerChatId }?.objective ?: "Thread")
}

@Composable
private fun ReportRow(event: InternEvent, source: String, onMarkRead: (() -> Unit)?, open: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    val (icon, tint) =
        when (event.kind) {
            "settled" -> Icons.Outlined.CheckCircle to InternTint.working
            "needsInput" -> Icons.Outlined.HelpOutline to InternTint.attention
            "failed" -> Icons.Outlined.Error to InternTint.blocked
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
    store: InternStore,
    intern: Intern,
    worker: InternWorker,
    openChat: (String, String) -> Unit,
    message: (InternWorker) -> Unit,
) {
    val rank = store.rank(worker)
    val title = store.title(worker.chatId, worker.objective)
    var menu by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val state =
        when {
            worker.queuePosition != null ->
                if (worker.queuePosition == 1) "Queued · starts next" else "Queued · #${worker.queuePosition} in line"
            rank == InternThreadRank.Idle && store.chats[worker.chatId]?.lastMessageAt == null -> "Hasn’t started yet"
            else -> rank.label
        }
    val archive = { scope.launch { store.perform(InternAction.ArchiveWorker(worker.chatId), intern, "Archive") }; Unit }
    val stop = { scope.launch { store.perform(InternAction.StopWorker(worker.chatId), intern, "Stop") }; Unit }
    Box {
        SwipeActionsRow(
            leading = listOf(SwipeAction("Message", Icons.AutoMirrored.Outlined.Reply, MaterialTheme.colorScheme.primary) { message(worker) }),
            trailing =
                listOf(
                    SwipeAction("Archive", Icons.Outlined.Archive, Color.Gray, archive),
                    SwipeAction("Stop", Icons.Outlined.Stop, InternTint.attention, stop),
                ),
        ) {
            InternRow(
                title,
                if (title == worker.objective) state else "$state · ${worker.objective}",
                leading = { InternThreadMark(rank) },
                onLongClick = { menu = true },
                onClick = if (worker.queued) null else ({ openChat(worker.chatId, worker.objective) }),
            )
        }
        ZuseMenu(menu, { menu = false }) {
            MenuItem("Message…", Icons.AutoMirrored.Outlined.Reply) { message(worker) }
            MenuItem("Stop", Icons.Outlined.Stop, onClick = stop)
            MenuItem("Release from Intern", Icons.AutoMirrored.Outlined.Undo) {
                scope.launch { store.perform(InternAction.ReleaseWorker(worker.chatId), intern, "Release") }
            }
            MenuItem("Archive", Icons.Outlined.Archive, destructive = true, onClick = archive)
        }
    }
}

private fun LazyListScope.threads(
    store: InternStore,
    intern: Intern,
    openChat: (String, String) -> Unit,
    message: (InternWorker) -> Unit,
) {
    val ordered = store.orderedThreads(intern)
    item("threads") {
        if (ordered.isEmpty())
            InternGroup {
                InternEmpty(
                    Icons.Outlined.Forum,
                    "No threads yet",
                    "Ask ${intern.config.name} to start on something. Its threads show up here.",
                )
            }
        else
            InternGroup(
                title = "Threads",
                footer =
                    "Up to ${intern.config.maxConcurrentWorkers} run at once. Swipe or touch and hold a thread to message, stop, release or archive it.",
            ) {
                ordered.forEachIndexed { index, worker ->
                    if (index > 0) InternDivider(48.dp)
                    ThreadRow(store, intern, worker, openChat, message)
                }
            }
    }
    val finished = intern.finishedThreads.filter { store.chats[it]?.archived != true }
    if (finished.isNotEmpty())
        item("finished") {
            InternGroup(title = "Finished") {
                finished.forEachIndexed { index, chat ->
                    if (index > 0) InternDivider(48.dp)
                    val title = store.title(chat, "Finished thread")
                    InternRow(title, leading = { RowIcon(Icons.Outlined.CheckCircle) }, onClick = { openChat(chat, title) })
                }
            }
        }
    if (intern.previousCoordinatorChats.isNotEmpty())
        item("earlier") {
            InternGroup(title = "Earlier conversations") {
                intern.previousCoordinatorChats.reversed().forEachIndexed { index, chat ->
                    if (index > 0) InternDivider(48.dp)
                    val title = store.title(chat, intern.config.name)
                    InternRow(title, leading = { RowIcon(Icons.Outlined.History) }, onClick = { openChat(chat, title) })
                }
            }
        }
}

private fun LazyListScope.issues(
    workspace: WorkspaceViewModel,
    intern: Intern,
    showsClosed: Boolean,
    toggleClosed: () -> Unit,
    push: (InternRoute) -> Unit,
) {
    val board = intern.issueBoard()
    val open = board.filter { !it.first.terminal }
    val closed = board.filter { it.first.terminal }
    if (board.isEmpty())
        item("no-issues") {
            InternGroup {
                InternEmpty(Icons.Outlined.Checklist, "No issues yet", "${intern.config.name} tracks its work here as it plans.")
            }
        }
    fun group(status: InternIssueStatus, issues: List<InternIssue>) =
        item("group:${status.wire}") {
            InternGroup(title = "${status.label}  ${issues.size}") {
                issues.forEachIndexed { index, issue ->
                    if (index > 0) InternDivider(48.dp)
                    IssueListRow(workspace, issue, intern, Modifier.padding(horizontal = 16.dp)) {
                        push(InternRoute.Issue(intern.id, issue.id))
                    }
                }
            }
        }
    open.forEach { (status, issues) -> group(status, issues) }
    if (closed.isNotEmpty()) {
        val count = closed.sumOf { it.second.size }
        item("closed-toggle") {
            InternGroup {
                InternRow(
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

private fun LazyListScope.drive(intern: Intern, files: List<InternFile>, push: (InternRoute) -> Unit) {
    val documents = files.filter(InternDrive::isDocument)
    item("drive") {
        if (documents.isEmpty())
            InternGroup {
                InternEmpty(
                    Icons.Outlined.Folder,
                    "Nothing in Drive yet",
                    "Notes, the digest and thread rules appear here once ${intern.config.name} writes them.",
                )
            }
        else
            InternGroup(footer = "Every edit keeps a version you can restore.") {
                documents.forEachIndexed { index, file ->
                    if (index > 0) InternDivider(48.dp)
                    InternRow(
                        InternDrive.title(file.path) + "  v${file.version}",
                        InternDrive.preview(file.content),
                        leading = { RowIcon(Icons.Outlined.Description) },
                        onClick = { push(InternRoute.Document(intern.id, file.path)) },
                    )
                }
            }
    }
}
