@file:OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)

package sh.zuse.android

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import sh.zuse.core.*

/** Pages pushed for Interns. Each carries its Intern, so any stack can show them. */
sealed interface InternRoute {
    data class Overview(val intern: String) : InternRoute

    data class Issue(val intern: String, val issue: String) : InternRoute

    data class Document(val intern: String, val path: String) : InternRoute

    /** Every Intern's issues in one list. */
    data object Issues : InternRoute

    /** A saveable form. */
    val key: String
        get() =
            when (this) {
                is Overview -> "overview\n$intern"
                is Issue -> "issue\n$intern\n$issue"
                is Document -> "document\n$intern\n$path"
                Issues -> "issues"
            }

    companion object {
        fun parse(key: String): InternRoute? {
            val parts = key.split("\n")
            return when (parts.firstOrNull()) {
                "overview" -> parts.getOrNull(1)?.let(::Overview)
                "issue" -> if (parts.size == 3) Issue(parts[1], parts[2]) else null
                "document" -> if (parts.size == 3) Document(parts[1], parts[2]) else null
                "issues" -> Issues
                else -> null
            }
        }
    }
}

/**
 * Whether Intern pages here sit beside the Intern's conversation (its panes, or the wide layout's
 * overview inspector). Threads opened from them go on the Intern's own stack, so Back returns to it.
 */
internal val LocalInternBesideChat = staticCompositionLocalOf { false }

/** A stack of Intern pages over a root page, with the system back gesture popping it. */
@Composable
internal fun InternStack(
    workspace: WorkspaceViewModel,
    onDepth: (Int) -> Unit = {},
    root: @Composable (push: (InternRoute) -> Unit) -> Unit,
) {
    var stack by rememberSaveable { mutableStateOf(listOf<String>()) }
    LaunchedEffect(stack.size) { onDepth(stack.size) }
    BackHandler(enabled = stack.isNotEmpty()) { stack = stack.dropLast(1) }
    val push: (InternRoute) -> Unit = { route -> if (stack.lastOrNull() != route.key) stack = stack + route.key }
    val pop: () -> Unit = { stack = stack.dropLast(1) }
    // Pull requests linked from issues open over the app.
    val openPullRequest: (PullRequestLink) -> Unit = { link -> workspace.pullRequests.linked = link }
    CompositionLocalProvider(LocalPullRequestOpener provides openPullRequest) {
        val top = stack.lastOrNull()?.let(InternRoute::parse)
        if (top == null) root(push)
        else key(top.key) { InternPage(workspace, top, push, onBack = pop, close = { stack = emptyList() }) }
    }
}

/** The page for one Intern route, in whichever stack pushed it. */
@Composable
internal fun InternPage(
    workspace: WorkspaceViewModel,
    route: InternRoute,
    push: (InternRoute) -> Unit,
    onBack: (() -> Unit)?,
    close: () -> Unit,
    embedded: Boolean = false,
) {
    when (route) {
        is InternRoute.Overview -> InternDetailScreen(workspace, route.intern, push, onBack, close, embedded)
        is InternRoute.Issue -> InternIssueScreen(workspace, route.intern, route.issue, push, onBack)
        is InternRoute.Document -> InternDocumentScreen(workspace.interns, route.intern, route.path, onBack, embedded)
        InternRoute.Issues -> IssuesScreen(workspace, push, onBack)
    }
}

/** The Interns tab: one row per Intern, like a message list. Opening one opens its conversation. */
@Composable
internal fun InternsTab(
    workspace: WorkspaceViewModel,
    onPair: () -> Unit,
    onDepth: (Int) -> Unit = {},
    /** Full-width tablet list: each Intern's threads fold under it. */
    outline: Boolean = false,
) {
    InternStack(workspace, onDepth) { push -> InternsListScreen(workspace, onPair, push, outline) }
}

private enum class InternFilter(val label: String) {
    Active("Active"),
    Archived("Archived"),
    All("All Interns"),
}

@Composable
private fun InternsListScreen(
    workspace: WorkspaceViewModel,
    onPair: () -> Unit,
    push: (InternRoute) -> Unit,
    outline: Boolean = false,
) {
    var expanded by rememberSaveable { mutableStateOf(listOf<String>()) }
    val store = workspace.interns
    var filter by rememberSaveable { mutableStateOf(InternFilter.Active) }
    var menu by remember { mutableStateOf(false) }
    /** The open New Intern sheet, with the idea it starts from when one was picked. */
    var creating by remember { mutableStateOf<InternStarter?>(null) }
    var showsCreate by remember { mutableStateOf(false) }
    var refreshing by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val visible =
        store.interns.filter {
            when (filter) {
                InternFilter.Active -> it.status != InternStatus.Archived
                InternFilter.Archived -> it.status == InternStatus.Archived
                InternFilter.All -> true
            }
        }
    val canCreate = store.available && store.connected
    Column(Modifier.fillMaxSize()) {
        NativeNavigationHeader(
            "Interns",
            actions = {
                Row {
                    SmallIcon(Icons.Outlined.Add, "New Intern", {
                        creating = null
                        showsCreate = true
                    }, enabled = canCreate)
                    Box {
                        SmallIcon(Icons.Outlined.MoreHoriz, "Show", { menu = true })
                        ZuseMenu(menu, { menu = false }) {
                            MenuItem("Active", Icons.Outlined.Bolt, selected = filter == InternFilter.Active) {
                                filter = InternFilter.Active
                            }
                            MenuItem("Archived", Icons.Outlined.Archive, selected = filter == InternFilter.Archived) {
                                filter = InternFilter.Archived
                            }
                            MenuItem("All Interns", Icons.Outlined.Inbox, selected = filter == InternFilter.All) {
                                filter = InternFilter.All
                            }
                        }
                    }
                }
            },
        )
        PullToRefreshBox(
            refreshing,
            {
                scope.launch {
                    refreshing = true
                    try {
                        workspace.refreshHome()
                    } finally {
                        refreshing = false
                    }
                }
            },
            Modifier.weight(1f),
        ) {
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 24.dp)) {
                if (filter != InternFilter.Active)
                    item("filter") {
                        Row(Modifier.padding(horizontal = 16.dp, vertical = 4.dp)) {
                            NativeFilterChip(filter.label, "Show active Interns again") { filter = InternFilter.Active }
                        }
                    }
                if (outline)
                    items(InternOutline.rows(visible, expanded.toSet(), store::rank), key = { it.key }) { row ->
                        Box(Modifier.padding(horizontal = 20.dp)) {
                            when (row) {
                                is InternOutlineRow.Head ->
                                    InternOutlineHead(
                                        workspace,
                                        row,
                                        toggle = {
                                            val id = row.intern.id
                                            expanded = if (id in expanded) expanded - id else expanded + id
                                        },
                                        onLongClick = { push(InternRoute.Overview(row.intern.id)) },
                                    )
                                is InternOutlineRow.Thread ->
                                    InternOutlineThread(workspace, row) { push(InternRoute.Overview(row.intern.id)) }
                            }
                        }
                    }
                else
                    items(visible, key = { it.id }) { intern ->
                        InternListRow(workspace, intern, push)
                    }
                if (visible.isEmpty())
                    item("empty") {
                        InternsEmptyState(workspace, filter, onPair) { idea ->
                            creating = idea
                            showsCreate = true
                        }
                    }
            }
        }
    }
    if (showsCreate)
        NewInternSheet(workspace, creating, onDismiss = { showsCreate = false }) { id ->
            showsCreate = false
            store.intern(id)?.let(store::openConversation) ?: push(InternRoute.Overview(id))
        }
}

@Composable
private fun InternListRow(workspace: WorkspaceViewModel, intern: Intern, push: (InternRoute) -> Unit) {
    val store = workspace.interns
    val coordinator = store.chats[intern.coordinatorChatId]
    var menu by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val detail = internRowDetail(intern, coordinator?.lastMessagePreview, store.workingCount(intern))
    val needs = intern.needsYouCount
    Box {
        Row(
            Modifier.fillMaxWidth()
                .combinedClickable(onClick = { store.openConversation(intern) }, onLongClick = { menu = true })
                .padding(horizontal = 16.dp, vertical = 8.dp)
                .semantics(mergeDescendants = true) {
                    contentDescription =
                        listOfNotNull(
                                intern.config.name,
                                detail,
                                if (needs == 1) "1 thing waiting for you" else if (needs > 1) "$needs things waiting for you" else null,
                            )
                            .joinToString(", ")
                },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            InternTile(intern, 40.dp)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        intern.config.name,
                        Modifier.weight(1f),
                        fontSize = 17.sp,
                        fontWeight = FontWeight.Medium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    coordinator?.lastMessageAt?.let {
                        Text(CompactTime.label(it), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(
                        detail,
                        Modifier.weight(1f),
                        fontSize = 15.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (store.busy[intern.id] != null) CircularProgressIndicator(Modifier.size(12.dp), strokeWidth = 1.5.dp)
                    else if (needs > 0) InternNeedsYouBadge(needs)
                }
            }
        }
        ZuseMenu(menu, { menu = false }) {
            MenuItem("Overview", Icons.Outlined.Bolt) { push(InternRoute.Overview(intern.id)) }
            when (intern.status) {
                InternStatus.Active,
                InternStatus.Paused -> {
                    val pausing = intern.status == InternStatus.Active
                    MenuItem(if (pausing) "Pause" else "Resume", if (pausing) Icons.Outlined.Pause else Icons.Outlined.PlayArrow) {
                        scope.launch {
                            store.perform(
                                InternAction.SetStatus(if (pausing) InternStatus.Paused else InternStatus.Active),
                                intern,
                                if (pausing) "Pause" else "Resume",
                            )
                        }
                    }
                }
                InternStatus.Archived ->
                    MenuItem("Restore", Icons.Outlined.Restore) {
                        scope.launch { store.perform(InternAction.SetStatus(InternStatus.Active), intern, "Resume") }
                    }
                else -> {}
            }
        }
    }
    InternFailureAlert(store, intern.id, "Couldn’t update ${intern.config.name}")
}

/** Paused or archived first, then the latest message, then what is running. */
internal fun internRowDetail(intern: Intern, preview: String?, working: Int): String {
    if (intern.status != InternStatus.Active) return intern.status.label
    val text = preview?.lines()?.joinToString(" ")?.trim()
    if (!text.isNullOrEmpty()) return text
    if (working > 0) return if (working == 1) "1 thread working" else "$working threads working"
    return intern.config.purpose.ifEmpty { "No messages yet" }
}

@Composable
private fun InternsEmptyState(
    workspace: WorkspaceViewModel,
    filter: InternFilter,
    onPair: () -> Unit,
    create: (InternStarter?) -> Unit,
) {
    val store = workspace.interns
    when {
        filter == InternFilter.Archived ->
            NativeEmptyState(Icons.Outlined.Archive, "No archived Interns", "Interns you archive show up here, ready to resume.")
        store.available && !store.loaded -> PullRequestLoadingRows(4)
        workspace.connected && !store.available ->
            NativeEmptyState(
                Icons.Outlined.Download,
                "Update Zuse to use Interns",
                "${workspace.sourceLabel} runs a version of Zuse without Interns.",
            )
        store.interns.isEmpty() && store.available -> InternFirstRun(create)
        store.available ->
            NativeEmptyState(Icons.Outlined.Bolt, "No active Interns", "Paused and archived Interns are under All Interns.")
        workspace.source != null && workspace.source !is Source.Cloud ->
            NativeEmptyState(
                Icons.Outlined.Computer,
                "Interns run on your computer",
                "Reconnect to ${workspace.sourceLabel} to see its Interns and start new ones.",
            )
        workspace.source is Source.Cloud ->
            NativeEmptyState(Icons.Outlined.Computer, "Interns run on your computer", "Open one of your computers to see its Interns.")
        else ->
            NativeEmptyState(
                Icons.Outlined.Computer,
                "Interns run on your computer",
                "Connect your computer to see its Interns and start new ones.",
            ) {
                Button(onClick = onPair, modifier = Modifier.padding(top = 10.dp)) {
                    Icon(Icons.Outlined.Add, null, Modifier.size(18.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Add computer")
                }
            }
    }
}

/** The tab with nothing in it yet: what an Intern is, one clear way to make one, and three ideas. */
@Composable
private fun InternFirstRun(create: (InternStarter?) -> Unit) {
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 20.dp).padding(top = 36.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        InternTrio(72.dp)
        Spacer(Modifier.height(22.dp))
        Text("Meet your first Intern", fontSize = 22.sp, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
        Text(
            "An Intern looks after one goal for you. It plans the work, starts threads and asks when it needs you.",
            Modifier.widthIn(max = 320.dp).padding(top = 8.dp),
            fontSize = 15.sp,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        Button(
            onClick = { create(null) },
            modifier = Modifier.padding(top = 22.dp).widthIn(min = 220.dp, max = 280.dp).heightIn(min = 48.dp),
        ) {
            Icon(Icons.Outlined.Add, null, Modifier.size(18.dp))
            Spacer(Modifier.width(6.dp))
            Text("Create an Intern", fontWeight = FontWeight.SemiBold)
        }
        Column(Modifier.widthIn(max = 420.dp).padding(top = 36.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                "Or start from an idea",
                Modifier.padding(start = 4.dp),
                fontSize = 13.sp,
                fontWeight = FontWeight.Medium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Surface(
                shape = RoundedCornerShape(16.dp),
                color = MaterialTheme.colorScheme.surfaceContainer,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = .5f)),
            ) {
                Column {
                    InternStarter.all.forEachIndexed { index, starter ->
                        if (index > 0) InternDivider(58.dp)
                        Row(
                            Modifier.fillMaxWidth()
                                .clickable { create(starter) }
                                .heightIn(min = 60.dp)
                                .padding(horizontal = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            InternFace(starter.avatar, 34.dp)
                            Column(Modifier.weight(1f)) {
                                Text(starter.name, fontSize = 16.sp, fontWeight = FontWeight.Medium)
                                Text(
                                    starter.purpose,
                                    fontSize = 13.sp,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            Icon(
                                Icons.Outlined.ChevronRight,
                                null,
                                Modifier.size(16.dp),
                                tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f),
                            )
                        }
                    }
                }
            }
        }
    }
}

/** Name an Intern, pick its project and model, and give it a face. */
@Composable
internal fun NewInternSheet(
    workspace: WorkspaceViewModel,
    starter: InternStarter?,
    onDismiss: () -> Unit,
    created: (String) -> Unit,
) {
    val store = workspace.interns
    val projects = workspace.projects.filter { it.id != CanonicalWorkspace.PROJECTLESS }
    var draft by remember {
        mutableStateOf(
            InternDraft().let { draft ->
                if (starter == null) draft
                else draft.copy(name = starter.name, purpose = starter.purpose, avatar = starter.avatar)
            }
        )
    }
    var creating by remember { mutableStateOf(false) }
    var failure by remember { mutableStateOf<String?>(null) }
    var projectMenu by remember { mutableStateOf(false) }
    var modelMenu by remember { mutableStateOf(false) }
    val catalog = workspace.catalog
    val scope = rememberCoroutineScope()
    val focus = remember { FocusRequester() }
    LaunchedEffect(projects.map { it.id }) {
        if (draft.projectID == null)
            draft =
                draft.copy(
                    projectID =
                        (projects.firstOrNull { it.id == workspace.selectedProject?.id } ?: projects.firstOrNull())?.id
                )
    }
    LaunchedEffect(catalog.size) {
        if (draft.harness == null) {
            val preferred = catalog.firstOrNull { "claude" in it.id.lowercase() } ?: catalog.firstOrNull()
            draft = draft.copy(harness = preferred?.id, model = preferred?.defaultModel)
        }
    }
    LaunchedEffect(Unit) { if (draft.name.isEmpty()) runCatching { focus.requestFocus() } }
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true, confirmValueChange = { !creating })
    ModalBottomSheet(onDismissRequest = { if (!creating) onDismiss() }, sheetState = sheet) {
        Row(Modifier.padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            TextButton(onClick = onDismiss, enabled = !creating) { Text("Cancel") }
            Text("New Intern", Modifier.weight(1f), fontSize = 17.sp, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
            TextButton(
                onClick = {
                    failure = null
                    creating = true
                    scope.launch {
                        try {
                            created(store.create(draft))
                        } catch (cancelled: kotlinx.coroutines.CancellationException) {
                            throw cancelled
                        } catch (error: Exception) {
                            failure = error.message ?: "Couldn’t create the Intern."
                        } finally {
                            creating = false
                        }
                    }
                },
                enabled = draft.isValid && !creating,
            ) {
                if (creating) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                else Text("Create", fontWeight = FontWeight.SemiBold)
            }
        }
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).imePadding().padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(18.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            InternFace(draft.avatar, 92.dp)
            InternLookPicker(draft.avatar) { draft = draft.copy(avatar = it) }
            Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                OutlinedTextField(
                    draft.name,
                    { draft = draft.copy(name = it) },
                    Modifier.fillMaxWidth().focusRequester(focus),
                    label = { Text("Name") },
                    placeholder = { Text("Name it, like Release lead") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Words),
                )
                OutlinedTextField(
                    draft.purpose,
                    { draft = draft.copy(purpose = it) },
                    Modifier.fillMaxWidth(),
                    label = { Text("What it looks after") },
                    placeholder = { Text("Keep main green and ship a release every Friday") },
                    minLines = 3,
                    maxLines = 6,
                    supportingText = { Text("Optional. Becomes its instructions; you can change them later from its Drive.") },
                    keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
                )
            }
            InternGroup(title = "Where it works", footer = "The Intern and its threads work in this project’s repository.") {
                Box {
                    FormRow(Icons.Outlined.Folder, "Project", projects.firstOrNull { it.id == draft.projectID }?.name ?: "Choose") {
                        projectMenu = true
                    }
                    ZuseMenu(projectMenu, { projectMenu = false }) {
                        projects.forEach { project ->
                            MenuItem(project.name, Icons.Outlined.Folder, selected = project.id == draft.projectID) {
                                draft = draft.copy(projectID = project.id)
                            }
                        }
                    }
                }
                InternDivider(50.dp)
                FormRow(Icons.Outlined.Computer, "Runs on", workspace.sourceLabel, null)
                InternDivider(50.dp)
                Box {
                    val provider = catalog.firstOrNull { it.id == draft.harness }
                    val model = provider?.models?.firstOrNull { it.id == draft.model }
                    FormRow(
                        Icons.Outlined.AutoAwesome,
                        "Model",
                        when {
                            catalog.isEmpty() -> if (workspace.connected) "Loading…" else "Unavailable"
                            model != null -> model.label
                            provider != null -> provider.name
                            else -> "Choose"
                        },
                        if (catalog.isEmpty()) null else ({ modelMenu = true }),
                    )
                    ZuseMenu(modelMenu, { modelMenu = false }) {
                        catalog.forEachIndexed { index, option ->
                            if (index > 0) MenuDivider()
                            MenuLabel(option.name)
                            option.models.forEach { choice ->
                                MenuItem(
                                    choice.label,
                                    selected = option.id == draft.harness && choice.id == draft.model,
                                ) {
                                    draft = draft.copy(harness = option.id, model = choice.id)
                                }
                            }
                        }
                    }
                }
            }
            failure?.let {
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 32.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Icon(Icons.Outlined.WarningAmber, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.error)
                    Text(it, fontSize = 13.sp, color = MaterialTheme.colorScheme.error)
                }
            }
        }
    }
}

@Composable
private fun FormRow(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    title: String,
    value: String,
    onClick: (() -> Unit)?,
) {
    Row(
        Modifier.fillMaxWidth()
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
            .heightIn(min = 48.dp)
            .padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(title, Modifier.padding(start = 14.dp), fontSize = 17.sp)
        Text(
            value,
            Modifier.weight(1f).padding(start = 12.dp),
            fontSize = 15.sp,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.End,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        if (onClick != null)
            Icon(Icons.Outlined.UnfoldMore, null, Modifier.padding(start = 4.dp).size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}
