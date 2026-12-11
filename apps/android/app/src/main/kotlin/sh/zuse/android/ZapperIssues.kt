@file:OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)

package sh.zuse.android

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import sh.zuse.core.*

// Rows

/** One issue in a list: status, title, then counts, priority, owner and age. */
@Composable
internal fun IssueListRow(
    workspace: WorkspaceViewModel,
    issue: ZapperIssue,
    zapper: Zapper?,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) {
    val comments = issue.activity.count { it.kind == "comment" || it.kind == "question" }
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).then(modifier).heightIn(min = 44.dp).semantics(mergeDescendants = true) {},
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        IssueStatusIcon(issue.details.status)
        Text(issue.details.title, Modifier.weight(1f), fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (comments > 0)
            Row(
                Modifier.clip(CircleShape)
                    .border(.5.dp, MaterialTheme.colorScheme.onSurface.copy(alpha = .1f), CircleShape)
                    .padding(horizontal = 5.dp, vertical = 2.dp)
                    .semantics { contentDescription = if (comments == 1) "1 comment" else "$comments comments" },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Icon(Icons.Outlined.ChatBubbleOutline, null, Modifier.size(11.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                Text("$comments", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        if (issue.pullRequests.isNotEmpty()) PullRequestGlyph(PullRequestState.Open, size = 12.dp)
        IssuePriorityIcon(issue.details.priority, 13.dp)
        IssueOwnerMark(issue.details.currentOwner, zapper, workspace)
        Text(
            CompactTime.label(issue.updatedAt),
            Modifier.widthIn(min = 24.dp),
            fontSize = 13.sp,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.End,
        )
    }
}

/** A status group's header: label, count and a fold chevron. */
@Composable
internal fun IssueSectionHeader(status: ZapperIssueStatus, count: Int, collapsed: Boolean, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth()
            .clickable(onClick = onClick)
            .heightIn(min = 36.dp)
            .padding(horizontal = 16.dp)
            .semantics(mergeDescendants = true) {
                contentDescription = "${status.label}, $count" + if (collapsed) ", collapsed" else ""
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(
            status.label,
            fontSize = 14.sp,
            fontWeight = FontWeight.Medium,
            color = if (status == ZapperIssueStatus.NeedsYou) ZapperTint.attention else MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (!collapsed || !status.terminal)
            Text("$count", fontSize = 14.sp, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
        Icon(
            if (collapsed) Icons.Outlined.ChevronRight else Icons.Outlined.ExpandMore,
            null,
            Modifier.size(14.dp),
            tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f),
        )
    }
}

// Issues list

/** Every Zapper's issues in one list: what is yours first, grouped by status. */
@Composable
internal fun IssuesScreen(workspace: WorkspaceViewModel, push: (ZapperRoute) -> Unit, onBack: (() -> Unit)?) {
    val store = workspace.zappers
    var scope by rememberSaveable { mutableStateOf(IssueScope.ForYou) }
    var filter by remember { mutableStateOf(IssueFilter()) }
    var collapsed by remember { mutableStateOf(setOf(ZapperIssueStatus.Done, ZapperIssueStatus.Canceled)) }
    var showFilter by remember { mutableStateOf(false) }
    var scopeMenu by remember { mutableStateOf(false) }
    val entries = IssueBoard.entries(store.zappers.filter { it.status != ZapperStatus.Archived })
    val sections = IssueBoard.sections(entries, scope, filter)
    val counts = IssueBoard.counts(entries)
    Column(Modifier.fillMaxSize()) {
        ZapperPageHeader("Issues", onBack) { SmallIcon(Icons.Outlined.Tune, "Filter", { showFilter = true }) }
        LazyColumn(Modifier.weight(1f).fillMaxWidth(), contentPadding = PaddingValues(bottom = 24.dp)) {
            item("chips") {
                Row(
                    Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Box {
                        IssueChipButton(scope.label, prominent = true, trailing = Icons.Outlined.ExpandMore) { scopeMenu = true }
                        ZuseMenu(scopeMenu, { scopeMenu = false }, alignEnd = false) {
                            IssueScope.entries.forEach { option ->
                                MenuItem(
                                    option.label,
                                    detail = counts[option]?.takeIf { it > 0 }?.let { "$it open" },
                                    selected = option == scope,
                                ) {
                                    scope = option
                                }
                            }
                        }
                    }
                    IssueChipButton(
                        if (filter.isEmpty) "Filter" else "Filter · ${filter.activeCount}",
                        leading = if (filter.isEmpty) Icons.Outlined.Add else Icons.Outlined.FilterList,
                    ) {
                        showFilter = true
                    }
                }
            }
            when {
                !store.available && store.zappers.isEmpty() ->
                    item("offline") {
                        NativeEmptyState(
                            Icons.Outlined.Computer,
                            "Issues live on your computer",
                            if (store.connected) "${workspace.sourceLabel} runs a version of Zuse without Zappers."
                            else "Connect to your computer to see its Zappers’ issues.",
                        )
                    }
                sections.isEmpty() ->
                    item("empty") {
                        val hasIssues = entries.isNotEmpty()
                        NativeEmptyState(
                            if (hasIssues) Icons.Outlined.CheckCircle else Icons.Outlined.Checklist,
                            if (hasIssues) "Nothing here right now" else "No issues yet",
                            if (hasIssues) "Nothing matches this view."
                            else "Zappers track their work as issues. They show up here as soon as one plans something.",
                        ) {
                            if (hasIssues && (scope != IssueScope.All || !filter.isEmpty))
                                TextButton(onClick = {
                                    scope = IssueScope.All
                                    filter = IssueFilter()
                                }) {
                                    Text("Show all issues", fontWeight = FontWeight.SemiBold)
                                }
                        }
                    }
                else ->
                    sections.forEach { section ->
                        val folded = section.status in collapsed
                        item("header:${section.id}") {
                            IssueSectionHeader(section.status, section.entries.size, folded) {
                                collapsed = if (folded) collapsed - section.status else collapsed + section.status
                            }
                        }
                        if (!folded)
                            items(section.entries, key = { it.id }) { entry ->
                                IssueListRow(workspace, entry.issue, store.zapper(entry.zapperID), Modifier.padding(horizontal = 16.dp)) {
                                    push(ZapperRoute.Issue(entry.zapperID, entry.issue.id))
                                }
                            }
                    }
            }
        }
    }
    if (showFilter)
        IssueFilterSheet(
            store.zappers,
            counts,
            scope,
            filter,
            onScope = { scope = it },
            onFilter = { filter = it },
            onDismiss = { showFilter = false },
        )
}

@Composable
private fun IssueChipButton(
    title: String,
    prominent: Boolean = false,
    leading: androidx.compose.ui.graphics.vector.ImageVector? = null,
    trailing: androidx.compose.ui.graphics.vector.ImageVector? = null,
    onClick: () -> Unit,
) {
    val background = if (prominent) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurface.copy(alpha = .06f)
    val ink = if (prominent) MaterialTheme.colorScheme.surface else MaterialTheme.colorScheme.onSurface
    Row(
        Modifier.clip(CircleShape).background(background).clickable(onClick = onClick).heightIn(min = 34.dp).padding(horizontal = 13.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        leading?.let { Icon(it, null, Modifier.size(14.dp), tint = ink) }
        Text(title, fontSize = 15.sp, fontWeight = FontWeight.Medium, color = ink, maxLines = 1)
        trailing?.let { Icon(it, null, Modifier.size(14.dp), tint = ink.copy(alpha = .8f)) }
    }
}

private enum class FilterPage {
    Main,
    Status,
    Priority,
    Zapper,
}

/** Views and filters for the Issues list. */
@Composable
private fun IssueFilterSheet(
    zappers: List<Zapper>,
    counts: Map<IssueScope, Int>,
    scope: IssueScope,
    filter: IssueFilter,
    onScope: (IssueScope) -> Unit,
    onFilter: (IssueFilter) -> Unit,
    onDismiss: () -> Unit,
) {
    var page by remember { mutableStateOf(FilterPage.Main) }
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Box(Modifier.fillMaxWidth()) {
            if (page != FilterPage.Main)
                Box(Modifier.align(Alignment.CenterStart).padding(start = 4.dp)) {
                    SmallIcon(Icons.AutoMirrored.Outlined.ArrowBack, "Back", { page = FilterPage.Main })
                }
            Text(
                if (page == FilterPage.Main) "Filter" else page.name,
                Modifier.align(Alignment.Center).padding(vertical = 12.dp),
                fontSize = 17.sp,
                fontWeight = FontWeight.SemiBold,
            )
        }
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            when (page) {
                FilterPage.Main -> {
                    ZapperGroup(title = "Views") {
                        IssueScope.entries.forEachIndexed { index, option ->
                            if (index > 0) ZapperDivider()
                            Row(
                                Modifier.fillMaxWidth().clickable { onScope(option) }.heightIn(min = 48.dp).padding(horizontal = 16.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(option.label, Modifier.weight(1f), fontSize = 16.sp)
                                if (option == scope)
                                    Icon(Icons.Outlined.Check, "Selected", Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
                                else
                                    counts[option]?.takeIf { it > 0 }?.let {
                                        Text("$it", fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                    }
                            }
                        }
                    }
                    ZapperGroup(title = "All filters") {
                        FilterRow(Icons.Outlined.Adjust, "Status", filter.statuses.map { it.label }) { page = FilterPage.Status }
                        ZapperDivider(50.dp)
                        FilterRow(Icons.Outlined.BarChart, "Priority", filter.priorities.map { it.label }) { page = FilterPage.Priority }
                        ZapperDivider(50.dp)
                        FilterRow(
                            Icons.Outlined.Bolt,
                            "Zapper",
                            zappers.filter { it.id in filter.zappers }.map { it.config.name },
                        ) {
                            page = FilterPage.Zapper
                        }
                    }
                    if (!filter.isEmpty)
                        ZapperGroup {
                            ZapperRow("Clear filters", leading = {}, chevron = false, onClick = { onFilter(IssueFilter()) })
                        }
                }
                FilterPage.Status ->
                    MultiChoice(
                        ZapperIssueStatus.board.map { ChoiceOption(it, it.label, icon = { IssueStatusIcon(it) }) },
                        filter.statuses,
                    ) {
                        onFilter(filter.copy(statuses = it))
                    }
                FilterPage.Priority ->
                    MultiChoice(
                        ZapperIssuePriority.entries.map { ChoiceOption(it, it.label, icon = { IssuePriorityIcon(it) }) },
                        filter.priorities,
                    ) {
                        onFilter(filter.copy(priorities = it))
                    }
                FilterPage.Zapper ->
                    MultiChoice(
                        zappers.map { zapper -> ChoiceOption(zapper.id, zapper.config.name, icon = { ZapperAvatarView(zapper, 20.dp) }) },
                        filter.zappers,
                    ) {
                        onFilter(filter.copy(zappers = it))
                    }
            }
        }
    }
}

@Composable
private fun FilterRow(icon: androidx.compose.ui.graphics.vector.ImageVector, title: String, values: List<String>, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).heightIn(min = 48.dp).padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(icon, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(title, Modifier.weight(1f), fontSize = 16.sp)
        if (values.isNotEmpty())
            Text(
                if (values.size == 1) values[0] else "${values.size} selected",
                fontSize = 15.sp,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        Icon(Icons.Outlined.ChevronRight, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
    }
}

@Composable
private fun <T> MultiChoice(options: List<ChoiceOption<T>>, selection: Set<T>, update: (Set<T>) -> Unit) {
    ZapperGroup {
        options.forEachIndexed { index, option ->
            if (index > 0) ZapperDivider(50.dp)
            val on = option.value in selection
            Row(
                Modifier.fillMaxWidth()
                    .clickable { update(if (on) selection - option.value else selection + option.value) }
                    .heightIn(min = 48.dp)
                    .padding(horizontal = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                option.icon?.let { Box(Modifier.width(22.dp), contentAlignment = Alignment.Center) { it() } }
                Text(option.title, Modifier.weight(1f), fontSize = 16.sp)
                if (on) Icon(Icons.Outlined.Check, "Selected", Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
            }
        }
    }
}

// Issue detail

private enum class IssueEditor {
    Status,
    Priority,
    Owner,
}

/**
 * One issue in full: its chips, description, linked threads and pull requests, and activity, with a
 * comment field that hands an issue waiting on you back to the Zapper.
 */
@Composable
internal fun ZapperIssueScreen(
    workspace: WorkspaceViewModel,
    zapperID: String,
    issueID: String,
    push: (ZapperRoute) -> Unit,
    onBack: (() -> Unit)?,
) {
    val store = workspace.zappers
    val zapper = store.zapper(zapperID)
    val issue = zapper?.issues?.firstOrNull { it.id == issueID || it.code == issueID }
    var menu by remember { mutableStateOf(false) }
    val clipboard = LocalClipboardManager.current
    Column(Modifier.fillMaxSize()) {
        ZapperPageHeader(issue?.code ?: "Issue", onBack) {
            if (zapper != null && issue != null)
                Box {
                    SmallIcon(Icons.Outlined.MoreHoriz, "More", { menu = true })
                    ZuseMenu(menu, { menu = false }) {
                        MenuItem("Open ${zapper.config.name}", Icons.Outlined.Bolt) { push(ZapperRoute.Overview(zapper.id)) }
                        MenuItem("Copy title", Icons.Outlined.ContentCopy) {
                            clipboard.setText(AnnotatedString(issue.code + " " + issue.details.title))
                        }
                    }
                }
        }
        if (zapper == null || issue == null)
            NativeEmptyState(Icons.Outlined.Checklist, "Issue unavailable", "This issue is no longer on the Zapper.")
        else IssueContent(workspace, zapper, issue, push)
    }
}

@Composable
private fun IssueContent(workspace: WorkspaceViewModel, zapper: Zapper, issue: ZapperIssue, push: (ZapperRoute) -> Unit) {
    val store = workspace.zappers
    var editing by remember { mutableStateOf<IssueEditor?>(null) }
    var addingLabel by remember { mutableStateOf(false) }
    val focus = remember { FocusRequester() }
    val scope = rememberCoroutineScope()
    fun edit(details: ZapperIssueDetails, label: String) {
        if (details == issue.details) return
        scope.launch { store.perform(ZapperAction.EditIssue(issue.id, details), zapper, label) }
    }
    val question = issue.activity.lastOrNull { it.kind == "question" && it.text.isNotBlank() }
    Column(Modifier.fillMaxSize()) {
        LazyColumn(
            Modifier.weight(1f).fillMaxWidth(),
            contentPadding = PaddingValues(start = 20.dp, end = 20.dp, top = 8.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(22.dp),
        ) {
            item("header") {
                IssueHeader(workspace, zapper, issue, push, onEdit = { editing = it }, onAddLabel = { addingLabel = true }) { details ->
                    edit(details, "Label")
                }
            }
            if (issue.details.status == ZapperIssueStatus.NeedsYou && question != null)
                item("question") {
                    Column(
                        Modifier.fillMaxWidth()
                            .clip(RoundedCornerShape(14.dp))
                            .background(ZapperTint.attention.copy(alpha = .09f))
                            .border(.5.dp, ZapperTint.attention.copy(alpha = .25f), RoundedCornerShape(14.dp))
                            .padding(14.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            ZapperAvatarView(zapper, 18.dp)
                            Text("${zapper.config.name} is asking", fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
                            Text(CompactTime.label(question.createdAt), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        SelectionContainer { Text(question.text, fontSize = 15.sp) }
                        TextButton(onClick = { runCatching { focus.requestFocus() } }, contentPadding = PaddingValues(0.dp)) {
                            Text("Answer", fontWeight = FontWeight.SemiBold)
                        }
                    }
                }
            val description = issue.details.description.trim()
            val done = issue.details.doneCriteria.trim()
            val outOfScope = issue.details.outOfScope.trim()
            if (description.isNotEmpty() || done.isNotEmpty() || outOfScope.isNotEmpty())
                item("text") {
                    Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
                        if (description.isNotEmpty()) Markdown(description)
                        if (done.isNotEmpty()) Labelled("Done when", done)
                        if (outOfScope.isNotEmpty()) Labelled("Out of scope", outOfScope)
                    }
                }
            if (issue.threads.isNotEmpty()) item("threads") { LinkedThreads(store, zapper, issue) }
            val related = listOfNotNull(issue.details.parent) + issue.details.relations
            if (related.isNotEmpty()) item("relations") { Relations(zapper, issue, related, push) }
            if (issue.pullRequests.isNotEmpty()) item("pulls") { LinkedPullRequests(workspace, issue) }
            if (issue.activity.isNotEmpty())
                item("activity") {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        IssueSubheader("Activity", issue.activity.size)
                        issue.activity.forEach { entry -> ActivityRow(entry, actorName(store, entry, zapper), zapper) }
                    }
                }
        }
        IssueComposer(store, zapper, issue, question, focus)
    }
    when (editing) {
        IssueEditor.Status ->
            ChoiceSheet(
                "Status",
                IssueBoard.choosableStatuses(issue.details.status).map { ChoiceOption(it, it.label, icon = { IssueStatusIcon(it) }) },
                selected = { it == issue.details.status },
                onDismiss = { editing = null },
            ) {
                edit(IssueBoard.movingTo(issue.details, it), "Status")
            }
        IssueEditor.Priority ->
            ChoiceSheet(
                "Priority",
                ZapperIssuePriority.entries.map { ChoiceOption(it, it.label, icon = { IssuePriorityIcon(it) }) },
                selected = { it == issue.details.priority },
                onDismiss = { editing = null },
            ) {
                edit(issue.details.copy(priority = it), "Priority")
            }
        IssueEditor.Owner -> {
            val name = workspace.account.displayName
            val options =
                buildList<ChoiceOption<ZapperIssueOwner?>> {
                    add(ChoiceOption(null, "No owner", icon = { IssueOwnerMark(null, null, workspace, 20.dp) }))
                    add(
                        ChoiceOption(
                            ZapperIssueOwner.User,
                            name ?: "You",
                            if (name == null) null else "You",
                            icon = { AccountAvatar(workspace, 20.dp) },
                        )
                    )
                    add(ChoiceOption(ZapperIssueOwner.Zapper, zapper.config.name, "Zapper", icon = { ZapperAvatarView(zapper, 20.dp) }))
                    (issue.details.currentOwner as? ZapperIssueOwner.Thread)?.let { thread ->
                        add(
                            ChoiceOption(
                                thread,
                                store.title(thread.chatId, zapper.workers.firstOrNull { it.chatId == thread.chatId }?.objective ?: "Thread"),
                                "Thread",
                                icon = { ZapperAvatarView(zapper, 20.dp) },
                            )
                        )
                    }
                }
            ChoiceSheet(
                "Owner",
                options,
                selected = { it == issue.details.currentOwner },
                onDismiss = { editing = null },
            ) {
                edit(IssueBoard.owner(issue.details, it), "Owner")
            }
        }
        null -> {}
    }
    if (addingLabel) {
        var label by remember { mutableStateOf("") }
        AlertDialog(
            onDismissRequest = { addingLabel = false },
            title = { Text("Add label") },
            text = { OutlinedTextField(label, { label = it }, singleLine = true, placeholder = { Text("Label") }) },
            confirmButton = {
                TextButton(onClick = {
                    addingLabel = false
                    val trimmed = label.trim()
                    if (trimmed.isNotEmpty() && trimmed !in issue.details.labels)
                        edit(issue.details.copy(labels = issue.details.labels + trimmed), "Label")
                }) {
                    Text("Add")
                }
            },
            dismissButton = { TextButton(onClick = { addingLabel = false }) { Text("Cancel") } },
        )
    }
    ZapperFailureAlert(store, zapper.id, "Couldn’t update ${issue.code}")
}

@Composable
private fun IssueHeader(
    workspace: WorkspaceViewModel,
    zapper: Zapper,
    issue: ZapperIssue,
    push: (ZapperRoute) -> Unit,
    onEdit: (IssueEditor) -> Unit,
    onAddLabel: () -> Unit,
    save: (ZapperIssueDetails) -> Unit,
) {
    val store = workspace.zappers
    val enabled = store.busy[zapper.id] == null
    var addMenu by remember { mutableStateOf(false) }
    Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            SelectionContainer { Text(issue.details.title, fontSize = 22.sp, fontWeight = FontWeight.SemiBold) }
            val age = CompactTime.label(issue.createdAt)
            Text(
                if (age == "now") "Created just now" else "Created $age ago",
                fontSize = 15.sp,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        FlowRow(
            Modifier.fillMaxWidth()
                .clip(RoundedCornerShape(14.dp))
                .background(MaterialTheme.colorScheme.surfaceContainer)
                .border(.5.dp, MaterialTheme.colorScheme.onSurface.copy(alpha = .06f), RoundedCornerShape(14.dp))
                .padding(8.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            IssueChip(enabled, { onEdit(IssueEditor.Status) }) {
                IssueStatusIcon(issue.details.status, 14.dp)
                Text(zapper.issueStatusLabel(issue))
            }
            IssueChip(enabled, { onEdit(IssueEditor.Priority) }) {
                IssuePriorityIcon(issue.details.priority, 12.dp)
                Text(issue.details.priority.label)
            }
            IssueChip(enabled, { onEdit(IssueEditor.Owner) }) {
                IssueOwnerMark(issue.details.currentOwner, zapper, workspace, 16.dp)
                Text("Owner", color = MaterialTheme.colorScheme.onSurfaceVariant)
                Text(ownerLabel(workspace, issue.details.currentOwner, zapper))
            }
            IssueChip(true, { push(ZapperRoute.Overview(zapper.id)) }) {
                ZapperAvatarView(zapper, 16.dp)
                Text(zapper.config.name)
            }
            issue.details.dueDate?.let { due ->
                IssueChip(true, null) {
                    Icon(Icons.Outlined.CalendarToday, null, Modifier.size(12.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                    Text(due)
                }
            }
            issue.details.labels.forEach { label ->
                var labelMenu by remember { mutableStateOf(false) }
                Box {
                    IssueChip(enabled, { labelMenu = true }) {
                        Box(Modifier.size(7.dp).clip(CircleShape).background(MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f)))
                        Text(label)
                    }
                    ZuseMenu(labelMenu, { labelMenu = false }, alignEnd = false) {
                        MenuItem("Remove label", Icons.Outlined.RemoveCircleOutline, destructive = true) {
                            save(issue.details.copy(labels = issue.details.labels - label))
                        }
                    }
                }
            }
            Box {
                Box(
                    Modifier.size(30.dp)
                        .clip(CircleShape)
                        .background(MaterialTheme.colorScheme.onSurface.copy(alpha = .06f))
                        .clickable(enabled = enabled) { addMenu = true }
                        .semantics { contentDescription = "Add to issue" },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.Outlined.Add, null, Modifier.size(15.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                ZuseMenu(addMenu, { addMenu = false }, alignEnd = false) {
                    MenuItem("Status", Icons.Outlined.Adjust) { onEdit(IssueEditor.Status) }
                    MenuItem("Priority", Icons.Outlined.BarChart) { onEdit(IssueEditor.Priority) }
                    MenuItem("Owner", Icons.Outlined.Person) { onEdit(IssueEditor.Owner) }
                    MenuItem("Label", Icons.Outlined.Sell) { onAddLabel() }
                }
            }
        }
    }
}

@Composable
private fun IssueChip(enabled: Boolean, onClick: (() -> Unit)?, content: @Composable RowScope.() -> Unit) {
    val shape = RoundedCornerShape(8.dp)
    Row(
        Modifier.clip(shape)
            .background(MaterialTheme.colorScheme.onSurface.copy(alpha = .05f))
            .then(if (onClick != null) Modifier.clickable(enabled = enabled, onClick = onClick) else Modifier)
            .heightIn(min = 30.dp)
            .padding(horizontal = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        ProvideTextStyle(MaterialTheme.typography.bodyMedium.copy(fontSize = 14.sp)) { content() }
    }
}

@Composable
private fun Labelled(title: String, text: String) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(title, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Markdown(text)
    }
}

@Composable
private fun IssueSubheader(title: String, count: Int, collapsed: Boolean? = null, toggle: () -> Unit = {}) {
    Row(
        Modifier.fillMaxWidth().then(if (collapsed != null) Modifier.clickable(onClick = toggle) else Modifier).heightIn(min = 30.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        Text(title, fontSize = 14.sp, fontWeight = FontWeight.Medium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        if (collapsed != null)
            Icon(
                if (collapsed) Icons.Outlined.ChevronRight else Icons.Outlined.ExpandMore,
                null,
                Modifier.size(13.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f),
            )
        Spacer(Modifier.weight(1f))
        Text("$count", fontSize = 14.sp, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
    }
}

@Composable
private fun LinkedThreads(store: ZapperStore, zapper: Zapper, issue: ZapperIssue) {
    val beside = LocalZapperBesideChat.current
    var collapsed by rememberSaveable { mutableStateOf(false) }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        IssueSubheader("Threads", issue.threads.size, collapsed) { collapsed = !collapsed }
        if (!collapsed)
            issue.threads.forEach { chat ->
                val worker = zapper.workers.firstOrNull { it.chatId == chat }
                val title = store.title(chat, worker?.objective ?: "Thread")
                Row(
                    Modifier.fillMaxWidth()
                        .clickable(enabled = worker?.queued != true) { store.openChat(chat, title, stack = beside) }
                        .heightIn(min = 40.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    ZapperAvatarView(zapper, 18.dp)
                    Text(title, Modifier.weight(1f, fill = false), fontSize = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    when (worker?.let(store::rank)) {
                        ZapperThreadRank.Working -> Box(Modifier.size(7.dp).clip(CircleShape).background(ZapperTint.working))
                        ZapperThreadRank.NeedsYou -> Box(Modifier.size(7.dp).clip(CircleShape).background(ZapperTint.attention))
                        ZapperThreadRank.Queued -> Text("Queued", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        ZapperThreadRank.Idle -> {}
                        null -> Text("Finished", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    Spacer(Modifier.weight(1f))
                    Icon(Icons.Outlined.ChevronRight, null, Modifier.size(15.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
                }
            }
    }
}

@Composable
private fun Relations(zapper: Zapper, issue: ZapperIssue, related: List<String>, push: (ZapperRoute) -> Unit) {
    var collapsed by rememberSaveable { mutableStateOf(false) }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        IssueSubheader("Relations", related.size, collapsed) { collapsed = !collapsed }
        if (!collapsed)
            related.forEach { id ->
                val other = zapper.issues.firstOrNull { it.id == id }
                Row(
                    Modifier.fillMaxWidth()
                        .clickable(enabled = other != null) { push(ZapperRoute.Issue(zapper.id, id)) }
                        .heightIn(min = 36.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    IssueStatusIcon(other?.details?.status ?: ZapperIssueStatus.Backlog, 14.dp)
                    Text(if (id == issue.details.parent) "Parent" else "Related", fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    Text(other?.code ?: id, fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    Text(other?.details?.title.orEmpty(), Modifier.weight(1f), fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
    }
}

/** `owner/repo#12` for a pull request URL. */
private fun pullLabel(url: String): String {
    val parts = url.split("/").filter { it.isNotEmpty() }
    if (parts.size < 5) return url
    return "${parts[parts.size - 3]}#${parts.last()}"
}

@Composable
private fun LinkedPullRequests(workspace: WorkspaceViewModel, issue: ZapperIssue) {
    val opener = LocalPullRequestOpener.current
    val uri = androidx.compose.ui.platform.LocalUriHandler.current
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        IssueSubheader("Pull requests", issue.pullRequests.size)
        issue.pullRequests.filter { it.url.startsWith("https://") }.forEach { pull ->
            val link = PullRequestLink.parse(pull.url)
            val known = workspace.pullRequests.known[pull.url]
            Row(
                Modifier.fillMaxWidth()
                    .clickable {
                        if (link != null && opener != null && workspace.pullRequests.available) opener(link)
                        else runCatching { uri.openUri(pull.url) }
                    }
                    .heightIn(min = 40.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Box(Modifier.width(18.dp), contentAlignment = Alignment.Center) {
                    PullRequestGlyph(known?.state ?: PullRequestState.Open, known?.isDraft ?: false, 14.dp)
                }
                Text(
                    pull.title.ifEmpty { pullLabel(pull.url) },
                    Modifier.weight(1f, fill = false),
                    fontSize = 16.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(pullLabel(pull.url), Modifier.weight(1f), fontSize = 14.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Icon(Icons.Outlined.ChevronRight, null, Modifier.size(15.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
            }
        }
    }
}

@Composable
private fun ActivityRow(entry: ZapperIssueActivity, actor: String, zapper: Zapper) {
    val conversation = entry.kind == "comment" || entry.kind == "question"
    if (conversation) {
        Column(
            Modifier.padding(start = if (entry.replyTo == null) 0.dp else 18.dp)
                .padding(vertical = 2.dp)
                .fillMaxWidth()
                .clip(RoundedCornerShape(12.dp))
                .background(MaterialTheme.colorScheme.surfaceContainer)
                .border(.5.dp, MaterialTheme.colorScheme.onSurface.copy(alpha = .06f), RoundedCornerShape(12.dp))
                .padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                if (actor == "You")
                    Icon(Icons.Outlined.AccountCircle, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                else ZapperAvatarView(zapper, 16.dp)
                Text(actor, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(CompactTime.label(entry.createdAt), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                if (entry.kind == "question") Text("Question", fontSize = 12.sp, fontWeight = FontWeight.Medium, color = ZapperTint.attention)
            }
            SelectionContainer { Text(entry.text, fontSize = 15.sp) }
        }
    } else {
        val first = entry.text.lines().firstOrNull().orEmpty()
        val summary = first.replaceFirstChar { it.lowercase() }
        val icon =
            when (entry.kind) {
                "workerReport" -> Icons.Outlined.Chat
                "thread" -> Icons.Outlined.Forum
                "pullRequest" -> Icons.Outlined.CallMerge
                "closed" -> Icons.Outlined.Verified
                "created" -> Icons.Outlined.Add
                else -> Icons.Outlined.Edit
            }
        Row(Modifier.padding(vertical = 5.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Icon(icon, null, Modifier.padding(top = 2.dp).size(14.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            val secondary = MaterialTheme.colorScheme.onSurfaceVariant
            Text(
                buildAnnotatedString {
                    append(actor)
                    withStyle(SpanStyle(color = secondary)) { append(" $summary") }
                },
                Modifier.weight(1f),
                fontSize = 14.sp,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            Text(CompactTime.label(entry.createdAt), fontSize = 13.sp, color = secondary)
        }
    }
}

@Composable
private fun IssueComposer(
    store: ZapperStore,
    zapper: Zapper,
    issue: ZapperIssue,
    question: ZapperIssueActivity?,
    focus: FocusRequester,
) {
    var reply by rememberSaveable(issue.id) { mutableStateOf("") }
    var sending by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val waiting = issue.details.status == ZapperIssueStatus.NeedsYou
    val canSend = reply.isNotBlank() && !sending
    val focusManager = androidx.compose.ui.platform.LocalFocusManager.current
    Surface(
        Modifier.fillMaxWidth().imePadding().padding(horizontal = 12.dp, vertical = 6.dp),
        shape = RoundedCornerShape(24.dp),
        color = MaterialTheme.colorScheme.surfaceContainer,
        border = BorderStroke(.5.dp, MaterialTheme.colorScheme.outlineVariant),
    ) {
        Row(Modifier.heightIn(min = 48.dp).padding(end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.weight(1f).padding(start = 16.dp, top = 12.dp, bottom = 12.dp)) {
                if (reply.isEmpty())
                    Text(
                        if (waiting) "Answer ${zapper.config.name}…" else "Leave a comment",
                        fontSize = 17.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                BasicTextField(
                    reply,
                    { reply = it },
                    Modifier.fillMaxWidth().focusRequester(focus),
                    textStyle = MaterialTheme.typography.bodyLarge.copy(fontSize = 17.sp, color = MaterialTheme.colorScheme.onSurface),
                    cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                    maxLines = 5,
                    keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
                )
            }
            if (canSend || sending)
                FilledIconButton(
                    onClick = {
                        val text = reply.trim()
                        // Answering the question threads the reply under it and hands the issue back.
                        val replyTo = if (waiting) question?.id else null
                        sending = true
                        scope.launch {
                            val sent =
                                store.perform(
                                    ZapperAction.CommentIssue(issue.id, text, replyTo),
                                    zapper,
                                    if (replyTo == null) "Comment" else "Answer",
                                )
                            sending = false
                            if (sent) {
                                reply = ""
                                focusManager.clearFocus()
                            }
                        }
                    },
                    enabled = canSend,
                    modifier = Modifier.size(40.dp).semantics { contentDescription = if (waiting) "Send answer" else "Send comment" },
                ) {
                    if (sending) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onPrimary)
                    else Icon(Icons.Outlined.ArrowUpward, null, Modifier.size(18.dp))
                }
        }
    }
}

private fun ownerLabel(workspace: WorkspaceViewModel, owner: ZapperIssueOwner?, zapper: Zapper): String =
    when (owner) {
        ZapperIssueOwner.Zapper -> zapper.config.name
        ZapperIssueOwner.User -> workspace.account.displayName ?: "You"
        is ZapperIssueOwner.Thread ->
            workspace.zappers.title(owner.chatId, zapper.workers.firstOrNull { it.chatId == owner.chatId }?.objective ?: "Thread")
        null -> "None"
    }

private fun actorName(store: ZapperStore, entry: ZapperIssueActivity, zapper: Zapper): String {
    val actor = entry.actor ?: return "You"
    if (actor == zapper.coordinatorChatId || actor in zapper.previousCoordinatorChats || actor == zapper.id) return zapper.config.name
    zapper.workers.firstOrNull { it.chatId == actor }?.let { return store.title(actor, it.objective) }
    return if (ZapperMembership.isThreadID(actor)) store.title(actor, "Thread") else zapper.config.name
}
