@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package sh.zuse.android

import android.net.Uri
import androidx.compose.foundation.*
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import sh.zuse.core.*

/** 28dp visible controls with compact tonal surfaces and a 44dp interactive row. */
@Composable
fun CompactField(
    label: String,
    value: String,
    onChange: (String) -> Unit,
    secret: Boolean = false,
    enabled: Boolean = true,
    placeholder: String? = null,
) {
    OutlinedTextField(
        value = value,
        onValueChange = onChange,
        label = { Text(label) },
        placeholder = placeholder?.let { text -> { Text(text) } },
        enabled = enabled,
        singleLine = true,
        modifier =
            Modifier.fillMaxWidth().padding(vertical = 4.dp).semantics {
                contentDescription = label
            },
        shape = RoundedCornerShape(12.dp),
        keyboardOptions =
            androidx.compose.foundation.text.KeyboardOptions(
                keyboardType =
                    if (secret) androidx.compose.ui.text.input.KeyboardType.Password
                    else androidx.compose.ui.text.input.KeyboardType.Text,
                autoCorrectEnabled = false,
            ),
        visualTransformation =
            if (secret) PasswordVisualTransformation() else VisualTransformation.None,
    )
}

@Composable
fun CompactAction(label: String, enabled: Boolean = true, onClick: () -> Unit) {
    JoinedButton(
        label,
        Joined.Alone,
        onClick,
        Modifier.heightIn(min = 48.dp),
        tone = ButtonTone.Primary,
        enabled = enabled,
    )
}

@Composable
fun SettingsSheet(
    workspace: WorkspaceViewModel,
    openUri: (Uri) -> Unit,
    onCloud: () -> Unit,
    onComputers: () -> Unit,
    onClose: () -> Unit,
    initialPage: String = "home",
) {
    var page by rememberSaveable { mutableStateOf(initialPage) }
    // Delete account opens from Account or Privacy and goes back there.
    var deleteFrom by rememberSaveable { mutableStateOf("account") }
    val back = { page = if (page == "delete-account") deleteFrom else "home" }
    val deleting = workspace.deletingAccount
    // Once the account is gone, its delete page has nothing left to show.
    LaunchedEffect(workspace.signedIn) {
        if (!workspace.signedIn && page in listOf("delete-account", "workspace")) page = "account"
    }
    ModalBottomSheet(
        onDismissRequest = { if (!workspace.deletingAccount) onClose() },
        sheetMaxWidth = 600.dp,
        sheetState =
            rememberModalBottomSheetState(
                skipPartiallyExpanded = true,
                confirmValueChange = { it != SheetValue.Hidden || !workspace.deletingAccount },
            ),
        containerColor = groupedBackground, contentColor = MaterialTheme.colorScheme.onSurface,
        dragHandle = { SheetHandle() },
        properties =
            ModalBottomSheetProperties(
                shouldDismissOnBackPress = !deleting && (page == "home" || page == initialPage)
            ),
    ) {
        androidx.activity.compose.BackHandler(deleting || (page != "home" && page != initialPage)) {
            if (!deleting) back()
        }
        Column(
            Modifier.fillMaxWidth()
                .heightIn(
                    max =
                        androidx.compose.ui.platform.LocalConfiguration.current.screenHeightDp.dp *
                            .92f
                )
        ) {
            PaneHeader(
                settingsTitle(page),
                leading = {
                    if (page != "home" && !deleting)
                        RoundIconButton(ZuseIcons.ArrowLeft, "Back", back)
                },
                actions = {
                    if (!deleting) RoundIconButton(ZuseIcons.Close, "Close settings", onClose, size = 32.dp)
                },
            )
            androidx.compose.animation.AnimatedContent(
                page,
                transitionSpec = {
                    val forward = targetState != "home"
                    (androidx.compose.animation.slideInHorizontally(androidx.compose.animation.core.tween(220)) {
                            if (forward) it / 6 else -it / 6
                        } + androidx.compose.animation.fadeIn(androidx.compose.animation.core.tween(220)))
                        .togetherWith(androidx.compose.animation.fadeOut(androidx.compose.animation.core.tween(120)))
                },
                label = "settings page",
                modifier = Modifier.weight(1f, fill = false),
            ) { current ->
                Column(
                    Modifier.fillMaxWidth()
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 16.dp)
                        .padding(bottom = 24.dp)
                        .imePadding(),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    workspace.error?.let {
                        Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                    }
                    if (current == "home") SettingsHome(workspace, openUri, onCloud, onComputers, onClose) { page = it }
                    else
                        SettingsPage(
                            workspace,
                            openUri,
                            current,
                            onCloud,
                            onComputers,
                            onOpenLead = {
                                onClose()
                                workspace.interns.openConversation(it)
                            },
                        ) { from ->
                            deleteFrom = from
                            page = "delete-account"
                        }
                }
            }
        }
    }
}

/** The title of a settings page. */
internal fun settingsTitle(page: String): String =
    when (page) {
        "home" -> "Settings"
        "account" -> "Account"
        "workspace" -> "Workspace"
        "tailscale" -> "Built-in Tailscale"
        "usage" -> "Usage"
        "privacy" -> "Privacy"
        "progress" -> "Live progress"
        "widgets" -> "Widgets"
        "delete-account" -> "Delete account"
        "experimental" -> "Experimental"
        else -> "Help"
    }

/** One settings page below the list; [deleteAccount] opens Delete account from the page named. */
@Composable
internal fun SettingsPage(
    workspace: WorkspaceViewModel,
    openUri: (Uri) -> Unit,
    page: String,
    onCloud: () -> Unit,
    onComputers: () -> Unit,
    onOpenLead: (Intern) -> Unit,
    deleteAccount: (from: String) -> Unit,
) {
    when (page) {
        "account" -> AccountPage(workspace, openUri, onCloud) { deleteAccount("account") }
        "workspace" -> WorkspacePage(workspace)
        "tailscale" -> TailscaleSettingsPage(openUri)
        "usage" -> UsagePage(workspace)
        "privacy" -> PrivacyPage(workspace, openUri) { deleteAccount("privacy") }
        "progress" -> ProgressPage(workspace.progress, workspace.signedIn)
        "widgets" -> WidgetsPage(workspace.homeWidgets)
        "delete-account" -> DeleteAccountPage(workspace)
        "experimental" -> ExperimentalPage(workspace, onOpenLead)
        else -> HelpPage(openUri, onComputers)
    }
}

@Composable
internal fun TailscaleSettingsPage(openUri: (Uri) -> Unit) {
    Text(
        "Connect directly over your tailnet without installing the Tailscale app. Runs in-app so your normal VPN can stay on.",
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    var connecting by rememberSaveable { mutableStateOf(false) }
    var autoOpenedUrl by rememberSaveable { mutableStateOf<String?>(null) }
    val authUrl = TailnetController.status.authUrl?.takeIf { it.isNotBlank() }
    LaunchedEffect(connecting, authUrl, TailnetController.status.isRunning, TailnetController.enabled) {
        if (TailnetController.status.isRunning || !TailnetController.enabled) {
            connecting = false
            autoOpenedUrl = null
        } else if (connecting && authUrl != null && autoOpenedUrl != authUrl) {
            autoOpenedUrl = authUrl
            openUri(Uri.parse(authUrl))
        }
    }
    Group {
        Row(
            Modifier.fillMaxWidth()
                .toggleable(
                    value = TailnetController.enabled,
                    enabled = !TailnetController.busy,
                    role = Role.Switch,
                    onValueChange = { on ->
                        connecting = on
                        if (!on) autoOpenedUrl = null
                        TailnetController.updateEnabled(on)
                    },
                )
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f)) {
                Text("Tailscale", style = MaterialTheme.typography.bodyLarge)
                Text(
                    when {
                        !TailnetController.enabled -> "Off"
                        TailnetController.status.isRunning ->
                            listOfNotNull(
                                TailnetController.status.loginName,
                                TailnetController.status.dnsName
                                    ?: TailnetController.status.ips.firstOrNull(),
                            ).joinToString(" · ").ifBlank { "Connected" }
                        TailnetController.status.needsLogin -> "Finish connecting in your browser…"
                        TailnetController.status.state == "needs_approval" -> "Waiting for admin approval"
                        else -> "Connecting…"
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Switch(
                checked = TailnetController.enabled,
                enabled = !TailnetController.busy,
                onCheckedChange = null,
            )
        }
    }
    if (TailnetController.enabled && !TailnetController.status.isRunning && authUrl != null) {
        OutlinedButton(onClick = { openUri(Uri.parse(authUrl)) }, modifier = Modifier.fillMaxWidth()) {
            Text("Open browser")
        }
    }
    if (TailnetController.enabled && TailnetController.status.isRunning) {
        OutlinedButton(onClick = { TailnetController.logout() }, modifier = Modifier.fillMaxWidth()) {
            Text("Sign out of Tailscale")
        }
    }
    TailnetController.error?.let { err ->
        Text(err, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
    }
}

@Composable
internal fun SectionHeader(text: String) {
    Text(
        text,
        Modifier.padding(start = 4.dp, top = 8.dp).semantics { heading() },
        style = MaterialTheme.typography.labelLarge,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

@Composable
private fun Avatar(workspace: WorkspaceViewModel, size: androidx.compose.ui.unit.Dp) =
    AccountAvatar(workspace, size)

@Composable
internal fun SettingsHome(
    workspace: WorkspaceViewModel,
    openUri: (Uri) -> Unit,
    onCloud: () -> Unit,
    onComputers: () -> Unit,
    onClose: () -> Unit,
    go: (String) -> Unit,
) {
    val account = workspace.account
    // Profile
    Group {
        Row(
            Modifier.fillMaxWidth().clickable(role = Role.Button) { go("account") }.padding(16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Avatar(workspace, 48.dp)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    if (workspace.signedIn) account.displayName ?: account.email ?: "Zuse account"
                    else "Not signed in",
                    style = MaterialTheme.typography.titleMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    if (workspace.signedIn) account.email?.takeIf { account.displayName != null } ?: "Zuse Cloud and linked computers"
                    else "Sign in for Zuse Cloud and computers linked to your account",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (!workspace.signedIn)
                JoinedButton("Sign in", Joined.Alone, { workspace.signIn(openUri) }, Modifier.width(96.dp))
            else
                Icon(ZuseIcons.AltArrowRight, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }

    if (workspace.signedIn)
        Group {
            NavRow(ZuseIcons.AutomationTemplates, "Workspace", account.workspace.title(account.displayName)) { go("workspace") }
        }

    SectionHeader("Computers")
    val computers = workspace.places.filter { it.first != WorkspaceViewModel.CLOUD_PLACE }
    Group {
        computers.take(3).forEach { (key, name) ->
            val device = workspace.deviceFor(key)
            ComputerRow(
                name,
                workspace.computerStatus(key),
                tag = if (device?.ssh != null) "SSH" else if (key.startsWith("computer:")) "Account" else null,
                current = workspace.currentPlace == key,
                onClick = onComputers,
            )
        }
        NavRow(
            if (computers.isEmpty()) ZuseIcons.Plus else ZuseIcons.Monitor,
            if (computers.isEmpty()) "Add computer" else "Manage computers",
            if (computers.isEmpty()) "Scan a code, paste a link or use SSH"
            else if (computers.size > 3) "${computers.size} computers" else null,
            onClick = onComputers,
        )
        NavRow(ZuseIcons.Analytics, "Usage", "Tokens and estimated cost") { go("usage") }
        NavRow(
            ZuseIcons.KeyMinimalistic,
            "Tailscale",
            when {
                !TailnetController.enabled -> "Off"
                TailnetController.status.isRunning ->
                    TailnetController.status.dnsName
                        ?: TailnetController.status.ips.firstOrNull()
                        ?: "Connected"
                TailnetController.status.needsLogin -> "Finish connecting in browser…"
                TailnetController.status.state == "needs_approval" -> "Waiting for approval"
                else -> "Connecting…"
            },
        ) {
            go("tailscale")
        }
    }

    SectionHeader("About")
    Group {
        NavRow(ZuseIcons.MagicStick3, "Experimental", "Features still in development") { go("experimental") }
        NavRow(ZuseIcons.AutomationSecurity, "Privacy", "Sharing with AI services") { go("privacy") }
        NavRow(ZuseIcons.StatusQuestion, "Help", "Connecting computers, Tailscale and SSH") { go("help") }
        NavRow(ZuseIcons.AutomationMail, "Contact support", chevron = false) {
            openUri(Uri.parse("mailto:support@zuse.sh"))
        }
        GroupedRow("Version", ZuseIcons.InfoCircle, value = BuildConfig.VERSION_NAME)
    }
}

/** The account's workspaces, to pick the one whose cloud chats the app shows. */
@Composable
private fun WorkspacePage(workspace: WorkspaceViewModel) {
    LaunchedEffect(Unit) { workspace.refreshWorkspaces() }
    val account = workspace.account
    val rows = workspace.accountWorkspaces.ifEmpty { listOf(account.workspace) }
    Group {
        rows.forEach { row ->
            val selected = row.id == account.workspace.id
            Row(
                Modifier.fillMaxWidth()
                    .selectable(selected, role = Role.RadioButton) { workspace.selectWorkspace(row) }
                    .heightIn(min = 56.dp)
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        row.title(account.displayName ?: account.email),
                        style = MaterialTheme.typography.bodyLarge,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        row.subtitle,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (selected) Icon(ZuseIcons.Check, null, Modifier.size(20.dp))
            }
        }
    }
    Text(
        workspace.workspacesProblem
            ?: "Cloud chats, repositories and agents belong to a workspace. Your computers stay connected in all of them. Create workspaces and invite people in Zuse on your computer.",
        Modifier.padding(horizontal = 4.dp),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

@Composable
private fun AccountPage(
    workspace: WorkspaceViewModel,
    openUri: (Uri) -> Unit,
    onCloud: () -> Unit,
    onDeleteAccount: () -> Unit,
) {
    val account = workspace.account
    var confirmSignOut by remember { mutableStateOf(false) }
    Column(
        Modifier.fillMaxWidth().padding(top = 8.dp, bottom = 4.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Avatar(workspace, 72.dp)
        Text(
            if (workspace.signedIn) account.displayName ?: "Zuse account" else "Sign in to Zuse",
            Modifier.padding(top = 8.dp),
            style = MaterialTheme.typography.titleLarge,
        )
        Text(
            if (workspace.signedIn) account.email ?: "Signed in"
            else "One account for Zuse Cloud and every computer you link.",
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
        )
    }
    if (!workspace.signedIn) {
        Group {
            SettingsRow(ZuseIcons.Cloud, "Cloud chats", "Start chats on hosted computers, even when yours is off.", chevron = false)
            SettingsRow(ZuseIcons.Laptop, "Linked computers", "Reach computers linked with zuse link from anywhere.", chevron = false)
        }
        JoinedButton(
            "Sign in",
            Joined.Alone,
            { workspace.signIn(openUri) },
            Modifier.fillMaxWidth().heightIn(min = 48.dp),
            tone = ButtonTone.Primary,
            enabled = !workspace.cloudLoading,
            busy = workspace.cloudLoading,
        )
        Text(
            "By signing in you agree to the terms and privacy policy.",
            Modifier.fillMaxWidth(),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
        )
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.Center) {
            val linkColors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.onSurfaceVariant)
            TextButton(onClick = { openUri(ZusePages.terms) }, colors = linkColors) { Text("Terms") }
            TextButton(onClick = { openUri(ZusePages.privacy) }, colors = linkColors) { Text("Privacy policy") }
        }
        return
    }
    Group {
        NavRow(ZuseIcons.Cloud, "Zuse Cloud", "Start a chat that runs in the cloud", onClick = onCloud)
        NavRow(
            ZuseIcons.Refresh,
            if (workspace.cloudLoading) "Refreshing…" else "Refresh account",
            "Linked computers and cloud chats",
            chevron = false,
        ) {
            if (!workspace.cloudLoading) workspace.refreshCloud()
        }
    }
    Group {
        NavRow(ZuseIcons.Logout2, "Sign out", destructive = true, chevron = false) {
            confirmSignOut = true
        }
    }
    Group {
        NavRow(ZuseIcons.TrashBinMinimalistic, "Delete account", destructive = true, onClick = onDeleteAccount)
    }
    if (confirmSignOut)
        ZuseConfirm(
            "Sign out?",
            "Cloud chats and linked computers disappear from this phone until you sign in again. Paired computers stay.",
            "Sign out",
            onConfirm = {
                confirmSignOut = false
                workspace.signOut()
            },
            onDismiss = { confirmSignOut = false },
        )
}

@Composable
private fun HelpPage(openUri: (Uri) -> Unit, onComputers: () -> Unit) {
    Group {
        SettingsRow(ZuseIcons.Laptop, "Your computer", "Chats run on the computer you connect. Projects are its repositories.", chevron = false)
        SettingsRow(
            ZuseIcons.Wifi,
            "At home or away",
            "Zuse picks the fastest route: your Wi-Fi, Tailscale or Headscale, or SSH. Everything stays end-to-end encrypted.",
            chevron = false,
        )
        SettingsRow(ZuseIcons.Cloud, "Cloud chats", "A cloud workspace is a hosted computer running a repository and agent.", chevron = false)
    }
    SectionHeader("On a server or a computer without a screen")
    Group {
        CommandRow("zuse serve --lan")
        CommandRow("zuse pair --app")
    }
    SectionHeader("Reach it through your account")
    Group {
        CommandRow("zuse link")
    }
    Group {
        NavRow(ZuseIcons.Plus, "Add a computer", onClick = onComputers)
        NavRow(ZuseIcons.AutomationMail, "Contact support", chevron = false) {
            openUri(Uri.parse("mailto:support@zuse.sh"))
        }
    }
}

@Composable
fun SheetHandle() {
    Box(Modifier.fillMaxWidth().height(20.dp), contentAlignment = Alignment.Center) {
        Box(
            Modifier.size(28.dp, 3.dp)
                .background(
                    MaterialTheme.colorScheme.onSurface.copy(alpha = .18f),
                    RoundedCornerShape(2.dp),
                )
        )
    }
}


@Composable
internal fun SettingsRow(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    title: String,
    subtitle: String? = null,
    chevron: Boolean = true,
    onClick: (() -> Unit)? = null,
) = GroupedRow(title, icon, subtitle, chevron = chevron && onClick != null, onClick = onClick)


@Composable
fun CompactTabs(labels: List<String>, selected: Int, onSelect: (Int) -> Unit) {
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        labels.forEachIndexed { index, label ->
            Surface(
                shape = RoundedCornerShape(8.dp),
                color =
                    if (selected == index) MaterialTheme.colorScheme.secondaryContainer
                    else Color.Transparent,
                modifier =
                    Modifier.height(28.dp)
                        .clickable { onSelect(index) }
                        .semantics {
                            role = Role.Tab
                            this.selected = index == selected
                        },
            ) {
                Box(Modifier.padding(horizontal = 12.dp), contentAlignment = Alignment.Center) {
                    Text(
                        label,
                        style = MaterialTheme.typography.labelMedium,
                        color =
                            if (selected == index) MaterialTheme.colorScheme.onSurface
                            else MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
    }
}
