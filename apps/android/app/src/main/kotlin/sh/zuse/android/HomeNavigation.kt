package sh.zuse.android

import android.net.Uri
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import sh.zuse.core.*

internal enum class HomeTab(val title: String, val icon: ImageVector) {
    Chats("Chats", Icons.Outlined.ChatBubbleOutline),
    Interns("Interns", Icons.Outlined.Bolt),
    PRs("PRs", Icons.Outlined.MergeType),
    More("More", Icons.Outlined.PersonOutline),
    Search("Search", Icons.Outlined.Search),
}

/** The same five destinations as iPhone. Detail pages own their composer and hide this bar. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun HomePane(
    workspace: WorkspaceViewModel,
    showSelection: Boolean,
    onSettings: (String) -> Unit,
    openUri: (Uri) -> Unit,
    onComputers: () -> Unit,
    onPair: () -> Unit,
    onSignIn: () -> Unit,
    onNewChat: () -> Unit,
    onOpen: (ChatRow) -> Unit,
    layout: ShellLayout = ShellLayout.Phone,
) {
    var tab by rememberSaveable { mutableStateOf(HomeTab.Chats) }
    /** The tab search was opened from, which closing it returns to. */
    var beforeSearch by rememberSaveable { mutableStateOf(HomeTab.Chats) }
    val tablet = layout != ShellLayout.Phone
    var search by rememberSaveable { mutableStateOf("") }
    /** How deep the tab's own stack is; a pushed page owns the screen and hides the tab bar. */
    var depth by remember { mutableIntStateOf(0) }
    LaunchedEffect(tab) { depth = 0 }
    val typing = WindowInsets.isImeVisible
    val select = { next: HomeTab ->
        if (next == HomeTab.Search && tab != HomeTab.Search) beforeSearch = tab
        tab = next
    }
    Box(Modifier.fillMaxSize()) {
    Column(
        Modifier.fillMaxSize()
            // Lists end clear of the floating tab pill.
            .padding(bottom = if (tablet && depth == 0 && !typing) TabletBarClearance else 0.dp)
    ) {
        Box(Modifier.weight(1f)) {
            if (tab == HomeTab.Search && tablet)
                    InternStack(workspace, { depth = it }) { push ->
                        TabletSearch(
                            workspace,
                            search,
                            { search = it },
                            close = {
                                search = ""
                                tab = beforeSearch
                            },
                            openChat = onOpen,
                            openIssue = { push(InternRoute.Issue(it.internID, it.issue.id)) },
                            bottomPadding = 16.dp,
                        )
                    }
            else when (tab) {
                HomeTab.Chats,
                HomeTab.Search ->
                    Column {
                        if (tab == HomeTab.Search) {
                            NativeNavigationHeader("Search")
                            Surface(
                                color = MaterialTheme.colorScheme.surfaceContainerHigh,
                                shape = RoundedCornerShape(12.dp),
                                modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                            ) {
                                Row(
                                    Modifier.fillMaxWidth()
                                        .heightIn(min = 44.dp)
                                        .padding(start = 12.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Icon(
                                        Icons.Outlined.Search,
                                        null,
                                        Modifier.size(18.dp),
                                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                    BasicSearch(search, { search = it }, Modifier.weight(1f))
                                    if (search.isNotEmpty())
                                        SmallIcon(
                                            Icons.Outlined.Close,
                                            "Clear search",
                                            { search = "" },
                                        )
                                }
                            }
                        }
                        if (tab == HomeTab.Search && search.isBlank()) {
                            NativeEmptyState(
                                Icons.Outlined.Search,
                                "Search Zuse",
                                "Find chats by title, project or branch.",
                            )
                        } else
                            ChatsPane(
                                workspace,
                                showSelection,
                                { onSettings("home") },
                                onComputers,
                                onPair,
                                onSignIn,
                                onNewChat,
                                onOpen,
                                search = if (tab == HomeTab.Search) search else "",
                                showHeader = tab == HomeTab.Chats,
                            )
                    }
                HomeTab.More ->
                    InternStack(workspace, { depth = it }) { push ->
                        MoreHome(workspace, onSettings, onComputers, openUri, { push(InternRoute.Issues) }) {
                            workspace.archiveFilter = ArchiveFilter.Archived
                            workspace.loadArchivedChats()
                            tab = HomeTab.Chats
                        }
                    }
                HomeTab.Interns -> InternsTab(workspace, onPair, { depth = it }, outline = tablet)
                HomeTab.PRs -> PullRequestsTab(workspace, onPair) { depth = it }
            }
        }
        if (tab == HomeTab.Chats && !workspace.unconfigured) {
            Surface(
                onClick = onNewChat,
                modifier =
                    Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp).semantics {
                        contentDescription = "New chat"
                    },
                shape = RoundedCornerShape(26.dp),
                color = MaterialTheme.colorScheme.surfaceContainer,
                border = BorderStroke(.5.dp, MaterialTheme.colorScheme.outlineVariant),
                shadowElevation = 2.dp,
            ) {
                Row(
                    Modifier.heightIn(min = 50.dp).padding(horizontal = 16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(Icons.Outlined.Add, null, Modifier.size(20.dp))
                    Text(
                        "Ask anything",
                        Modifier.weight(1f).padding(start = 12.dp),
                        fontSize = 16.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
        if (depth == 0 && !tablet) NativeTabBar(tab, select)
    }
    if (tablet) TabletTabBarOverlay(workspace, tab, depth == 0, select)
    }
}

@Composable
internal fun NativeNavigationHeader(
    title: String,
    leading: @Composable () -> Unit = {},
    actions: @Composable () -> Unit = {},
) {
    Box(Modifier.fillMaxWidth().heightIn(min = 52.dp)) {
        Box(Modifier.align(Alignment.CenterStart).padding(start = 8.dp)) { leading() }
        Text(
            title,
            Modifier.align(Alignment.Center)
                .padding(horizontal = 60.dp, vertical = 14.dp)
                .semantics { heading() },
            fontSize = 17.sp,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Box(Modifier.align(Alignment.CenterEnd).padding(end = 8.dp)) { actions() }
    }
}

@Composable
internal fun NativeFilterChip(title: String, description: String? = null, onClick: () -> Unit) {
    Surface(
        onClick = onClick,
        modifier = Modifier.semantics { if (description != null) contentDescription = description },
        shape = CircleShape,
        color = MaterialTheme.colorScheme.onSurface.copy(alpha = .06f),
    ) {
        Row(
            Modifier.heightIn(min = 36.dp).padding(horizontal = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(title, fontSize = 13.sp, fontWeight = FontWeight.Medium)
            Icon(Icons.Outlined.ExpandMore, null, Modifier.size(14.dp))
        }
    }
}

@Composable
private fun NativeTabBar(selected: HomeTab, select: (HomeTab) -> Unit) {
    Surface(
        modifier =
            Modifier.padding(start = 12.dp, end = 12.dp, top = 4.dp, bottom = 8.dp).fillMaxWidth(),
        shape = RoundedCornerShape(32.dp),
        color = MaterialTheme.colorScheme.surfaceContainer,
        border = BorderStroke(.5.dp, MaterialTheme.colorScheme.outlineVariant),
        shadowElevation = 3.dp,
    ) {
        Row(
            Modifier.heightIn(min = 62.dp).padding(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            HomeTab.entries.forEach { tab ->
                val active = selected == tab
                Column(
                    Modifier.weight(1f)
                        .clip(RoundedCornerShape(28.dp))
                        .background(
                            if (active) MaterialTheme.colorScheme.onSurface.copy(alpha = .07f)
                            else Color.Transparent
                        )
                        .selectable(active, role = Role.Tab, onClick = { select(tab) })
                        .semantics { contentDescription = "${tab.title} tab" }
                        .padding(vertical = 7.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(3.dp),
                ) {
                    when (tab) {
                        HomeTab.Interns,
                        HomeTab.PRs ->
                            Icon(
                                androidx.compose.ui.res.painterResource(
                                    if (tab == HomeTab.Interns) R.drawable.ic_intern
                                    else R.drawable.ic_pull_request
                                ),
                                null,
                                Modifier.size(20.dp),
                                tint = MaterialTheme.colorScheme.onSurface,
                            )
                        else ->
                            Icon(
                                tab.icon,
                                null,
                                Modifier.size(20.dp),
                                tint = MaterialTheme.colorScheme.onSurface,
                            )
                    }
                    Text(
                        tab.title,
                        fontSize = 10.sp,
                        lineHeight = 12.sp,
                        fontWeight = if (active) FontWeight.SemiBold else FontWeight.Medium,
                    )
                }
            }
        }
    }
}

@Composable
internal fun NativeEmptyState(
    icon: ImageVector,
    title: String,
    detail: String,
    action: (@Composable () -> Unit)? = null,
) {
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 72.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(
            icon,
            null,
            Modifier.size(32.dp),
            tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .55f),
        )
        Text(title, fontSize = 20.sp, fontWeight = FontWeight.SemiBold)
        Text(
            detail,
            fontSize = 15.sp,
            lineHeight = 21.sp,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
        )
        action?.invoke()
    }
}

@Composable
private fun MoreHome(
    workspace: WorkspaceViewModel,
    settings: (String) -> Unit,
    computers: () -> Unit,
    openUri: (Uri) -> Unit,
    issues: () -> Unit,
    archived: () -> Unit,
) {
    val appearance = LocalNativeAppearance.current
    var appearanceMenu by remember { mutableStateOf(false) }
    var mascotMenu by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxSize()) {
        NativeNavigationHeader(
            "More",
            actions = { SmallIcon(Icons.Outlined.Settings, "Settings", { settings("home") }) },
        )
        Column(
            Modifier.verticalScroll(rememberScrollState()).padding(horizontal = 16.dp),
            verticalArrangement = Arrangement.spacedBy(20.dp),
        ) {
            MoreGroup {
                Row(
                    Modifier.fillMaxWidth()
                        .clickable { settings("account") }
                        .heightIn(min = 72.dp)
                        .padding(horizontal = 16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    AccountAvatar(workspace, 34.dp)
                    Column(Modifier.weight(1f)) {
                        Text(
                            if (workspace.signedIn)
                                workspace.account.displayName
                                    ?: workspace.account.email
                                    ?: "Zuse account"
                            else "Sign in",
                            fontSize = 17.sp,
                            fontWeight = FontWeight.Medium,
                        )
                        Text(
                            "Zuse Cloud and linked computers",
                            fontSize = 13.sp,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Icon(
                        Icons.Outlined.ChevronRight,
                        null,
                        Modifier.size(16.dp),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (workspace.signedIn) {
                    HorizontalDivider(
                        Modifier.padding(start = 50.dp),
                        thickness = .5.dp,
                        color = MaterialTheme.colorScheme.outlineVariant,
                    )
                    MoreLink(
                        Icons.Outlined.Business,
                        "Workspace",
                        { settings("workspace") },
                        value = workspace.account.workspace.title(workspace.account.displayName),
                    )
                }
            }
            MoreGroup {
                val waiting =
                    workspace.interns.interns.sumOf { intern ->
                        intern.issues.count { it.details.status == InternIssueStatus.NeedsYou }
                    }
                MoreLink(
                    Icons.Outlined.Adjust,
                    "Issues",
                    issues,
                    value = waiting.takeIf { it > 0 }?.let { "$it waiting" },
                )
                HorizontalDivider(
                    Modifier.padding(start = 50.dp),
                    thickness = .5.dp,
                    color = MaterialTheme.colorScheme.outlineVariant,
                )
                MoreLink(Icons.Outlined.Computer, "Computers", computers)
            }
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    "Settings",
                    Modifier.padding(start = 16.dp),
                    fontSize = 13.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                MoreGroup {
                    Box {
                        MoreLink(
                            Icons.Outlined.Contrast,
                            "Appearance",
                            { appearanceMenu = true },
                            value = appearance.value.replaceFirstChar(Char::uppercaseChar),
                        )
                        ZuseMenu(appearanceMenu, { appearanceMenu = false }, alignEnd = false) {
                            listOf("system", "light", "dark").forEach { value ->
                                MenuItem(
                                    value.replaceFirstChar(Char::uppercaseChar),
                                    Icons.Outlined.Contrast,
                                    selected = appearance.value == value,
                                ) {
                                    appearance.select(value)
                                }
                            }
                        }
                    }
                    HorizontalDivider(
                        Modifier.padding(start = 50.dp),
                        thickness = .5.dp,
                        color = MaterialTheme.colorScheme.outlineVariant,
                    )
                    Box {
                        MoreLink(
                            Icons.Outlined.Palette,
                            "Intern characters",
                            { mascotMenu = true },
                            value = if (appearance.mascots == "solid") "3D" else "Flat",
                        )
                        ZuseMenu(mascotMenu, { mascotMenu = false }, alignEnd = false) {
                            listOf("flat" to "Flat", "solid" to "3D").forEach { (value, label) ->
                                MenuItem(label, Icons.Outlined.Palette, selected = appearance.mascots == value) {
                                    appearance.selectMascots(value)
                                }
                            }
                        }
                    }
                    HorizontalDivider(
                        Modifier.padding(start = 50.dp),
                        thickness = .5.dp,
                        color = MaterialTheme.colorScheme.outlineVariant,
                    )
                    MoreLink(Icons.Outlined.Archive, "Archived chats", archived)
                    HorizontalDivider(
                        Modifier.padding(start = 50.dp),
                        thickness = .5.dp,
                        color = MaterialTheme.colorScheme.outlineVariant,
                    )
                    MoreLink(Icons.Outlined.PanTool, "Privacy", { settings("privacy") })
                    HorizontalDivider(
                        Modifier.padding(start = 50.dp),
                        thickness = .5.dp,
                        color = MaterialTheme.colorScheme.outlineVariant,
                    )
                    MoreLink(Icons.Outlined.HelpOutline, "Help", { settings("help") })
                    HorizontalDivider(
                        Modifier.padding(start = 50.dp),
                        thickness = .5.dp,
                        color = MaterialTheme.colorScheme.outlineVariant,
                    )
                    MoreLink(
                        Icons.Outlined.MailOutline,
                        "Contact support",
                        { openUri(Uri.parse("mailto:support@zuse.sh")) },
                    )
                }
            }
            MoreGroup {
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        Icons.Outlined.Info,
                        null,
                        Modifier.size(20.dp),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Text("Version", Modifier.weight(1f).padding(start = 14.dp), fontSize = 17.sp)
                    Text(
                        BuildConfig.VERSION_NAME,
                        fontSize = 15.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            Spacer(Modifier.height(12.dp))
        }
    }
}

@Composable
private fun MoreGroup(content: @Composable ColumnScope.() -> Unit) {
    Surface(shape = RoundedCornerShape(12.dp), color = MaterialTheme.colorScheme.surfaceContainer) {
        Column(content = content)
    }
}

@Composable
private fun MoreLink(icon: ImageVector, title: String, click: () -> Unit, value: String? = null) {
    Row(
        Modifier.fillMaxWidth()
            .clickable(onClick = click)
            .heightIn(min = 48.dp)
            .padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(title, Modifier.weight(1f).padding(start = 14.dp), fontSize = 17.sp)
        if (value != null)
            Text(
                value,
                Modifier.padding(end = 8.dp),
                fontSize = 15.sp,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        Icon(
            Icons.Outlined.ChevronRight,
            null,
            Modifier.size(16.dp),
            tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f),
        )
    }
}
