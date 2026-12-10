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

/** Pages pushed for Zappers. Each carries its Zapper, so any stack can show them. */
sealed interface ZapperRoute {
    data class Overview(val zapper: String) : ZapperRoute

    data class Issue(val zapper: String, val issue: String) : ZapperRoute

    data class Document(val zapper: String, val path: String) : ZapperRoute

    /** Every Zapper's issues in one list. */
    data object Issues : ZapperRoute

    /** A saveable form. */
    val key: String
        get() =
            when (this) {
                is Overview -> "overview\n$zapper"
                is Issue -> "issue\n$zapper\n$issue"
                is Document -> "document\n$zapper\n$path"
                Issues -> "issues"
            }

    companion object {
        fun parse(key: String): ZapperRoute? {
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
 * Whether Zapper pages here sit beside the Zapper's conversation (its panes, or the wide layout's
 * overview inspector). Threads opened from them go on the Zapper's own stack, so Back returns to it.
 */
internal val LocalZapperBesideChat = staticCompositionLocalOf { false }

/** A stack of Zapper pages over a root page, with the system back gesture popping it. */
@Composable
internal fun ZapperStack(
    workspace: WorkspaceViewModel,
    onDepth: (Int) -> Unit = {},
    root: @Composable (push: (ZapperRoute) -> Unit) -> Unit,
) {
    var stack by rememberSaveable { mutableStateOf(listOf<String>()) }
    LaunchedEffect(stack.size) { onDepth(stack.size) }
    BackHandler(enabled = stack.isNotEmpty()) { stack = stack.dropLast(1) }
    val push: (ZapperRoute) -> Unit = { route -> if (stack.lastOrNull() != route.key) stack = stack + route.key }
    val pop: () -> Unit = { stack = stack.dropLast(1) }
    // Pull requests linked from issues open over the app.
    val openPullRequest: (PullRequestLink) -> Unit = { link -> workspace.pullRequests.linked = link }
    CompositionLocalProvider(LocalPullRequestOpener provides openPullRequest) {
        val top = stack.lastOrNull()?.let(ZapperRoute::parse)
        if (top == null) root(push)
        else key(top.key) { ZapperPage(workspace, top, push, onBack = pop, close = { stack = emptyList() }) }
    }
}

/** The page for one Zapper route, in whichever stack pushed it. */
@Composable
internal fun ZapperPage(
    workspace: WorkspaceViewModel,
    route: ZapperRoute,
    push: (ZapperRoute) -> Unit,
    onBack: (() -> Unit)?,
    close: () -> Unit,
    embedded: Boolean = false,
) {
    when (route) {
        is ZapperRoute.Overview -> ZapperDetailScreen(workspace, route.zapper, push, onBack, close, embedded)
        is ZapperRoute.Issue -> ZapperIssueScreen(workspace, route.zapper, route.issue, push, onBack)
        is ZapperRoute.Document -> ZapperDocumentScreen(workspace.zappers, route.zapper, route.path, onBack, embedded)
        ZapperRoute.Issues -> IssuesScreen(workspace, push, onBack)
    }
}

/** The Zappers tab: one row per Zapper, like a message list. Opening one opens its conversation. */
@Composable
internal fun ZappersTab(
    workspace: WorkspaceViewModel,
    onPair: () -> Unit,
    onDepth: (Int) -> Unit = {},
    /** Full-width tablet list: each Zapper's threads fold under it. */
    outline: Boolean = false,
) {
    ZapperStack(workspace, onDepth) { push -> ZappersListScreen(workspace, onPair, push, outline) }
}

private enum class ZapperFilter(val label: String) {
    Active("Active"),
    Archived("Archived"),
    All("All Zappers"),
}

@Composable
private fun ZappersListScreen(
    workspace: WorkspaceViewModel,
    onPair: () -> Unit,
    push: (ZapperRoute) -> Unit,
    outline: Boolean = false,
) {
    var expanded by rememberSaveable { mutableStateOf(listOf<String>()) }
    val store = workspace.zappers
    var filter by rememberSaveable { mutableStateOf(ZapperFilter.Active) }
    var menu by remember { mutableStateOf(false) }
    /** The open New Zapper sheet, with the idea it starts from when one was picked. */
    var creating by remember { mutableStateOf<ZapperStarter?>(null) }
    var showsCreate by remember { mutableStateOf(false) }
    var refreshing by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val visible =
        store.zappers.filter {
            when (filter) {
                ZapperFilter.Active -> it.status != ZapperStatus.Archived
                ZapperFilter.Archived -> it.status == ZapperStatus.Archived
                ZapperFilter.All -> true
            }
        }
    val canCreate = store.available && store.connected
    Column(Modifier.fillMaxSize()) {
        NativeNavigationHeader(
            "Zappers",
            actions = {
                Row {
                    SmallIcon(Icons.Outlined.Add, "New Zapper", {
                        creating = null
                        showsCreate = true
                    }, enabled = canCreate)
                    Box {
                        SmallIcon(Icons.Outlined.MoreHoriz, "Show", { menu = true })
                        ZuseMenu(menu, { menu = false }) {
                            MenuItem("Active", Icons.Outlined.Bolt, selected = filter == ZapperFilter.Active) {
                                filter = ZapperFilter.Active
                            }
                            MenuItem("Archived", Icons.Outlined.Archive, selected = filter == ZapperFilter.Archived) {
                                filter = ZapperFilter.Archived
                            }
                            MenuItem("All Zappers", Icons.Outlined.Inbox, selected = filter == ZapperFilter.All) {
                                filter = ZapperFilter.All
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
                if (filter != ZapperFilter.Active)
                    item("filter") {
                        Row(Modifier.padding(horizontal = 16.dp, vertical = 4.dp)) {
                            NativeFilterChip(filter.label, "Show active Zappers again") { filter = ZapperFilter.Active }
                        }
                    }
                if (outline)
                    items(ZapperOutline.rows(visible, expanded.toSet(), store::rank), key = { it.key }) { row ->
                        Box(Modifier.padding(horizontal = 20.dp)) {
                            when (row) {
                                is ZapperOutlineRow.Head ->
                                    ZapperOutlineHead(
                                        workspace,
                                        row,
                                        toggle = {
                                            val id = row.zapper.id
                                            expanded = if (id in expanded) expanded - id else expanded + id
                                        },
                                        onLongClick = { push(ZapperRoute.Overview(row.zapper.id)) },
                                    )
                                is ZapperOutlineRow.Thread ->
                                    ZapperOutlineThread(workspace, row) { push(ZapperRoute.Overview(row.zapper.id)) }
                            }
                        }
                    }
                else
                    items(visible, key = { it.id }) { zapper ->
                        ZapperListRow(workspace, zapper, push)
                    }
                if (visible.isEmpty())
                    item("empty") {
                        ZappersEmptyState(workspace, filter, onPair) { idea ->
                            creating = idea
                            showsCreate = true
                        }
                    }
            }
        }
    }
    if (showsCreate)
        NewZapperSheet(workspace, creating, onDismiss = { showsCreate = false }) { id ->
            showsCreate = false
            store.zapper(id)?.let(store::openConversation) ?: push(ZapperRoute.Overview(id))
        }
}

@Composable
private fun ZapperListRow(workspace: WorkspaceViewModel, zapper: Zapper, push: (ZapperRoute) -> Unit) {
    val store = workspace.zappers
    val coordinator = store.chats[zapper.coordinatorChatId]
    var menu by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val detail = zapperRowDetail(zapper, coordinator?.lastMessagePreview, store.workingCount(zapper))
    val needs = zapper.needsYouCount
    Box {
        Row(
            Modifier.fillMaxWidth()
                .combinedClickable(onClick = { store.openConversation(zapper) }, onLongClick = { menu = true })
                .padding(horizontal = 16.dp, vertical = 8.dp)
                .semantics(mergeDescendants = true) {
                    contentDescription =
                        listOfNotNull(
                                zapper.config.name,
                                detail,
                                if (needs == 1) "1 thing waiting for you" else if (needs > 1) "$needs things waiting for you" else null,
                            )
                            .joinToString(", ")
                },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            ZapperTile(zapper, 40.dp)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        zapper.config.name,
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
                    if (store.busy[zapper.id] != null) CircularProgressIndicator(Modifier.size(12.dp), strokeWidth = 1.5.dp)
                    else if (needs > 0) ZapperNeedsYouBadge(needs)
                }
            }
        }
        ZuseMenu(menu, { menu = false }) {
            MenuItem("Overview", Icons.Outlined.Bolt) { push(ZapperRoute.Overview(zapper.id)) }
            when (zapper.status) {
                ZapperStatus.Active,
                ZapperStatus.Paused -> {
                    val pausing = zapper.status == ZapperStatus.Active
                    MenuItem(if (pausing) "Pause" else "Resume", if (pausing) Icons.Outlined.Pause else Icons.Outlined.PlayArrow) {
                        scope.launch {
                            store.perform(
                                ZapperAction.SetStatus(if (pausing) ZapperStatus.Paused else ZapperStatus.Active),
                                zapper,
                                if (pausing) "Pause" else "Resume",
                            )
                        }
                    }
                }
                ZapperStatus.Archived ->
                    MenuItem("Restore", Icons.Outlined.Restore) {
                        scope.launch { store.perform(ZapperAction.SetStatus(ZapperStatus.Active), zapper, "Resume") }
                    }
                else -> {}
            }
        }
    }
    ZapperFailureAlert(store, zapper.id, "Couldn’t update ${zapper.config.name}")
}

/** Paused or archived first, then the latest message, then what is running. */
internal fun zapperRowDetail(zapper: Zapper, preview: String?, working: Int): String {
    if (zapper.status != ZapperStatus.Active) return zapper.status.label
    val text = preview?.lines()?.joinToString(" ")?.trim()
    if (!text.isNullOrEmpty()) return text
    if (working > 0) return if (working == 1) "1 thread working" else "$working threads working"
    return zapper.config.purpose.ifEmpty { "No messages yet" }
}

@Composable
private fun ZappersEmptyState(
    workspace: WorkspaceViewModel,
    filter: ZapperFilter,
    onPair: () -> Unit,
    create: (ZapperStarter?) -> Unit,
) {
    val store = workspace.zappers
    when {
        filter == ZapperFilter.Archived ->
            NativeEmptyState(Icons.Outlined.Archive, "No archived Zappers", "Zappers you archive show up here, ready to resume.")
        store.available && !store.loaded -> PullRequestLoadingRows(4)
        workspace.connected && !store.available ->
            NativeEmptyState(
                Icons.Outlined.Download,
                "Update Zuse to use Zappers",
                "${workspace.sourceLabel} runs a version of Zuse without Zappers.",
            )
        store.zappers.isEmpty() && store.available -> ZapperFirstRun(create)
        store.available ->
            NativeEmptyState(Icons.Outlined.Bolt, "No active Zappers", "Paused and archived Zappers are under All Zappers.")
        workspace.source != null && workspace.source !is Source.Cloud ->
            NativeEmptyState(
                Icons.Outlined.Computer,
                "Zappers run on your computer",
                "Reconnect to ${workspace.sourceLabel} to see its Zappers and start new ones.",
            )
        workspace.source is Source.Cloud ->
            NativeEmptyState(Icons.Outlined.Computer, "Zappers run on your computer", "Open one of your computers to see its Zappers.")
        else ->
            NativeEmptyState(
                Icons.Outlined.Computer,
                "Zappers run on your computer",
                "Connect your computer to see its Zappers and start new ones.",
            ) {
                Button(onClick = onPair, modifier = Modifier.padding(top = 10.dp)) {
                    Icon(Icons.Outlined.Add, null, Modifier.size(18.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Add computer")
                }
            }
    }
}

/** The tab with nothing in it yet: what a Zapper is, one clear way to make one, and three ideas. */
@Composable
private fun ZapperFirstRun(create: (ZapperStarter?) -> Unit) {
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 20.dp).padding(top = 36.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        ZapperTrio(72.dp)
        Spacer(Modifier.height(22.dp))
        Text("Meet your first Zapper", fontSize = 22.sp, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
        Text(
            "A Zapper looks after one goal for you. It plans the work, starts threads and asks when it needs you.",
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
            Text("Create a Zapper", fontWeight = FontWeight.SemiBold)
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
                    ZapperStarter.all.forEachIndexed { index, starter ->
                        if (index > 0) ZapperDivider(58.dp)
                        Row(
                            Modifier.fillMaxWidth()
                                .clickable { create(starter) }
                                .heightIn(min = 60.dp)
                                .padding(horizontal = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            ZapperFace(starter.avatar, 34.dp)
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

/** Name a Zapper, pick its project and model, and give it a face. */
@Composable
internal fun NewZapperSheet(
    workspace: WorkspaceViewModel,
    starter: ZapperStarter?,
    onDismiss: () -> Unit,
    created: (String) -> Unit,
) {
    val store = workspace.zappers
    val projects = workspace.projects.filter { it.id != CanonicalWorkspace.PROJECTLESS }
    var draft by remember {
        mutableStateOf(
            ZapperDraft().let { draft ->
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
            Text("New Zapper", Modifier.weight(1f), fontSize = 17.sp, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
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
                            failure = error.message ?: "Couldn’t create the Zapper."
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
            ZapperFace(draft.avatar, 92.dp)
            ZapperLookPicker(draft.avatar) { draft = draft.copy(avatar = it) }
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
            ZapperGroup(title = "Where it works", footer = "The Zapper and its threads work in this project’s repository.") {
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
                ZapperDivider(50.dp)
                FormRow(Icons.Outlined.Computer, "Runs on", workspace.sourceLabel, null)
                ZapperDivider(50.dp)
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
