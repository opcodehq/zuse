@file:OptIn(
    androidx.compose.material3.ExperimentalMaterial3Api::class,
    androidx.compose.material3.adaptive.ExperimentalMaterial3AdaptiveApi::class,
)

package sh.zuse.android

import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.*
import androidx.compose.material3.*
import androidx.compose.material3.adaptive.layout.*
import androidx.compose.material3.adaptive.navigation.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.launch
import sh.zuse.core.*

@Composable
fun ZuseApp(workspace: WorkspaceViewModel, openUri: (Uri) -> Unit) {
    val layout = rememberShellLayout()
    val shell = rememberRegularShell()
    val adaptive = calculatePaneScaffoldDirective(androidx.compose.material3.adaptive.currentWindowAdaptiveInfo())
    val directive =
        when (layout) {
            ShellLayout.Phone -> adaptive.copy(defaultPanePreferredWidth = 360.dp)
            // Every tablet tab is one full-width list; what it opens covers the window.
            ShellLayout.Tablet -> adaptive.copy(maxHorizontalPartitions = 1, defaultPanePreferredWidth = 360.dp)
            // The sidebar and its list sit beside the conversation.
            // Beside an Intern's conversation only the sidebar stays, leaving room for its overview.
            ShellLayout.Regular ->
                adaptive.copy(
                    maxHorizontalPartitions = 2,
                    defaultPanePreferredWidth = if (shell.section == ShellSection.Intern) RegularSidebarWidth else 633.dp,
                )
        }
    val navigator = rememberListDetailPaneScaffoldNavigator<String>(scaffoldDirective = directive)
    val scope = rememberCoroutineScope()
    var settings by rememberSaveable { mutableStateOf(false) }
    var settingsPage by rememberSaveable { mutableStateOf("home") }
    var computers by rememberSaveable { mutableStateOf<String?>(null) }
    val snackbar = remember { SnackbarHostState() }
    val error = workspace.error
    LaunchedEffect(error, settings, computers) {
        if (
            error != null &&
                !settings &&
                computers == null &&
                workspace.pairingLink == null
        ) {
            snackbar.showSnackbar(error)
            if (workspace.error == error) workspace.error = null
        }
    }
    val openSettings = { page: String ->
        settingsPage = page
        settings = true
    }
    // A new chat opens on its own page, running on a computer or in Zuse Cloud as last time.
    val newChat = { inCloud: Boolean ->
        val preview = BuildConfig.DEBUG && workspace.selectedSession?.id == "preview-session"
        if (layout == ShellLayout.Regular && (shell.section.ownsDetail || shell.section == ShellSection.Intern))
            shell.section = ShellSection.Chats
        when {
            workspace.source != null || preview || workspace.signedIn -> {
                workspace.openNewChat(inCloud)
                scope.launch { navigator.navigateTo(ListDetailPaneScaffoldRole.Detail, "new") }
            }
            else -> computers = "add"
        }
        Unit
    }
    val startNewChat = { newChat(false) }
    // Leaving an unsent new chat leaves nothing behind but its draft.
    val back: () -> Unit = {
        scope.launch {
            navigator.navigateBack()
            if (workspace.newChatOpen) workspace.closeNewChat()
        }
    }
    BackHandler(navigator.canNavigateBack()) { back() }

    // Pull request links tapped outside a chat's panes open over the app.
    CompositionLocalProvider(
        LocalPullRequestOpener provides { workspace.pullRequests.linked = it },
        LocalChatOpener provides { id ->
            val session = workspace.sessions.firstOrNull { it.id == id }
            // An Intern's conversation is listed with the Interns, not among the chats.
            val intern = workspace.interns.coordinating(id)
            if (intern != null) workspace.interns.openConversation(intern)
            else if (session == null) workspace.error = "That chat isn’t on this computer."
            else {
                workspace.openListedElsewhere(session)
                scope.launch { navigator.navigateTo(ListDetailPaneScaffoldRole.Detail, id) }
            }
        },
    ) {
    Scaffold(
        snackbarHost = { SnackbarHost(snackbar) },
        containerColor = MaterialTheme.colorScheme.background,
    ) { insets ->
        ListDetailPaneScaffold(
            modifier = Modifier.padding(insets).consumeWindowInsets(insets).fillMaxSize(),
            directive = directive,
            value = navigator.scaffoldValue,
            listPane = {
                AnimatedPane {
                    val showSelection =
                        navigator.scaffoldValue[ListDetailPaneScaffoldRole.Detail] !=
                            PaneAdaptedValue.Hidden
                    val open = { row: ChatRow ->
                        workspace.openChat(row)
                        scope.launch {
                            navigator.navigateTo(ListDetailPaneScaffoldRole.Detail, row.chatId)
                        }
                        Unit
                    }
                    if (layout == ShellLayout.Regular)
                        RegularHome(
                            workspace,
                            shell,
                            showSelection = showSelection,
                            openUri = openUri,
                            onCloud = { newChat(true) },
                            onPair = { computers = "add" },
                            onSignIn = { workspace.signIn(openUri) },
                            onNewChat = startNewChat,
                            onOpen = open,
                        )
                    else
                        HomePane(
                            workspace,
                            showSelection = showSelection,
                            onSettings = openSettings,
                            openUri = openUri,
                            onComputers = { computers = "list" },
                            onPair = { computers = "add" },
                            onSignIn = { workspace.signIn(openUri) },
                            onNewChat = startNewChat,
                            onOpen = open,
                            layout = layout,
                        )
                }
            },
            detailPane = {
                AnimatedPane {
                    if (layout == ShellLayout.Regular && shell.section.ownsDetail) {
                        RegularDetail(workspace, shell, openUri, onCloud = { newChat(true) })
                        return@AnimatedPane
                    }
                    // An Intern's overview sits beside its conversation when there is room for both.
                    val inspected =
                        if (layout == ShellLayout.Regular && shell.section == ShellSection.Intern && !workspace.newChatOpen)
                            workspace.pagerChat?.id?.let(workspace.interns::owner)?.takeIf { it.lead == null }
                        else null
                    BoxWithConstraints(Modifier.fillMaxSize()) {
                    val roomy = maxWidth >= 760.dp
                    val inspector = inspected != null && roomy && shell.inspector
                    Row(Modifier.fillMaxSize()) {
                    Box(Modifier.weight(1f).fillMaxHeight(), contentAlignment = Alignment.TopCenter) {
                        if (workspace.newChatOpen)
                            NewChatPane(
                                workspace,
                                showBack =
                                    navigator.scaffoldValue[ListDetailPaneScaffoldRole.List] ==
                                        PaneAdaptedValue.Hidden,
                                onBack = back,
                            )
                        else
                            key(workspace.chatKey) {
                                ConversationPane(
                                    workspace,
                                    onBack = { scope.launch { navigator.navigateBack() } },
                                    showBack =
                                        navigator.scaffoldValue[ListDetailPaneScaffoldRole.List] ==
                                            PaneAdaptedValue.Hidden,
                                    onNewChat = startNewChat,
                                    overview = if (inspected != null && roomy) shell.inspector else null,
                                    toggleOverview = { shell.inspector = !shell.inspector },
                                )
                            }
                    }
                    if (inspector && inspected != null) {
                        VerticalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                        InternInspector(
                            workspace,
                            inspected.id,
                            close = { shell.inspector = false },
                            modifier = Modifier.width(380.dp).fillMaxHeight(),
                        )
                    }
                    }
                    }
                }
            },
        )
    }
    }
    PullRequestLinkedHost(workspace)
    if (settings)
        SettingsSheet(
            workspace,
            openUri,
            initialPage = settingsPage,
            onCloud = {
                settings = false
                newChat(true)
            },
            onComputers = {
                settings = false
                computers = "list"
            },
            onClose = {
                settings = false
                settingsPage = "home"
            },
        )
    if (computers != null || workspace.pairingLink != null)
        ComputersSheet(
            workspace,
            openUri,
            initialPage = computers ?: "add",
            onCloud = {
                computers = null
                newChat(true)
            },
            onClose = {
                computers = null
                workspace.pairingLink = null
                workspace.resetSsh()
            },
        )
    ProgressPermission(workspace.progress)
    SharePickerHost(workspace, onNewChat = startNewChat, onAddComputer = { computers = "add" })
    AccountDeletedAlert(workspace)
    AIConsentHost(openUri)
    // In the wide layout a chat opened from anywhere shows in the detail column: an Intern's beside
    // its overview, any other in place of a list's selection.
    if (layout == ShellLayout.Regular)
        LaunchedEffect(shell) {
            snapshotFlow { workspace.pagerChat?.id to workspace.chatsShown }.drop(1).collect { (id) ->
                if (id == null) return@collect
                if (workspace.interns.owner(id) != null) {
                    if (shell.section != ShellSection.Intern) shell.section = ShellSection.Intern
                } else if (shell.section.ownsDetail || shell.section == ShellSection.Intern) shell.section = ShellSection.Chats
            }
        }
    LaunchedEffect(workspace.selectedSession?.id, workspace.chatsShown) {
        val id = workspace.selectedSession?.id
        if (id != null && (id != workspace.restoredAtLaunch || workspace.chatsShown > 0))
            navigator.navigateTo(ListDetailPaneScaffoldRole.Detail, id)
    }
}

@Composable
fun SmallIcon(icon: ImageVector, label: String, onClick: () -> Unit, enabled: Boolean = true) {
    IconButton(onClick = onClick, enabled = enabled, modifier = Modifier.size(44.dp)) {
        Icon(icon, label, Modifier.size(18.dp))
    }
}

@Composable
fun PaneHeader(
    title: String,
    subtitle: String? = null,
    below: (@Composable () -> Unit)? = null,
    leading: @Composable () -> Unit = {},
    actions: @Composable RowScope.() -> Unit = {},
) {
    Box(Modifier.fillMaxWidth().heightIn(min = 52.dp).padding(horizontal = 8.dp)) {
        Column(
            Modifier.align(Alignment.Center).padding(horizontal = 48.dp, vertical = 8.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Text(
                title,
                style = MaterialTheme.typography.titleMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (subtitle != null)
                Text(
                    subtitle,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            below?.invoke()
        }
        Box(Modifier.align(Alignment.CenterStart)) { leading() }
        Row(
            Modifier.align(Alignment.CenterEnd),
            verticalAlignment = Alignment.CenterVertically,
            content = actions,
        )
    }
}

/** A chat's header: a round back button, the title on the left, and its buttons grouped on the right. */
@Composable
fun ChatHeader(
    title: String,
    subtitle: String? = null,
    below: (@Composable () -> Unit)? = null,
    leading: @Composable () -> Unit = {},
    actions: @Composable RowScope.() -> Unit = {},
) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(start = 4.dp, end = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        leading()
        Column(Modifier.weight(1f).padding(start = 6.dp, end = 8.dp, top = 6.dp, bottom = 6.dp)) {
            Text(
                title,
                Modifier.semantics { heading() },
                style = MaterialTheme.typography.titleMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (subtitle != null)
                Text(
                    subtitle,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            below?.invoke()
        }
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp), content = actions)
    }
}

@Composable
internal fun ChatsPane(
    workspace: WorkspaceViewModel,
    showSelection: Boolean,
    onSettings: () -> Unit,
    onComputers: () -> Unit,
    onPair: () -> Unit,
    onSignIn: () -> Unit,
    onNewChat: () -> Unit,
    onOpen: (ChatRow) -> Unit,
    search: String = "",
    showHeader: Boolean = true,
    showLead: Boolean = true,
) {
    var project by rememberSaveable { mutableStateOf<String?>(null) }
    // A project picked in one workspace would hide every chat of the next.
    val shownWorkspace = workspace.account.workspace.id
    var projectWorkspace by rememberSaveable { mutableStateOf(shownWorkspace) }
    LaunchedEffect(shownWorkspace) {
        if (projectWorkspace != shownWorkspace) project = null
        projectWorkspace = shownWorkspace
    }
    var viewMenu by remember { mutableStateOf(false) }
    var actions by remember { mutableStateOf(false) }
    var folded by rememberSaveable { mutableStateOf(listOf<String>()) }
    // Groups showing every chat instead of the first few.
    var expanded by rememberSaveable { mutableStateOf(listOf<String>()) }
    // Each saved computer keeps its own connection, and its lists update themselves over it.
    LaunchedEffect(workspace.devices.toList(), workspace.computers.toList(), workspace.signedIn) {
        workspace.syncConnections()
    }
    val places = workspace.places
    val filter = workspace.activePlaceFilter
    val archive = workspace.archiveFilter
    val groups =
        ChatList.groups(workspace.chatRows(), search, filter, archive).filter {
            project == null || it.title == project
        }
    val unconfigured = workspace.unconfigured
    Box(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
        Column(Modifier.fillMaxSize()) {
            if (showHeader) {
                NativeNavigationHeader(
                    "Chats",
                    leading = { WorkspaceSwitcher(workspace) },
                    actions = {
                        Box {
                            RoundIconButton(ZuseIcons.MoreHorizontal, "Chats menu", { actions = true })
                            ZuseMenu(actions, { actions = false }) {
                                MenuItem("New chat", ZuseIcons.PenNewSquare, onClick = onNewChat)
                                MenuDivider()
                                MenuItem(
                                    "Computers",
                                    ZuseIcons.Monitor,
                                    onClick = onComputers,
                                )
                                MenuItem("Settings", ZuseIcons.Settings, onClick = onSettings)
                            }
                        }
                    },
                )
                if (!unconfigured)
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Box {
                            NativeFilterChip(
                                if (archive == ArchiveFilter.Archived) "Archived"
                                else project ?: "All chats",
                                description = "Showing ${archive.label.lowercase()} chats",
                            ) {
                                viewMenu = true
                            }
                            ZuseMenu(viewMenu, { viewMenu = false }, alignEnd = false) {
                                MenuItem(
                                    "All chats",
                                    ZuseIcons.ChatRoundLine,
                                    selected = archive == ArchiveFilter.Active && project == null,
                                ) {
                                    workspace.archiveFilter = ArchiveFilter.Active
                                    project = null
                                }
                                MenuItem(
                                    "Archived",
                                    ZuseIcons.ArchiveMinimalistic,
                                    selected = archive == ArchiveFilter.Archived,
                                ) {
                                    workspace.archiveFilter = ArchiveFilter.Archived
                                    project = null
                                    workspace.loadArchivedChats()
                                }
                                MenuDivider()
                                // Named as their groups are, so repeated names read owner/repo.
                                ChatList.groups(workspace.chatRows(), place = filter)
                                    .filter { it.title != ChatList.NO_PROJECT }
                                    .map { it.title }
                                    .distinct()
                                    .forEach { name ->
                                        MenuItem(
                                            name,
                                            ZuseIcons.FolderOpen,
                                            selected = project == name,
                                        ) {
                                            project = name
                                            workspace.archiveFilter = ArchiveFilter.Active
                                        }
                                    }
                            }
                        }
                        Spacer(Modifier.weight(1f))
                        if (places.size > 1) PlaceSwitcher(workspace, places, filter)
                    }
            }
            HomeBanner(workspace)
            ShareBanner(workspace)
            val refreshing = workspace.inboxRefreshing || workspace.cloudLoading
            PullToRefreshBox(
                refreshing,
                onRefresh = workspace::refreshHome,
                modifier = Modifier.weight(1f).fillMaxWidth(),
            ) {
                LazyColumn(
                    Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(top = 2.dp, bottom = 12.dp),
                ) {
                    if (
                        showLead &&
                            showHeader &&
                            archive == ArchiveFilter.Active &&
                            project == null &&
                            (filter == null || filter == workspace.currentPlace)
                    )
                        item(key = "lead") { LeadRow(workspace) { workspace.interns.openConversation(it) } }
                    groups.forEach { group ->
                        val page =
                            group.page(
                                folded = group.key in folded,
                                expanded = group.key in expanded,
                                keeping = groupSelection(workspace, group, showSelection),
                            )
                        item(key = "group:${group.key}", contentType = "header") {
                            ProjectHeader(
                                group.title,
                                group.place,
                                group.key in folded,
                                {
                                    folded =
                                        if (group.key in folded) folded - group.key
                                        else folded + group.key
                                },
                            )
                        }
                        items(page.rows, key = { it.key }, contentType = { "chat" }) { row ->
                            if (row.archived)
                                ArchivedChatRow(workspace, row, archive == ArchiveFilter.All)
                            else if (row.placeKey == WorkspaceViewModel.CLOUD_PLACE)
                                CloudChatListRow(workspace, row, showSelection && workspace.isOpen(row)) {
                                    onOpen(row)
                                }
                            else
                                ChatListRow(row, showSelection && workspace.isOpen(row)) {
                                    onOpen(row)
                                }
                        }
                        page.toggleTitle?.let { title ->
                            item(key = "more:${group.key}", contentType = "more") {
                                ShowMoreRow(title) {
                                    expanded =
                                        if (group.key in expanded) expanded - group.key
                                        else expanded + group.key
                                }
                            }
                        }
                    }
                    if (groups.isEmpty())
                        item(key = "empty") {
                            when {
                                unconfigured -> ConnectEmptyState(onPair, onSignIn)
                                archive == ArchiveFilter.Archived && search.isBlank() ->
                                    QuietEmptyState(
                                        "No archived chats",
                                        "Chats you archive show up here, ready to restore.",
                                    )
                                search.isNotBlank() ->
                                    QuietEmptyState(
                                        "No matching chats",
                                        "Nothing matches “${search.trim()}”.",
                                    )
                                refreshing ||
                                    workspace.computerInboxes.values.any { it.reachable == null } ->
                                    Spacer(Modifier.height(1.dp))
                                workspace.unreachablePlaces.isNotEmpty() ->
                                    QuietEmptyState(
                                        "No chats to show",
                                        "Chats appear here once the computer is reachable.",
                                    )
                                else ->
                                    QuietEmptyState(
                                        "No chats yet",
                                        "Start a chat and it will show up here.",
                                    )
                            }
                        }
                }
            }
        }
    }
}

/** The open chat's row in this group, kept visible when the group is cut short. */
private fun groupSelection(workspace: WorkspaceViewModel, group: ChatGroup, showSelection: Boolean): String? =
    if (!showSelection) null else group.rows.firstOrNull { workspace.isOpen(it) }?.key

/** "Show 4 more" under a long project, or "Show less" once it's expanded. */
@Composable
private fun ShowMoreRow(title: String, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth()
            .padding(horizontal = 8.dp)
            .clip(RoundedCornerShape(10.dp))
            .clickable(onClick = onClick)
            .heightIn(min = 40.dp)
            .padding(start = 44.dp, end = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            title,
            style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** Shown only with more than one place to run chats: every place, or one computer or Cloud. */
/** The workspace on screen, opening the others. Nothing for an account with only one. */
@Composable
private fun WorkspaceSwitcher(workspace: WorkspaceViewModel) {
    if (!workspace.signedIn || workspace.accountWorkspaces.size < 2) return
    var open by remember { mutableStateOf(false) }
    val account = workspace.account
    val name = account.displayName ?: account.email
    val title = account.workspace.title(name)
    Box {
        Row(
            Modifier.clip(CircleShape)
                .clickable(role = Role.DropdownList, onClickLabel = "Switch workspace") { open = true }
                .semantics(mergeDescendants = true) { contentDescription = "Workspace: $title" }
                .heightIn(min = 48.dp)
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                title,
                // Clear of the centred title on a narrow phone.
                Modifier.widthIn(max = 96.dp),
                fontSize = 15.sp,
                fontWeight = FontWeight.Medium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Icon(ZuseIcons.AltArrowDown, null, Modifier.size(16.dp))
        }
        ZuseMenu(open, { open = false }, alignEnd = false) {
            workspace.accountWorkspaces.forEach { row ->
                MenuItem(
                    row.title(name),
                    detail = row.subtitle,
                    selected = row.id == account.workspace.id,
                ) {
                    workspace.selectWorkspace(row)
                }
            }
        }
    }
}

@Composable
private fun PlaceSwitcher(
    workspace: WorkspaceViewModel,
    places: List<Pair<String, String>>,
    filter: String?,
) {
    var open by remember { mutableStateOf(false) }
    val label = places.firstOrNull { it.first == filter }?.second ?: "All computers"
    Box {
        TextButton(
            onClick = { open = true },
            contentPadding = PaddingValues(start = 12.dp, end = 8.dp),
            colors =
                ButtonDefaults.textButtonColors(
                    contentColor = MaterialTheme.colorScheme.onSurfaceVariant
                ),
            modifier = Modifier.semantics { contentDescription = "Showing chats from $label" },
        ) {
            Text(
                label,
                Modifier.widthIn(max = 150.dp),
                style = MaterialTheme.typography.labelLarge,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Icon(ZuseIcons.AltArrowDown, null, Modifier.padding(start = 2.dp).size(18.dp))
        }
        ZuseMenu(open, { open = false }) {
            MenuItem("All computers", ZuseIcons.Monitor, selected = filter == null) {
                workspace.placeFilter = null
            }
            MenuDivider()
            places.forEach { (key, name) ->
                MenuItem(
                    name,
                    if (key == WorkspaceViewModel.CLOUD_PLACE) ZuseIcons.Cloud
                    else ZuseIcons.Laptop,
                    selected = key == filter,
                ) {
                    workspace.placeFilter = key
                }
            }
        }
    }
}

/** Connection state only when it matters: a computer that cannot be reached right now. */
@Composable
private fun HomeBanner(workspace: WorkspaceViewModel) {
    val unreachable = workspace.unreachablePlaces
    if (unreachable.isEmpty()) return
    QuietBanner(
        if (unreachable.size == 1) "Can’t reach ${unreachable.first()}"
        else "Can’t reach ${unreachable.size} computers",
        icon = ZuseIcons.WifiOff,
        action = "Retry",
        onAction = { workspace.refreshHome() },
    )
}

@Composable
fun QuietBanner(
    text: String,
    icon: ImageVector? = null,
    progress: Boolean = false,
    action: String? = null,
    onAction: () -> Unit = {},
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        shape = RoundedCornerShape(12.dp),
        modifier =
            Modifier.padding(horizontal = 16.dp, vertical = 6.dp).fillMaxWidth().semantics {
                liveRegion = LiveRegionMode.Polite
            },
    ) {
        Row(
            Modifier.heightIn(min = 40.dp).padding(start = 14.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (progress)
                CircularProgressIndicator(
                    Modifier.size(14.dp),
                    strokeWidth = 2.dp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            else if (icon != null)
                Icon(
                    icon,
                    null,
                    Modifier.size(16.dp),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            Text(
                text,
                Modifier.weight(1f).padding(vertical = 10.dp),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (action != null)
                TextButton(onClick = onAction) {
                    Text(action, style = MaterialTheme.typography.labelLarge)
                }
        }
    }
}

@Composable
private fun ProjectHeader(title: String, place: String?, folded: Boolean, toggle: () -> Unit) {
    Row(
        Modifier.fillMaxWidth()
            .clickable(
                onClickLabel = if (folded) "Expand project" else "Collapse project",
                onClick = toggle,
            )
            .padding(start = 20.dp, end = 20.dp, top = 10.dp, bottom = 4.dp)
            .heightIn(min = 36.dp)
            .semantics(mergeDescendants = true) { heading() },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            ZuseIcons.FolderOpen,
            null,
            Modifier.size(22.dp),
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Spacer(Modifier.width(10.dp))
        Text(
            title,
            Modifier.weight(1f, fill = false),
            style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.onSurface.copy(alpha = .88f),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Icon(
            if (folded) ZuseIcons.AltArrowRight else ZuseIcons.AltArrowDown,
            null,
            Modifier.padding(start = 6.dp).size(14.dp),
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (place != null)
            Text(
                " · $place",
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .7f),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun ChatListRow(
    row: ChatRow,
    selected: Boolean,
    onLongClick: (() -> Unit)? = null,
    onClick: () -> Unit,
) {
    val label =
        row.note ?: ChatList.relativeTime(row.activityAt)
    Row(
        Modifier.fillMaxWidth()
            .padding(horizontal = 8.dp)
            .clip(RoundedCornerShape(10.dp))
            .background(
                if (selected) MaterialTheme.colorScheme.surfaceContainerHigh else Color.Transparent
            )
            .combinedClickable(
                onClickLabel = "Open chat",
                onLongClickLabel = if (onLongClick != null) "Workspace actions" else null,
                onLongClick = onLongClick,
                onClick = onClick,
            )
            .semantics(mergeDescendants = true) {
                row.branch?.let { stateDescription = "Branch $it" }
            }
            .heightIn(min = 44.dp)
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            ZuseIcons.GitBranch,
            null,
            Modifier.size(22.dp).padding(3.dp),
            tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f),
        )
        Spacer(Modifier.width(10.dp))
        Text(
            row.title,
            Modifier.weight(1f),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            fontSize = 15.5.sp,
        )
        Spacer(Modifier.width(8.dp))
        Icon(
            if (row.placeKey == WorkspaceViewModel.CLOUD_PLACE) ZuseIcons.Cloud
            else ZuseIcons.Monitor,
            if (row.placeKey == WorkspaceViewModel.CLOUD_PLACE) "Zuse Cloud"
            else "Runs on your computer",
            Modifier.padding(horizontal = 6.dp).size(14.dp),
            tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .5f),
        )
        if (row.note == null && row.status != ChatStatus.Idle) ChatRunMark(row.status)
        else if (label.isNotEmpty())
            Text(
                label,
                fontSize = 12.5.sp,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
            )
    }
}

/**
 * A cloud chat in the list: an ordinary chat whose workspace can also be paused, woken or archived
 * from its menu. An action whose outcome isn't known is repeated from here before anything else.
 */
@Composable
private fun CloudChatListRow(workspace: WorkspaceViewModel, row: ChatRow, selected: Boolean, onOpen: () -> Unit) {
    val chat = workspace.cloudChat(row)
    var menu by remember { mutableStateOf(false) }
    var confirming by remember { mutableStateOf<CloudWorkspaceAction?>(null) }
    val busy = chat != null && chat.workspaceId in workspace.cloudRequestsBusy
    val pending = chat?.let { workspace.pendingCloudActions[it.workspaceId] }
    fun request(action: CloudWorkspaceAction) {
        if (chat == null) return
        if (action.stopsWork) confirming = action else workspace.requestCloudAction(chat, action)
    }
    Box {
        ChatListRow(
            row,
            selected,
            onLongClick = { if (chat != null && !busy) menu = true },
        ) {
            when {
                busy -> Unit
                pending != null -> request(pending)
                else -> onOpen()
            }
        }
        if (busy)
            CircularProgressIndicator(
                Modifier.align(Alignment.CenterStart).padding(start = 24.dp).size(12.dp),
                strokeWidth = 1.5.dp,
            )
        ZuseMenu(menu, { menu = false }) {
            if (pending != null)
                MenuItem("Retry ${pending.title.lowercase()} request", ZuseIcons.Refresh) {
                    menu = false
                    request(pending)
                }
            else
                chat?.availableActions?.forEach { action ->
                    MenuItem(
                        action.title,
                        when (action) {
                            CloudWorkspaceAction.Pause -> ZuseIcons.Pause
                            CloudWorkspaceAction.Resume -> ZuseIcons.ActionPlay
                            CloudWorkspaceAction.Archive -> ZuseIcons.ArchiveMinimalistic
                            CloudWorkspaceAction.Unarchive -> ZuseIcons.ArchiveUpMinimalistic
                        },
                        destructive = action == CloudWorkspaceAction.Archive,
                    ) {
                        menu = false
                        request(action)
                    }
                }
        }
    }
    confirming?.let { action ->
        ZuseConfirm(
            if (action == CloudWorkspaceAction.Archive) "Archive cloud workspace?" else "Pause cloud workspace?",
            if (action == CloudWorkspaceAction.Archive)
                "The workspace will stop and move to Archived. Available archives can be restored later."
            else "Active agent and terminal work may be interrupted. You can wake this workspace later.",
            action.title,
            onConfirm = {
                confirming = null
                chat?.let { workspace.requestCloudAction(it, action) }
            },
            onDismiss = { confirming = null },
            destructive = action == CloudWorkspaceAction.Archive,
        )
    }
}

@Composable
private fun ConnectEmptyState(onPair: () -> Unit, onSignIn: () -> Unit) {
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 32.dp).padding(top = 72.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(
            Modifier.size(64.dp)
                .background(MaterialTheme.colorScheme.surfaceContainerHigh, CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                ZuseIcons.Laptop,
                null,
                Modifier.size(28.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Text(
            "Connect your computer",
            Modifier.padding(top = 24.dp),
            style = MaterialTheme.typography.headlineSmall,
            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
        )
        Text(
            "Your chats run on your own computer. Scan the code from Zuse on it, paste a link, or sign in over SSH.",
            Modifier.padding(top = 8.dp),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
        )
        Spacer(Modifier.height(28.dp))
        CompactAction("Add computer", onClick = onPair)
        TextButton(onClick = onSignIn, modifier = Modifier.padding(top = 8.dp)) {
            Text("Sign in to Zuse Cloud")
        }
    }
}

@Composable
private fun QuietEmptyState(title: String, body: String) {
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 64.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(title, style = MaterialTheme.typography.titleMedium)
        Text(
            body,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
        )
    }
}

@Composable
internal fun BasicSearch(value: String, onChange: (String) -> Unit, modifier: Modifier = Modifier) {
    androidx.compose.foundation.text.BasicTextField(
        value,
        onChange,
        modifier.padding(horizontal = 12.dp, vertical = 10.dp).semantics {
            contentDescription = "Search chats"
        },
        cursorBrush = androidx.compose.ui.graphics.SolidColor(MaterialTheme.colorScheme.primary),
        singleLine = true,
        textStyle =
            MaterialTheme.typography.bodyLarge.copy(color = MaterialTheme.colorScheme.onSurface),
        decorationBox = { inner ->
            if (value.isEmpty())
                Text(
                    "Search",
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    style = MaterialTheme.typography.bodyLarge,
                )
            inner()
        },
    )
}

@Composable
private fun ConversationPane(
    workspace: WorkspaceViewModel,
    onBack: () -> Unit,
    showBack: Boolean,
    onNewChat: () -> Unit,
    /** Whether the Intern's overview shows beside the chat; null where it can't. */
    overview: Boolean? = null,
    toggleOverview: () -> Unit = {},
) {
    val session = workspace.selectedSession
    val chat = workspace.pagerChat
    var actions by remember { mutableStateOf(false) }
    var pages by remember { mutableStateOf(false) }
    var opening by remember { mutableStateOf(false) }
    var renaming by remember(session?.id) { mutableStateOf(false) }
    var archiving by remember(session?.id) { mutableStateOf(false) }
    var chatTitle by remember(session?.id) { mutableStateOf(session?.title.orEmpty()) }
    if (session != null && renaming)
        ZuseConfirm(
            "Rename chat",
            null,
            "Save",
            onConfirm = { workspace.renameChat(session, chatTitle) { renaming = false } },
            onDismiss = { renaming = false },
            destructive = false,
            busy = workspace.chatActionBusy,
            confirmEnabled = chatTitle.isNotBlank() && chatTitle.length <= 500,
        ) {
            GroupedField(chatTitle, { chatTitle = it }, "Chat title")
        }
    if (session != null && archiving)
        ZuseConfirm(
            "Archive chat",
            "You can restore it from Archived chats in Settings.",
            "Archive",
            onConfirm = {
                workspace.setChatArchived(session, true) {
                    archiving = false
                    onBack()
                }
            },
            onDismiss = { archiving = false },
            destructive = false,
            busy = workspace.chatActionBusy,
        )
    // A finished turn may have renamed the chat; refresh the list behind it quietly.
    LaunchedEffect(workspace.activeTurnId == null) {
        if (workspace.activeTurnId == null && session != null) {
            workspace.listsMayHaveChanged()
            // Hosts name a chat shortly after its first reply.
            kotlinx.coroutines.delay(6_000)
            workspace.listsMayHaveChanged()
        }
    }
    // The chat's permissions, read when its menu opens; null where the computer has none.
    var access by remember(session?.id) { mutableStateOf<String?>(null) }
    LaunchedEffect(actions, session?.id) {
        if (actions && session != null) access = workspace.currentAccess(session)
    }
    // A thread opened on its Intern's stack goes back to the Intern.
    BackHandler(workspace.interns.returnsTo != null) { workspace.interns.back() }
    val lead = workspace.interns.lead?.takeIf { it.coordinatorChatId == chat?.id }
    val leading: @Composable () -> Unit = {
        val under = workspace.interns.returnsTo
        if (under != null)
            RoundIconButton(ZuseIcons.ArrowLeft, "Back to ${under.title}", { workspace.interns.back() })
        else if (showBack)
            RoundIconButton(ZuseIcons.ArrowLeft, "Back to chats", onBack)
    }
    Column(Modifier.fillMaxHeight().widthIn(max = 760.dp).fillMaxWidth()) {
        if (lead != null) LeadHeader(workspace, lead, leading)
        else ChatHeader(
            title = session?.title?.ifBlank { null } ?: if (session != null) "Chat" else "Zuse",
            subtitle =
                if (session != null)
                    listOfNotNull(
                            workspace.composerContext,
                            session.branch,
                            if (BuildConfig.DEBUG && workspace.status.startsWith("Preview"))
                                "Sample data"
                            else null,
                        )
                        .joinToString(" · ")
                        .ifEmpty { null }
                else null,
            below =
                if (chat != null) {
                    {
                        Box {
                            val deck = workspace.panes.deck(chat.id)
                            if (deck.pageIds.size > 2)
                                ChatPageDots(deck.pageIds.size, deck.focusIndex) { pages = true }
                            ChatPagesMenu(workspace, chat, pages) { pages = false }
                        }
                    }
                } else null,
            leading = leading,
        ) {
            if (overview != null)
                RoundIconButton(
                    ZuseIcons.SplitColumns,
                    if (overview) "Hide overview" else "Show overview",
                    toggleOverview,
                )
            JoinedButtons {
                if (chat != null) JoinedIconButton(ZuseIcons.Plus, "Open a pane", Joined.Start, { opening = true })
                JoinedIconButton(
                    ZuseIcons.MoreHorizontal,
                    "Chat actions",
                    if (chat != null) Joined.End else Joined.Alone,
                    { actions = true },
                )
            }
        }
        if (opening && chat != null) OpenPaneSheet(workspace, chat) { opening = false }
        if (actions)
            ZuseSheet(session?.title?.ifBlank { null } ?: "Chat", { actions = false }) {
                val close = { actions = false }
                GroupedSection {
                    GroupedRow(
                        "New chat",
                        ZuseIcons.PenNewSquare,
                        enabled =
                            workspace.connected ||
                                workspace.signedIn ||
                                (BuildConfig.DEBUG && session?.id == "preview-session"),
                    ) {
                        close()
                        onNewChat()
                    }
                    if (chat != null)
                        GroupedRow("Changes", ZuseIcons.DiffPlusMinus, chevron = true, enabled = workspace.connected) {
                            close()
                            workspace.panes.open(chat.id, ChatPaneKind.Changes, title = "Changes")
                        }
                    if (workspace.source != null)
                        GroupedRow("Reconnect", ZuseIcons.Refresh, value = workspace.sourceLabel) {
                            close()
                            workspace.reconnect()
                        }
                }
                if (session != null) {
                    val clipboard = LocalClipboardManager.current
                    GroupedSection {
                        if (workspace.canManageChats)
                            GroupedRow("Rename", ZuseIcons.Pen, enabled = !workspace.chatActionBusy) {
                                close()
                                chatTitle = session.title
                                renaming = true
                            }
                        GroupedRow("Copy title", ZuseIcons.Copy) {
                            clipboard.setText(androidx.compose.ui.text.AnnotatedString(session.title))
                            close()
                        }
                    }
                }
                val level = access
                if (session != null && level != null)
                    GroupedSection("Permissions", "How the agent acts on changes. New messages run under the level you choose.") {
                        AccessLevel.choices(session.providerId).forEach { choice ->
                            GroupedRow(
                                AccessLevel.label(choice),
                                accessIcon(choice),
                                selected = choice == level,
                                enabled = workspace.connected,
                            ) {
                                access = choice
                                workspace.setAccess(choice, session)
                            }
                        }
                    }
                if (session != null && workspace.canManageChats)
                    GroupedSection {
                        GroupedRow("Archive", ZuseIcons.ArchiveMinimalistic, enabled = !workspace.chatActionBusy) {
                            close()
                            archiving = true
                        }
                    }
            }
        if (workspace.reconnecting)
            QuietBanner(
                "Reconnecting to ${workspace.sourceLabel}…",
                progress = true,
                action = "Retry",
                onAction = workspace::reconnect,
            )
        workspace.chatGone?.let { QuietBanner(it, icon = ZuseIcons.InfoCircle) }
        if (session == null) {
            Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                Column(horizontalAlignment = Alignment.CenterHorizontally) {
                    Text("What are we building?", style = MaterialTheme.typography.headlineSmall)
                    Text(
                        "Choose a chat, or start a new one.",
                        Modifier.padding(8.dp),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        } else if (chat != null) {
            ChatPaneHost(workspace, chat, Modifier.weight(1f).fillMaxWidth()) { shown, front ->
                key(shown.id) {
                    if (front) LiveConversation(workspace, shown)
                    else SessionSnapshot(workspace, shown)
                }
            }
        }
    }
}

/** About five screens of prose: quick to lay out, and more than a screen ahead. */
private const val TRANSCRIPT_PAGE = 4_000

/** The session in front: its live transcript, what it is waiting on, and the composer. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun LiveConversation(workspace: WorkspaceViewModel, session: Session) {
    val takesFiles = workspace.inputsReady && !workspace.uploading && workspace.openCloudChat?.viewOnlyNote == null
    val lead = workspace.interns.lead?.takeIf { it.coordinatorChatId == session.id }
    // Writing on a card, the keyboard takes the message box's place.
    var replying by remember(session.id) { mutableStateOf(false) }
    val typing = lead != null && replying && WindowInsets.isImeVisible
    Column(Modifier.fillMaxSize().composerDrop(takesFiles, workspace::attach)) {
        if (lead == null) LiveTranscript(workspace, session, Modifier.weight(1f))
        else
            LeadConversation(workspace, lead, typing, { replying = it }, Modifier.weight(1f)) {
                LiveTranscript(workspace, session, it)
            }
        if (typing) return@Column
        // A chat a teammate shared for viewing has nothing to answer or write with.
        val viewOnly = workspace.openCloudChat?.viewOnlyNote
        if (viewOnly == null) InteractionBar(workspace)
        QueuedMessages(workspace)
        if (viewOnly == null) Composer(workspace)
        else
            Text(
                viewOnly,
                Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 16.dp),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = androidx.compose.ui.text.style.TextAlign.Center,
            )
    }
}

/**
 * The list is laid out from the bottom, so a chat opens on its latest message however tall the
 * replies are, and rows added above (earlier messages) leave what the reader sees in place. Only the
 * newest page is projected; another is added each time the reader nears the top.
 */
@Composable
private fun LiveTranscript(workspace: WorkspaceViewModel, session: Session, modifier: Modifier) {
    val list = rememberLazyListState()
    val scope = rememberCoroutineScope()
    val following = rememberChatFollowing(list, workspace.sends)
    val follow = following.active
    /** The first message shown once the reader has scrolled back or asked for more. */
    var oldest by remember(session.id) { mutableStateOf<String?>(null) }
    val start by remember {
        derivedStateOf {
            val all = workspace.shownMessages
            oldest?.let { id -> all.indexOfFirst { it.id == id }.takeIf { it >= 0 } }
                ?: TranscriptTimeline.pageStart(all, all.size, TRANSCRIPT_PAGE)
        }
    }
    val entries by remember {
        derivedStateOf {
            val all = workspace.shownMessages
            TranscriptTimeline.project(
                all.subList(minOf(start, all.size), all.size),
                running = workspace.activeTurnId != null,
            )
        }
    }
    val groups by remember {
        derivedStateOf { entries.mapNotNull { (it as? TranscriptEntry.Group)?.group } }
    }
    val hasEarlier = start > 0 || workspace.olderSequence != null
    fun showEarlier() {
        val all = workspace.shownMessages
        if (start > 0) oldest = all[TranscriptTimeline.pageStart(all, start, TRANSCRIPT_PAGE)].id
        else if (workspace.olderSequence != null && !workspace.paging) {
            // What arrives waits above until it is asked for.
            oldest = all.firstOrNull()?.id
            workspace.loadOlder()
        }
    }
    // What the reader is looking at stays shown as more arrives below.
    LaunchedEffect(follow) {
        if (!follow && oldest == null) oldest = workspace.shownMessages.getOrNull(start)?.id
    }
    // Near the top, the next page comes in above.
    val nearTop by remember {
        derivedStateOf {
            val last = list.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0
            list.layoutInfo.totalItemsCount > 0 && last >= list.layoutInfo.totalItemsCount - 3
        }
    }
    LaunchedEffect(nearTop, follow, following.atLatest, start, workspace.paging) {
        if (nearTop && !follow && !following.atLatest && hasEarlier && !workspace.paging) {
            delay(150)
            showEarlier()
        }
    }
    val coordinator = workspace.interns.coordinating(session.id)
    /** An Intern's conversation with nothing in it yet. */
    val untouched =
        coordinator?.takeIf {
            it.lead == null &&
                workspace.synced &&
                workspace.messages.isEmpty() &&
                workspace.pending.isEmpty() &&
                workspace.activeTurnId == null
        }
    val preparing = untouched != null && workspace.interns.preparing(untouched)
    val surface = MaterialTheme.colorScheme.surface
            Box(modifier) {
                LazyColumn(
                    state = list,
                    modifier =
                        Modifier.fillMaxSize().semantics { contentDescription = "Chat transcript" },
                    reverseLayout = true,
                    contentPadding = PaddingValues(horizontal = 16.dp, vertical = 16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.Top),
                ) {
                    // Laid out from the bottom: the newest rows come first.
                    // A running activity line already says what's happening.
                    if (
                        preparing ||
                            workspace.activeTurnId != null &&
                                // An Intern's row always says what it's doing, until it asks you.
                                if (coordinator != null) workspace.interactions.isEmpty()
                                else
                                    groups.lastOrNull()?.let {
                                        if (it.agents) SubagentGroup(it, live = true).running
                                        else it.isActivity && it.hasRunningTool
                                    } != true
                    )
                        item("working") {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                modifier = Modifier.semantics(mergeDescendants = true) {},
                            ) {
                                CircularProgressIndicator(
                                    Modifier.size(12.dp),
                                    strokeWidth = 1.5.dp,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                Text(
                                    if (coordinator != null) ToolPresentation.internDoing(groups)
                                    else "Working…",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                    items(
                        workspace.pending.asReversed(),
                        key = { "pending:${it.id}" },
                        contentType = { "pending" },
                    ) { item ->
                        PendingRow(workspace, item)
                    }
                    items(
                        workspace.refusedMessages.asReversed(),
                        key = { "refused:${it.messageId}" },
                        contentType = { "refused" },
                    ) { row ->
                        RefusedRow(workspace, row)
                    }
                    items(
                        workspace.sendingMessages.asReversed(),
                        key = { "sending:${it.messageId}" },
                        contentType = { "sending" },
                    ) { row ->
                        SendingRow(workspace, row)
                    }
                    if (workspace.selectedSession?.id == session.id) {
                        items(
                            workspace.messageNotices.asReversed(),
                            key = { "notice:${it.messageId}" },
                            contentType = { "notice" },
                        ) { notice ->
                            Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.End) {
                                // The transcript has its words, or will once it is read.
                                if (!workspace.hasRow(notice))
                                    Text(
                                        SentMessage.line(notice.text),
                                        style = MaterialTheme.typography.bodySmall,
                                        maxLines = 2,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                MessageNotice(workspace, notice)
                            }
                        }
                        workspace.cloudLaunch?.takeIf { !it.progress.finished }?.let { launch ->
                            item("launch-progress") { CloudStartupSteps(launch.progress, workspace::retryCloudStart) }
                        }
                        if (workspace.cloudThinking)
                            item("launch-thinking") {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    modifier = Modifier.semantics(mergeDescendants = true) {},
                                ) {
                                    CircularProgressIndicator(
                                        Modifier.size(12.dp),
                                        strokeWidth = 1.5.dp,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                    Text(
                                        "Thinking…",
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            }
                        items(
                            workspace.recordRows.asReversed(),
                            key = { "sent:${it.messageId}" },
                            contentType = { "sent" },
                        ) {
                            Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.End) {
                                it.shownWords?.let { words -> LaunchMessage(words) }
                                if (it.endedUnrun) EndedNote(workspace, it) else FilesNote(it)
                                // Only a person can let it go on: never just the thinking indicator.
                                it.personNotice?.let { notice -> SupportDetail(notice) }
                                workspace.noteUnder(it.messageId)?.let { note -> MessageNote(note) }
                            }
                        }
                        // The first message went with the request; it shows until the chat has it.
                        workspace.launchMessage?.let { prompt ->
                            item("launch-message") {
                                Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.End) {
                                    LaunchMessage(prompt)
                                    workspace.launchNotice?.let { SupportDetail(it) }
                                }
                            }
                        }
                    }
                    val lastGroup = groups.lastOrNull()
                    val lastUser = groups.indexOfLast { TranscriptTimeline.startsTurn(it.rows[0].message) }
                    val turnStart = TranscriptTimeline.turnStart(groups)
                    items(
                        entries.asReversed(),
                        key = { it.id },
                        contentType = { entry ->
                            when (entry) {
                                is TranscriptEntry.Footer -> "footer"
                                is TranscriptEntry.Group ->
                                    entry.group.let {
                                        if (it.agents) "agents"
                                        else if (it.isActivity) "activity"
                                        else it.rows[0].message.kind
                                    }
                            }
                        },
                    ) { entry ->
                        if (entry is TranscriptEntry.Footer) {
                            val panes = LocalChatPanes.current
                            TurnFooterRow(
                                entry.footer,
                                openChanges =
                                    if (workspace.connected && panes != null)
                                        { -> panes.open(ChatPaneKind.Changes, title = "Changes") }
                                    else null,
                            )
                            return@items
                        }
                        val group = (entry as TranscriptEntry.Group).group
                        if (group.agents) {
                            AgentsView(
                                group,
                                live = workspace.activeTurnId != null && groups.indexOf(group) > lastUser,
                                client = workspace.paneClient.takeIf { workspace.connected },
                            )
                            return@items
                        }
                        if (group.isActivity) {
                            ToolActivityGroup(
                                group,
                                live =
                                    group.hasRunningTool ||
                                        (workspace.activeTurnId != null && group == lastGroup),
                                client = workspace.paneClient,
                                since = turnStart.takeIf { groups.indexOf(group) > lastUser },
                                intern = coordinator != null,
                            )
                            return@items
                        }
                        val message = group.rows[0].message
                        MessageRow(
                            message,
                            onAttachment = { ref ->
                                workspace.openAttachment(ref, message.sessionId)
                            },
                            responded = message.id in workspace.respondedUi,
                            onRespond =
                                if (workspace.source != null && workspace.inputsReady)
                                    { text -> workspace.respondToUi(message, text) }
                                else null,
                            uiDraft = workspace.uiDrafts[message.id].orEmpty(),
                            onUiDraftChange = { name, value ->
                                workspace.updateUiDraft(message, name, value)
                            },
                            below = {
                                val id = message.content.text("_entryId") ?: message.id
                                workspace.noteUnder(id)?.let { MessageNote(it) }
                                workspace.endedUnrun(id)?.let { EndedNote(workspace, it) }
                            },
                        )
                    }
                    if (hasEarlier)
                        item(key = "older") {
                            // The spinner takes the text's place, so the messages below don't move.
                            Box(
                                Modifier.fillMaxWidth().height(40.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                if (workspace.paging)
                                    CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                                else
                                    TextButton(onClick = ::showEarlier) {
                                        Text(
                                            "Show earlier messages",
                                            style = MaterialTheme.typography.labelMedium,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        )
                                    }
                            }
                        }
                }
                if (untouched != null && !preparing)
                    InternChatEmpty(untouched, Modifier.align(Alignment.Center))
                // Messages dissolve into the header and toward the composer.
                Box(
                    Modifier.align(Alignment.TopCenter)
                        .fillMaxWidth()
                        .height(24.dp)
                        .background(
                            Brush.verticalGradient(
                                listOf(surface.copy(alpha = .92f), surface.copy(alpha = .74f), surface.copy(alpha = 0f))
                            )
                        )
                )
                Box(
                    Modifier.align(Alignment.BottomCenter)
                        .fillMaxWidth()
                        .height(28.dp)
                        .background(
                            Brush.verticalGradient(
                                listOf(surface.copy(alpha = 0f), surface.copy(alpha = .72f), surface.copy(alpha = .85f))
                            )
                        )
                )
                // Only once the reader has scrolled away from the latest message.
                androidx.compose.animation.AnimatedVisibility(
                    !follow && !following.atLatest && entries.isNotEmpty(),
                    Modifier.align(Alignment.BottomCenter).padding(bottom = 12.dp),
                    enter = fadeIn() + scaleIn(initialScale = .85f),
                    exit = fadeOut() + scaleOut(targetScale = .85f),
                ) {
                    Surface(
                        onClick = { scope.launch { following.toLatest() } },
                        shape = CircleShape,
                        color = MaterialTheme.colorScheme.surfaceContainerHigh,
                        shadowElevation = 4.dp,
                        modifier = Modifier.size(40.dp),
                    ) {
                        Box(contentAlignment = Alignment.Center) {
                            Icon(ZuseIcons.ArrowDown, "Scroll to latest message", Modifier.size(18.dp))
                        }
                    }
                }
            }
}

/** How a settled turn ends: the files it changed, then quiet actions and how long it took. */
@Composable
private fun TurnFooterRow(footer: TurnFooter, openChanges: (() -> Unit)?) {
    val clipboard = LocalClipboardManager.current
    val context = LocalContext.current
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Column(Modifier.fillMaxWidth().padding(bottom = 6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (footer.changes.isNotEmpty()) TurnChangesCard(footer, openChanges)
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.offset(x = if (footer.text.isEmpty()) 0.dp else (-8).dp)) {
            if (footer.text.isNotEmpty()) {
                var copied by remember { mutableStateOf(false) }
                LaunchedEffect(copied) {
                    if (copied) {
                        delay(1_500)
                        copied = false
                    }
                }
                IconButton(
                    onClick = {
                        clipboard.setText(androidx.compose.ui.text.AnnotatedString(footer.text))
                        copied = true
                    },
                    modifier = Modifier.size(30.dp),
                ) {
                    Icon(
                        if (copied) ZuseIcons.Check else ZuseIcons.Copy,
                        if (copied) "Copied" else "Copy reply",
                        Modifier.size(13.dp),
                        tint = muted.copy(alpha = .7f),
                    )
                }
                IconButton(
                    onClick = {
                        val send =
                            android.content.Intent(android.content.Intent.ACTION_SEND)
                                .setType("text/plain")
                                .putExtra(android.content.Intent.EXTRA_TEXT, footer.text)
                        context.startActivity(android.content.Intent.createChooser(send, null))
                    },
                    modifier = Modifier.size(30.dp),
                ) {
                    Icon(ZuseIcons.Upload, "Share reply", Modifier.size(13.dp), tint = muted.copy(alpha = .7f))
                }
            }
            val time =
                footer.finishedAt?.let {
                    android.text.format.DateFormat.getTimeFormat(context).format(java.util.Date(it))
                }
            val meta = listOfNotNull(footer.worked, time).joinToString(" · ")
            if (meta.isNotEmpty())
                Text(
                    meta,
                    Modifier.padding(start = if (footer.text.isEmpty()) 0.dp else 4.dp),
                    style = MaterialTheme.typography.labelMedium,
                    color = muted,
                    maxLines = 1,
                )
        }
    }
}

/** "calc.py  +5 −1" or "3 files changed  +12 −4", opening the computer's changes. */
@Composable
private fun TurnChangesCard(footer: TurnFooter, open: (() -> Unit)?) {
    val listLimit = 4
    val many = footer.changes.size > 1
    val title =
        if (many) "${footer.changes.size} files changed"
        else ToolPresentation.fileName(footer.changes[0].path)
    Surface(
        onClick = { open?.invoke() },
        enabled = open != null,
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.onSurface.copy(alpha = .045f),
        modifier =
            (if (many) Modifier.widthIn(max = 420.dp).fillMaxWidth() else Modifier).semantics(mergeDescendants = true) {
                contentDescription = "$title, ${footer.additions} lines added, ${footer.deletions} removed"
            },
    ) {
        Column {
            Row(
                Modifier.heightIn(min = 34.dp).padding(horizontal = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(ZuseIcons.Document, null, Modifier.size(13.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                Text(
                    title,
                    Modifier.weight(1f, fill = false),
                    style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.5.sp),
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.MiddleEllipsis,
                )
                PullRequestLineCounts(footer.additions, footer.deletions)
                if (open != null) {
                    if (many) Spacer(Modifier.weight(1f))
                    Icon(
                        ZuseIcons.AltArrowRight,
                        null,
                        Modifier.size(14.dp),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f),
                    )
                }
            }
            if (many) {
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                Column(Modifier.padding(horizontal = 12.dp, vertical = 4.dp)) {
                    footer.changes.take(listLimit).forEach { change ->
                        Row(Modifier.heightIn(min = 26.dp), verticalAlignment = Alignment.CenterVertically) {
                            Text(
                                ToolPresentation.fileName(change.path),
                                Modifier.weight(1f),
                                style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.5.sp),
                                fontFamily = FontFamily.Monospace,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.MiddleEllipsis,
                            )
                            PullRequestLineCounts(change.additions, change.deletions, 11.5.sp)
                        }
                    }
                    if (footer.changes.size > listLimit)
                        Text(
                            "${footer.changes.size - listLimit} more",
                            Modifier.heightIn(min = 24.dp),
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .7f),
                        )
                }
            }
        }
    }
}

/** A session beside the one in front: what it showed last, until it comes to the front. */
@Composable
private fun SessionSnapshot(workspace: WorkspaceViewModel, session: Session) {
    LaunchedEffect(session.id) { workspace.loadSessionPage(session.id) }
    val messages = workspace.sessionPages[session.id].orEmpty()
    val entries = remember(messages) { TranscriptTimeline.project(messages) }
    if (entries.isEmpty()) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            Text(
                session.title.ifBlank { "New session" },
                style = MaterialTheme.typography.titleMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        return
    }
    // Laid out from the bottom, so it shows the end of the conversation.
    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        reverseLayout = true,
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.Top),
        userScrollEnabled = false,
    ) {
        items(entries.asReversed(), key = { it.id }) { entry ->
            when (entry) {
                is TranscriptEntry.Footer -> TurnFooterRow(entry.footer, openChanges = null)
                is TranscriptEntry.Group -> {
                    val group = entry.group
                    when {
                        group.agents -> AgentsView(group, live = false, client = null)
                        group.isActivity -> ToolActivityGroup(group, live = false)
                        else -> MessageRow(group.rows[0].message)
                    }
                }
            }
        }
    }
}

/** A message's code and reference, for support: a tap copies it. */
@Composable
private fun SupportDetail(detail: String) {
    val clipboard = androidx.compose.ui.platform.LocalClipboardManager.current
    Text(
        detail,
        Modifier.padding(top = 2.dp, end = 4.dp).clickable(onClickLabel = "Copy") {
            clipboard.setText(androidx.compose.ui.text.AnnotatedString(detail))
        },
        style = MaterialTheme.typography.labelSmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        textAlign = androidx.compose.ui.text.style.TextAlign.End,
    )
}

/** The files of a message, under a bubble that doesn't say them. */
@Composable
private fun FilesNote(record: MessageRecord) {
    Text(
        record.filesNote ?: return,
        Modifier.padding(top = 4.dp, end = 4.dp),
        style = MaterialTheme.typography.labelSmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        textAlign = androidx.compose.ui.text.style.TextAlign.End,
    )
}

/** Under a message that never ran: its files, why, and what to do about it. */
@Composable
private fun EndedNote(workspace: WorkspaceViewModel, ended: MessageRecord) {
    Column(Modifier.fillMaxWidth().padding(top = 4.dp), horizontalAlignment = Alignment.End) {
        FilesNote(ended)
        MessageNotice(workspace, ended, Modifier)
    }
}

/** A message that ended without an answer, until somebody retries or dismisses it. */
@Composable
private fun MessageNotice(workspace: WorkspaceViewModel, notice: MessageRecord, modifier: Modifier = Modifier.fillMaxWidth()) {
    val enabled = notice.messageId !in workspace.actingOnQueue
    Column(modifier, horizontalAlignment = Alignment.End) {
        Text(
            notice.endText,
            Modifier.padding(end = 4.dp),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        SupportDetail(MessageCodes.reference(notice.outcomeCode, notice.messageId))
        // Dealt with: it only says what happened.
        if (!notice.noticeOpen && !notice.canRetry) return@Column
        JoinedButtons(Modifier.padding(top = 6.dp)) {
            JoinedButton(
                "Dismiss",
                if (notice.canRetry) Joined.Start else Joined.Alone,
                { workspace.settle(notice, retry = false) },
                enabled = enabled,
            )
            if (notice.canRetry)
                JoinedButton(
                    "Retry",
                    Joined.End,
                    { workspace.settle(notice, retry = true) },
                    tone = ButtonTone.Primary,
                    enabled = enabled,
                )
        }
    }
}

/**
 * A cloud chat's message on its way to the server: it shows as sent. Only when the server takes its
 * time does it say so, and offer to take the message back.
 */
@Composable
private fun SendingRow(workspace: WorkspaceViewModel, row: OutboxRow) {
    val slow by
        produceState(System.currentTimeMillis() - row.createdAt > 5_000, row.messageId) {
            delay((5_000 - (System.currentTimeMillis() - row.createdAt)).coerceAtLeast(0))
            value = true
        }
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.End) {
        LaunchMessage(row.text.ifBlank { "Attached files" })
        if (row.cancelling || slow)
            Text(
                if (row.cancelling) "Removing…" else "Not delivered yet. Trying again…",
                Modifier.padding(top = 4.dp, end = 4.dp),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        if (slow) SupportDetail(row.detail)
        if (slow && !row.cancelling)
            JoinedButtons(Modifier.padding(top = 6.dp)) {
                JoinedButton("Edit", Joined.Start, { workspace.rewriteSending(row) })
                JoinedButton("Remove", Joined.End, { workspace.removeSending(row) })
            }
    }
}

/** A message the server refused: its text is back in the composer, and this says why. */
@Composable
private fun RefusedRow(workspace: WorkspaceViewModel, row: OutboxRow) {
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.End) {
        Text(
            row.notSent.orEmpty(),
            Modifier.padding(top = 4.dp, end = 4.dp),
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.error,
        )
        SupportDetail(row.detail)
        JoinedButtons(Modifier.padding(top = 6.dp)) {
            JoinedButton("Dismiss", Joined.Alone, { workspace.dismissRefused(row.messageId) })
        }
    }
}

/** A message waiting on this phone for its computer: queued, refused (certainly not sent), or unconfirmed. */
@Composable
private fun PendingRow(workspace: WorkspaceViewModel, item: PendingMessage) {
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.End) {
        Surface(
            color = MaterialTheme.colorScheme.surfaceContainerHigh.copy(alpha = .6f),
            shape = RoundedCornerShape(16.dp, 4.dp, 16.dp, 16.dp),
            modifier = Modifier.widthIn(max = 520.dp),
        ) {
            Text(
                item.text,
                Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        val rejected = item.rejected
        Text(
            when {
                rejected != null -> "Not sent · $rejected"
                item.attempted -> "Delivery unconfirmed. Check the reply before sending again."
                item.followUp -> "Waiting to queue for after this turn"
                else -> "Waiting to send"
            },
            Modifier.padding(top = 4.dp, end = 4.dp),
            style = MaterialTheme.typography.labelSmall,
            color =
                if (rejected != null) MaterialTheme.colorScheme.error
                else MaterialTheme.colorScheme.onSurfaceVariant,
        )
        JoinedButtons(Modifier.padding(top = 6.dp)) {
            val retries = rejected != null || item.attempted
            JoinedButton(
                "Remove",
                if (retries) Joined.Start else Joined.Alone,
                { workspace.removePending(item.id) },
                enabled = !workspace.sending,
            )
            if (retries)
                JoinedButton(
                    if (rejected != null) "Try again" else "Retry same message",
                    Joined.End,
                    { workspace.flushOutbox(item.id) },
                    tone = ButtonTone.Primary,
                    enabled = workspace.synced && !workspace.sending,
                )
        }
    }
}

/**
 * Which chats the list shows, tucked into the search bar: an icon while showing active chats, and a
 * small label when another filter is on so the list never looks mysteriously short.
 */
@Composable
private fun ArchiveFilterButton(archive: ArchiveFilter, onArchive: (ArchiveFilter) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        Row(
            Modifier.heightIn(min = 40.dp)
                .clip(RoundedCornerShape(20.dp))
                .background(
                    if (archive != ArchiveFilter.Active)
                        MaterialTheme.colorScheme.surfaceContainerHighest
                    else Color.Transparent
                )
                .clickable(onClickLabel = "Choose which chats to show") { open = true }
                .semantics {
                    contentDescription =
                        when (archive) {
                            ArchiveFilter.Active -> "Showing active chats"
                            ArchiveFilter.Archived -> "Showing archived chats"
                            ArchiveFilter.All -> "Showing all chats"
                        }
                }
                .padding(horizontal = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (archive != ArchiveFilter.Active)
                Text(
                    archive.label,
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.onSurface,
                )
            Icon(
                ZuseIcons.SortVertical,
                null,
                Modifier.size(18.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        ZuseMenu(open, { open = false }) {
            MenuLabel("Show")
            MenuItem(
                "Active",
                ZuseIcons.ChatRoundLine,
                selected = archive == ArchiveFilter.Active,
            ) {
                onArchive(ArchiveFilter.Active)
            }
            MenuItem(
                "Archived",
                ZuseIcons.ArchiveMinimalistic,
                selected = archive == ArchiveFilter.Archived,
            ) {
                onArchive(ArchiveFilter.Archived)
            }
            MenuItem(
                "All chats",
                ZuseIcons.List,
                selected = archive == ArchiveFilter.All,
            ) {
                onArchive(ArchiveFilter.All)
            }
        }
    }
}

/** An archived chat: quieter, and tapping offers to bring it back rather than opening it. */
@Composable
private fun ArchivedChatRow(workspace: WorkspaceViewModel, row: ChatRow, tagged: Boolean) {
    var menu by remember { mutableStateOf(false) }
    val time = ChatList.relativeTime(row.activityAt)
    Box {
        Row(
            Modifier.fillMaxWidth()
                .padding(horizontal = 8.dp)
                .clip(RoundedCornerShape(12.dp))
                .clickable(onClickLabel = "Restore options", enabled = !workspace.chatActionBusy) {
                    menu = true
                }
                .semantics(mergeDescendants = true) {}
                .heightIn(min = 56.dp)
                .padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                ZuseIcons.ArchiveMinimalistic,
                null,
                Modifier.size(15.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .7f),
            )
            Text(
                row.title,
                Modifier.weight(1f),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (tagged)
                Text(
                    "Archived",
                    Modifier.background(
                            MaterialTheme.colorScheme.surfaceContainerHighest,
                            RoundedCornerShape(6.dp),
                        )
                        .padding(horizontal = 6.dp, vertical = 1.dp),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            if (time.isNotEmpty())
                Text(
                    time,
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
        }
        ZuseMenu(menu, { menu = false }) {
            MenuItem("Restore and open", ZuseIcons.ArchiveUpMinimalistic) {
                workspace.restoreChat(row, open = true)
            }
            MenuItem("Restore", ZuseIcons.ArchiveUpMinimalistic) { workspace.restoreChat(row, open = false) }
        }
    }
}

fun accessIcon(level: String): androidx.compose.ui.graphics.vector.ImageVector =
    when (level) {
        AccessLevel.AUTOMATIC -> ZuseIcons.AccessAuto
        AccessLevel.FULL -> ZuseIcons.AccessFull
        else -> ZuseIcons.AccessAsk
    }

/** A new cloud chat's first message, sent with the request that started it. */
@Composable
private fun LaunchMessage(text: String) {
    val user = remember(text) { TranscriptTimeline.userText(text) }
    user.report?.let {
        ReportLine(it)
        return
    }
    Column(
        Modifier.fillMaxWidth(),
        horizontalAlignment = Alignment.End,
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        MessageBadgeRow(user)
        if (user.text.isNotEmpty()) Surface(
            shape = RoundedCornerShape(18.dp),
            color = userMessageFill,
            contentColor = MaterialTheme.colorScheme.onSurface,
            modifier = Modifier.widthIn(max = 520.dp),
        ) {
            Text(
                user.text,
                Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                style = MaterialTheme.typography.bodyMedium,
            )
        }
    }
}

/** Under a new cloud chat's first message: its machine, then its agent, and a retry if it stopped. */
@Composable
private fun CloudStartupSteps(progress: CloudStartupProgress, onRetry: () -> Unit) {
    Column(
        Modifier.fillMaxWidth().semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite },
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        progress.steps.forEach { step ->
            ProgressStep(
                step.title,
                null,
                when (step.state) {
                    CloudStartupProgress.StepState.Done -> StepState.Done
                    CloudStartupProgress.StepState.Active ->
                        if (progress.failure == null) StepState.Active else StepState.Failed
                    CloudStartupProgress.StepState.Pending -> StepState.Pending
                    CloudStartupProgress.StepState.Failed -> StepState.Failed
                },
            )
        }
        progress.failure?.let {
            Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            if (progress.retry != null) FilledTonalButton(onRetry) { Text("Try again") }
        }
    }
}
