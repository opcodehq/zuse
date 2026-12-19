@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package sh.zuse.android

import android.net.Uri
import androidx.compose.foundation.*
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.HelpOutline
import androidx.compose.material.icons.outlined.*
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
    Button(
        onClick = onClick,
        enabled = enabled,
        modifier = Modifier.heightIn(min = 48.dp),
        contentPadding = PaddingValues(horizontal = 24.dp, vertical = 12.dp),
        shape = RoundedCornerShape(12.dp),
        colors =
            ButtonDefaults.buttonColors(
                containerColor = brandFill,
                contentColor = Color(0xFF17220B),
            ),
    ) {
        Text(label, style = MaterialTheme.typography.labelLarge)
    }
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
        containerColor = MaterialTheme.colorScheme.surface,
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
                        SmallIcon(Icons.AutoMirrored.Outlined.ArrowBack, "Back", back)
                },
                actions = {
                    if (!deleting) SmallIcon(Icons.Outlined.Close, "Close settings", onClose)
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
                        SettingsPage(workspace, openUri, current, onCloud, onComputers) { from ->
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
        "privacy" -> "Privacy"
        "delete-account" -> "Delete account"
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
    deleteAccount: (from: String) -> Unit,
) {
    when (page) {
        "account" -> AccountPage(workspace, openUri, onCloud) { deleteAccount("account") }
        "workspace" -> WorkspacePage(workspace)
        "tailscale" -> TailscaleSettingsPage(openUri)
        "privacy" -> PrivacyPage(workspace, openUri) { deleteAccount("privacy") }
        "delete-account" -> DeleteAccountPage(workspace)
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
    Group {
        Row(
            Modifier.fillMaxWidth()
                .toggleable(
                    value = TailnetController.enabled,
                    enabled = !TailnetController.busy,
                    role = Role.Switch,
                    onValueChange = { TailnetController.updateEnabled(it) },
                )
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f)) {
                Text("Built-in Tailscale", style = MaterialTheme.typography.bodyLarge)
                Text(
                    when {
                        !TailnetController.enabled -> "Off"
                        TailnetController.useSystemTailscale -> "Using system Tailscale app"
                        TailnetController.status.isRunning ->
                            listOfNotNull(
                                TailnetController.status.loginName,
                                TailnetController.status.dnsName
                                    ?: TailnetController.status.ips.firstOrNull(),
                            ).joinToString(" · ").ifBlank { "Connected" }
                        TailnetController.status.needsLogin -> "Sign in required"
                        TailnetController.status.state == "needs_approval" -> "Admin approval required"
                        else -> "Starting…"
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
        if (TailnetController.enabled) {
            InsetDivider()
            Row(
                Modifier.fillMaxWidth()
                    .toggleable(
                        value = TailnetController.useSystemTailscale,
                        enabled = !TailnetController.busy,
                        role = Role.Switch,
                        onValueChange = { TailnetController.updateUseSystemTailscale(it) },
                    )
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f)) {
                    Text("Use system Tailscale app", style = MaterialTheme.typography.bodyLarge)
                    Text(
                        "Route through the standalone Tailscale app instead of Zuse's built-in node.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(
                    checked = TailnetController.useSystemTailscale,
                    enabled = !TailnetController.busy,
                    onCheckedChange = null,
                )
            }
        }
    }
    TailnetController.status.authUrl?.takeIf { it.isNotBlank() }?.let { authUrl ->
        Button(onClick = { openUri(Uri.parse(authUrl)) }, modifier = Modifier.fillMaxWidth()) {
            Text("Sign in to Tailscale")
        }
    }
    if (TailnetController.enabled && !TailnetController.useSystemTailscale && TailnetController.status.isRunning) {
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
    Surface(
        onClick = { go("account") },
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surfaceContainer,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            Modifier.padding(16.dp),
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
                FilledTonalButton(onClick = { workspace.signIn(openUri) }, shape = RoundedCornerShape(12.dp)) {
                    Text("Sign in")
                }
            else
                Icon(Icons.Outlined.ChevronRight, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }

    if (workspace.signedIn)
        Group {
            NavRow(Icons.Outlined.Business, "Workspace", account.workspace.title(account.displayName)) { go("workspace") }
        }

    SectionHeader("Computers")
    val computers = workspace.places.filter { it.first != WorkspaceViewModel.CLOUD_PLACE }
    Group {
        computers.take(3).forEachIndexed { index, (key, name) ->
            if (index > 0) InsetDivider()
            val device = workspace.deviceFor(key)
            ComputerRow(
                name,
                workspace.computerStatus(key),
                tag = if (device?.ssh != null) "SSH" else if (key.startsWith("computer:")) "Account" else null,
                current = workspace.currentPlace == key,
                onClick = onComputers,
            )
        }
        if (computers.isNotEmpty()) InsetDivider()
        NavRow(
            if (computers.isEmpty()) Icons.Outlined.Add else Icons.Outlined.Devices,
            if (computers.isEmpty()) "Add computer" else "Manage computers",
            if (computers.isEmpty()) "Scan a code, paste a link or use SSH"
            else if (computers.size > 3) "${computers.size} computers" else null,
            onClick = onComputers,
        )
        InsetDivider()
        NavRow(
            Icons.Outlined.VpnKey,
            "Built-in Tailscale",
            when {
                !TailnetController.enabled -> "Off · no separate app needed"
                TailnetController.useSystemTailscale -> "Using system Tailscale app"
                TailnetController.status.isRunning ->
                    TailnetController.status.dnsName
                        ?: TailnetController.status.ips.firstOrNull()
                        ?: "Connected"
                TailnetController.status.needsLogin -> "Sign in required"
                TailnetController.status.state == "needs_approval" -> "Admin approval required"
                else -> "Starting…"
            },
        ) {
            go("tailscale")
        }
    }

    SectionHeader("About")
    Group {
        NavRow(Icons.Outlined.PanTool, "Privacy", "Sharing with AI services") { go("privacy") }
        InsetDivider()
        NavRow(Icons.AutoMirrored.Outlined.HelpOutline, "Help", "Connecting computers, Tailscale and SSH") { go("help") }
        InsetDivider()
        NavRow(Icons.Outlined.MailOutline, "Contact support", chevron = false) {
            openUri(Uri.parse("mailto:support@zuse.sh"))
        }
        InsetDivider()
        Row(
            Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Icon(Icons.Outlined.Info, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            Text("Version", Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
            Text(
                BuildConfig.VERSION_NAME,
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

/** The account's workspaces, to pick the one whose cloud chats the app shows. */
@Composable
private fun WorkspacePage(workspace: WorkspaceViewModel) {
    LaunchedEffect(Unit) { workspace.refreshWorkspaces() }
    val account = workspace.account
    val rows = workspace.accountWorkspaces.ifEmpty { listOf(account.workspace) }
    Group {
        rows.forEachIndexed { index, row ->
            if (index > 0) InsetDivider()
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
                if (selected) Icon(Icons.Outlined.Check, null, Modifier.size(20.dp))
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
            SettingsRow(Icons.Outlined.CloudQueue, "Cloud chats", "Start chats on hosted computers, even when yours is off.", chevron = false)
            InsetDivider()
            SettingsRow(Icons.Outlined.Laptop, "Linked computers", "Reach computers linked with zuse link from anywhere.", chevron = false)
        }
        Button(
            onClick = { workspace.signIn(openUri) },
            enabled = !workspace.cloudLoading,
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
            shape = RoundedCornerShape(12.dp),
            colors = ButtonDefaults.buttonColors(containerColor = brandFill, contentColor = Color(0xFF17220B)),
        ) {
            Text("Sign in")
        }
        Text(
            "By signing in you agree to the terms and privacy policy.",
            Modifier.fillMaxWidth(),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
        )
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.Center) {
            TextButton(onClick = { openUri(ZusePages.terms) }) { Text("Terms") }
            TextButton(onClick = { openUri(ZusePages.privacy) }) { Text("Privacy policy") }
        }
        return
    }
    Group {
        NavRow(Icons.Outlined.CloudQueue, "Zuse Cloud", "Start a chat that runs in the cloud", onClick = onCloud)
        InsetDivider()
        NavRow(
            Icons.Outlined.Refresh,
            if (workspace.cloudLoading) "Refreshing…" else "Refresh account",
            "Linked computers and cloud chats",
            chevron = false,
        ) {
            if (!workspace.cloudLoading) workspace.refreshCloud()
        }
    }
    Group {
        NavRow(Icons.Outlined.Logout, "Sign out", destructive = true, chevron = false) {
            confirmSignOut = true
        }
    }
    Group {
        NavRow(Icons.Outlined.Delete, "Delete account", destructive = true, onClick = onDeleteAccount)
    }
    if (confirmSignOut)
        AlertDialog(
            onDismissRequest = { confirmSignOut = false },
            title = { Text("Sign out?") },
            text = { Text("Cloud chats and linked computers disappear from this phone until you sign in again. Paired computers stay.") },
            confirmButton = {
                TextButton(onClick = {
                    confirmSignOut = false
                    workspace.signOut()
                }) {
                    Text("Sign out", color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = { TextButton(onClick = { confirmSignOut = false }) { Text("Cancel") } },
        )
}

@Composable
private fun HelpPage(openUri: (Uri) -> Unit, onComputers: () -> Unit) {
    Group {
        SettingsRow(Icons.Outlined.Laptop, "Your computer", "Chats run on the computer you connect. Projects are its repositories.", chevron = false)
        InsetDivider()
        SettingsRow(
            Icons.Outlined.Wifi,
            "At home or away",
            "Zuse picks the fastest route: your Wi-Fi, Tailscale or Headscale, or SSH. Everything stays end-to-end encrypted.",
            chevron = false,
        )
        InsetDivider()
        SettingsRow(Icons.Outlined.CloudQueue, "Cloud chats", "A cloud workspace is a hosted computer running a repository and agent.", chevron = false)
    }
    SectionHeader("On a server or a computer without a screen")
    CommandChip("zuse serve --lan")
    CommandChip("zuse pair --app")
    SectionHeader("Reach it through your account")
    CommandChip("zuse link")
    Spacer(Modifier.height(4.dp))
    CompactAction("Add a computer", onClick = onComputers)
    TextButton(onClick = { openUri(Uri.parse("mailto:support@zuse.sh")) }) { Text("Contact support") }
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
) {
    Row(
        Modifier.fillMaxWidth()
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
            .heightIn(min = 68.dp)
            .padding(horizontal = 20.dp, vertical = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(icon, null, Modifier.size(19.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyMedium)
            if (subtitle != null)
                Text(
                    subtitle,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = if (onClick == null) 3 else 1,
                    overflow = TextOverflow.Ellipsis,
                )
        }
        if (chevron && onClick != null)
            Icon(
                Icons.Outlined.ChevronRight,
                null,
                Modifier.size(16.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
    }
}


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
