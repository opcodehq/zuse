@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package sh.zuse.android

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedContent
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonElement
import sh.zuse.core.*

/**
 * A new chat in the chat screen itself. Nothing is created until the first message is sent; then
 * this screen becomes that chat. Where it runs, its project and where it works sit as chips above
 * the composer; the composer's "+" adds files and sets permissions. Every choice starts from the
 * last new chat's, checked against what this computer offers.
 */
@Composable
fun NewChatPane(
    workspace: WorkspaceViewModel,
    showBack: Boolean,
    onBack: () -> Unit,
) {
    // Where the last chat ran, or the only place there is.
    var cloud by remember {
        mutableStateOf(
            workspace.signedIn &&
                (NewChatMemory.choices.cloud ||
                    workspace.newChatStartsInCloud ||
                    (workspace.devices.isEmpty() && workspace.computers.isEmpty() && workspace.source == null))
        )
    }
    val where: @Composable () -> Unit = {
        WhereChip(workspace, cloud && workspace.signedIn, enabled = !workspace.busy) { toCloud, key ->
            cloud = toCloud
            NewChatMemory.update { it.copy(cloud = toCloud) }
            if (!toCloud && key == null) workspace.prepareNewChat()
            // Opening the computer already in use would only reconnect it.
            if (!toCloud && key != null && key != workspace.currentPlace) workspace.targetFor(key)?.let(workspace::connect)
        }
    }
    // Another workspace has its own repositories and agents, so the choices start over.
    if (cloud && workspace.signedIn)
        key(workspace.account.cloudIdentity) { CloudLaunchPane(workspace, showBack, onBack, where) }
    else ComputerNewChat(workspace, showBack, onBack, where)
}

/** Where a new chat runs: Zuse Cloud, or one of the computers. */
@Composable
private fun WhereChip(
    workspace: WorkspaceViewModel,
    cloud: Boolean,
    enabled: Boolean,
    choose: (cloud: Boolean, place: String?) -> Unit,
) {
    val places = workspace.places
    if (places.size <= 1 && !cloud) return
    var open by remember { mutableStateOf(false) }
    Box {
        SetupChip(
            if (cloud) ZuseIcons.Cloud else ZuseIcons.Monitor,
            if (cloud) "Cloud" else workspace.sourceLabel,
            enabled = enabled,
            label = "Run on",
        ) {
            open = true
        }
        ZuseMenu(open, { open = false }, alignEnd = false, minWidth = 220.dp) {
            if (workspace.signedIn)
                MenuItem("Cloud", ZuseIcons.Cloud, selected = cloud) {
                    open = false
                    choose(true, null)
                }
            val computers = places.filter { it.first != WorkspaceViewModel.CLOUD_PLACE }
            if (computers.isNotEmpty()) MenuDivider()
            computers.forEach { (key, name) ->
                MenuItem(name, ZuseIcons.Monitor, selected = !cloud && key == workspace.currentPlace) {
                    open = false
                    choose(false, key)
                }
            }
        }
    }
}

@Composable
private fun ComputerNewChat(
    workspace: WorkspaceViewModel,
    showBack: Boolean,
    onBack: () -> Unit,
    where: @Composable () -> Unit,
) {
    val memory = NewChatMemory.choices
    var agent by remember { mutableStateOf(memory.agent.orEmpty()) }
    var model by remember { mutableStateOf(memory.model.orEmpty()) }
    var options by remember { mutableStateOf<Map<String, String>>(emptyMap()) }
    var access by remember { mutableStateOf(memory.access ?: AccessLevel.ASK) }
    var plan by remember { mutableStateOf(false) }
    var branch by remember { mutableStateOf<Branch?>(null) }
    val projectId = workspace.selectedProject?.id
    val place = workspace.currentPlace
    // Without a project only working locally is possible; a project starts from its last choice.
    var mode by remember(projectId) { mutableStateOf(workspace.checkoutMode(projectId)) }
    val modes = CheckoutMode.available(projectId)
    var sheet by remember { mutableStateOf<String?>(null) }
    val preview = BuildConfig.DEBUG && workspace.selectedSession?.id == "preview-session"
    val places = workspace.places
    val input = remember { FocusRequester() }
    val dictation = rememberDictation()
    LaunchedEffect(dictation.problem) {
        dictation.problem?.let {
            workspace.createError = it
            dictation.problem = null
        }
    }
    val runtimeMode = if (access in AccessLevel.choices(agent)) access else AccessLevel.ASK
    // The account last picked here for this agent, unless it was removed from the computer since.
    val account =
        memory.account(agent, place.orEmpty())?.takeIf { picked -> workspace.logins?.any { it.id == picked } != false }
    val files =
        rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
            if (uris.isNotEmpty()) workspace.addNewChatFiles(uris)
        }
    LaunchedEffect(Unit) {
        // Open straight into writing, with the keyboard up.
        withFrameNanos {}
        runCatching { input.requestFocus() }
    }
    LaunchedEffect(projectId) {
        workspace.loadBranches()
        branch = null
    }
    // The last agent, model and reasoning, while this computer still offers them.
    LaunchedEffect(workspace.catalog.toList()) {
        val choices = NewChatMemory.choices
        val provider = choices.agent(workspace.catalog) ?: return@LaunchedEffect
        if (provider.id != agent || provider.models.none { it.id == model }) {
            agent = provider.id
            model = choices.model(provider)
        }
        options = choices.options(provider, model)
    }
    // The last repository when this computer has it, else the project last used here.
    var pickedFor by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(place, workspace.projects.toList()) {
        if (place == null || pickedFor == place || workspace.projects.isEmpty()) return@LaunchedEffect
        pickedFor = place
        val rows = workspace.projects.map { it.id to (it.remoteRepository ?: it.repositoryId) }
        val remembered = NewChatMemory.choices.project(rows, place)
        if (remembered != null && remembered != projectId)
            workspace.projects.firstOrNull { it.id == remembered }?.let(workspace::selectProject)
    }
    fun chooseProject(project: Project) {
        workspace.selectProject(project)
        if (place != null)
            NewChatMemory.update {
                it.pick(project.id, project.remoteRepository ?: project.repositoryId, place)
            }
    }
    fun chooseMode(next: CheckoutMode, picked: Branch? = null) {
        mode = next
        branch = picked
        workspace.rememberCheckoutMode(projectId, next)
        NewChatMemory.update { it.copy(freshWorktree = next == CheckoutMode.Worktree) }
    }
    val ready = (workspace.connected || preview) && workspace.selectedProject != null
    val prompt = workspace.newChatPrompt
    val creating = workspace.busy
    val canSend =
        model.isNotEmpty() &&
            ready &&
            (prompt.isNotBlank() || workspace.newChatFiles.isNotEmpty()) &&
            !creating &&
            (mode != CheckoutMode.Branch || branch != null)
    Column(
        Modifier.fillMaxHeight()
            .widthIn(max = 760.dp)
            .fillMaxWidth()
            .composerDrop(!creating, workspace::addNewChatFiles)
    ) {
        PaneHeader(
            "New chat",
            leading = {
                if (showBack)
                    RoundIconButton(ZuseIcons.ArrowLeft, "Back to chats", onBack)
            },
        )
        if (workspace.reconnecting)
            QuietBanner(
                "Reconnecting to ${workspace.sourceLabel}…",
                progress = true,
                action = "Retry",
                onAction = workspace::reconnect,
            )
        Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
            AnimatedContent(creating, label = "new chat canvas") { busy ->
                if (busy)
                    NewChatProgress(
                        workspace.creatingStep,
                        files = workspace.newChatFiles.isNotEmpty(),
                        detail =
                            when (mode) {
                                CheckoutMode.Worktree -> "Creating a new worktree"
                                CheckoutMode.Branch ->
                                    "Checking out ${branch?.name ?: "the branch"}"
                                CheckoutMode.Local -> null
                            },
                    )
                else
                    Text(
                        "What should we work on?",
                        Modifier.padding(horizontal = 32.dp),
                        style = MaterialTheme.typography.headlineSmall,
                        fontWeight = FontWeight.SemiBold,
                        textAlign = TextAlign.Center,
                    )
            }
        }
        workspace.createError?.let {
            Text(
                it,
                Modifier.padding(horizontal = 24.dp, vertical = 4.dp).semantics {
                    liveRegion = LiveRegionMode.Polite
                },
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.error,
            )
        }
        // Where, project and where it works sit right above the composer.
        Row(
            Modifier.fillMaxWidth()
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 14.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            where()
            val projectChoice = repositoryChoices(workspace.projects).firstOrNull { it.first == projectId }
            SetupChip(
                ZuseIcons.FolderOpen,
                projectChoice?.second
                    ?: if (workspace.connected || preview) "Choose a project"
                    else memory.repositoryName ?: "Connecting…",
                enabled = !creating && workspace.connected,
                label = "Project",
            ) {
                sheet = "repository"
            }
            if (modes.size > 1) {
                var open by remember { mutableStateOf(false) }
                Box {
                    SetupChip(
                        ZuseIcons.GitBranch,
                        workInLabel(mode, branch, workspace.branches),
                        enabled = !creating,
                        label = "Work in",
                    ) {
                        open = true
                    }
                    ZuseMenu(open, { open = false }, alignEnd = false, minWidth = 240.dp) {
                        WorkInItems(mode, branch, workspace.branches, ::chooseMode)
                    }
                }
            }
        }
        Box(
            Modifier.fillMaxWidth()
                .imePadding()
                .padding(start = 12.dp, end = 12.dp, top = 8.dp, bottom = 12.dp)
        ) {
            ComposerFrame(
                prompt,
                { workspace.newChatPrompt = it },
                expanded = true,
                enabled = !creating,
                inputDescription = "New chat message",
                placeholder = if (dictation.active) "Listening…" else "Ask Zuse",
                focusRequester = input,
                topContent = {
                    if (workspace.newChatFiles.isNotEmpty())
                        FileStrip(
                            workspace.newChatFiles.map { it.id to it.name },
                            enabled = !creating,
                        ) { id ->
                            workspace.newChatFiles.firstOrNull { it.id == id }
                                ?.let(workspace::removeNewChatFile)
                        }
                },
                leadingAction = {
                    SmallIcon(ZuseIcons.Plus, "Add files and options", { sheet = "add" }, !creating)
                    if (runtimeMode != AccessLevel.ASK)
                        Icon(
                            accessIcon(runtimeMode),
                            AccessLevel.label(runtimeMode),
                            Modifier.padding(end = 6.dp).size(16.dp).clickable { sheet = "add" },
                            tint =
                                if (runtimeMode == AccessLevel.FULL) MaterialTheme.colorScheme.error
                                else MaterialTheme.colorScheme.primary,
                        )
                    if (plan)
                        Icon(
                            ZuseIcons.Checklist,
                            "Plan first",
                            Modifier.size(16.dp).clickable { sheet = "add" },
                            tint = MaterialTheme.colorScheme.primary,
                        )
                },
                trailingAction = {
                    ModelTrigger(
                        listOfNotNull(
                                modelLabel(workspace.catalog, agent, model),
                                reasoningLabel(workspace.catalog, agent, model, options),
                            )
                            .joinToString(" · "),
                        !creating && workspace.catalog.isNotEmpty(),
                        provider = agent,
                        login = loginInUse(workspace.logins.orEmpty(), agent, model, account),
                    ) {
                        sheet = "model"
                        workspace.refreshModels()
                    }
                    DictationButton(
                        dictation,
                        { workspace.newChatPrompt },
                        { workspace.newChatPrompt = it },
                        enabled = !creating,
                    )
                    ComposerSend(canSend, label = "Create chat") {
                        dictation.end()
                        workspace.createChat(
                            WorkspaceViewModel.NewChatSetup(agent, model, options, runtimeMode, plan, account),
                            if (mode == CheckoutMode.Branch) branch else null,
                            mode == CheckoutMode.Worktree,
                            prompt,
                        ) {
                            plan = false
                        }
                    }
                },
            )
        }
    }
    when (sheet) {
        "model" ->
            ModelPickerSheet(
                workspace.catalog,
                agent,
                model,
                { sheet = null },
                remembers = true,
                options = options,
                onOptions = { options = it },
                logins = workspace.logins.orEmpty(),
                account = account,
                onAccount = { login -> NewChatMemory.update { it.pick(login, place.orEmpty()) } },
            ) { pickedAgent, pickedModel ->
                agent = pickedAgent
                model = pickedModel
            }
        "repository" ->
            RepositorySheet(
                workspace,
                projectId,
                onClose = { sheet = null },
            ) {
                chooseProject(it)
                sheet = null
            }
        "add" ->
            NewChatOptionsSheet(
                agent = agent,
                access = runtimeMode,
                plan = plan,
                mode = mode,
                branch = branch,
                branches = workspace.branches,
                modes = modes,
                onClose = { sheet = null },
                onFiles = {
                    sheet = null
                    files.launch(arrayOf("*/*"))
                },
                onAccess = {
                    access = it
                    NewChatMemory.update { choices -> choices.copy(access = it) }
                },
                onPlan = { plan = it },
                onMode = ::chooseMode,
            )
    }
}

/** Projects as pickers name them: `owner/repo`, so two of one name are told apart. */
fun repositoryChoices(projects: List<Project>): List<Pair<String, String>> {
    val labels =
        RepositoryNames.labels(
            projects.map {
                RepositoryNames.Entry(
                    if (it.id == CanonicalWorkspace.PROJECTLESS) ChatList.NO_PROJECT else it.name,
                    it.remoteRepository ?: it.repositoryId,
                    it.path,
                )
            }
        )
    return projects.zip(labels).map { (project, label) -> project.id to label }
}

private fun workInLabel(mode: CheckoutMode, branch: Branch?, branches: List<Branch>): String =
    when (mode) {
        CheckoutMode.Worktree -> "New worktree"
        CheckoutMode.Branch -> branch?.name ?: "Choose a branch"
        CheckoutMode.Local -> branches.firstOrNull { it.current }?.name ?: "Main checkout"
    }

@Composable
private fun ZuseMenuScope.WorkInItems(
    mode: CheckoutMode,
    branch: Branch?,
    branches: List<Branch>,
    onMode: (CheckoutMode, Branch?) -> Unit,
) {
    val current = branches.firstOrNull { it.current }?.name
    MenuItem(
        current?.let { "Main checkout ($it)" } ?: "Main checkout",
        ZuseIcons.Folder,
        selected = mode == CheckoutMode.Local,
    ) {
        onMode(CheckoutMode.Local, null)
    }
    MenuItem(
        "New worktree",
        ZuseIcons.GitBranch,
        detail = "Changes stay in a separate folder",
        selected = mode == CheckoutMode.Worktree,
    ) {
        onMode(CheckoutMode.Worktree, null)
    }
    val others = branches.filter { !it.current }
    if (others.isNotEmpty()) {
        MenuDivider()
        MenuLabel("Branch")
        others.forEach {
            MenuItem(it.name, ZuseIcons.GitBranch, selected = mode == CheckoutMode.Branch && branch?.name == it.name) {
                onMode(CheckoutMode.Branch, it)
            }
        }
    }
}

/** One choice in the row above the composer: a capsule with its icon and value. */
@Composable
fun SetupChip(
    icon: ImageVector,
    title: String,
    enabled: Boolean = true,
    label: String? = null,
    onClick: () -> Unit,
) {
    Box(
        Modifier.heightIn(min = 44.dp)
            .clickable(enabled = enabled, role = Role.DropdownList, onClickLabel = label?.let { "Change ${it.lowercase()}" }) {
                onClick()
            }
            .semantics(mergeDescendants = true) {
                if (label != null) contentDescription = "$label: $title"
            },
        contentAlignment = Alignment.Center,
    ) {
        Row(
            Modifier.clip(CircleShape)
                .background(MaterialTheme.colorScheme.surfaceContainer)
                .border(.5.dp, MaterialTheme.colorScheme.outlineVariant, CircleShape)
                .height(36.dp)
                .padding(horizontal = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(icon, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(
                title,
                Modifier.widthIn(max = 200.dp),
                style = MaterialTheme.typography.labelLarge,
                maxLines = 1,
                overflow = TextOverflow.MiddleEllipsis,
                color =
                    if (enabled) MaterialTheme.colorScheme.onSurface
                    else MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Icon(
                ZuseIcons.AltArrowDown,
                null,
                Modifier.size(14.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

/** Files waiting to go with a message; tapping one takes it out. */
@Composable
fun FileStrip(files: List<Pair<String, String>>, enabled: Boolean, onRemove: (String) -> Unit) {
    Row(
        Modifier.padding(start = 12.dp, end = 12.dp, top = 12.dp).horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        files.forEach { (id, name) ->
            Row(
                Modifier.clip(RoundedCornerShape(12.dp))
                    .background(MaterialTheme.colorScheme.secondaryContainer)
                    .clickable(enabled = enabled, onClickLabel = "Remove $name") { onRemove(id) }
                    .height(28.dp)
                    .padding(horizontal = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(ZuseIcons.Document, null, Modifier.size(12.dp))
                Text(name, style = MaterialTheme.typography.labelMedium, maxLines = 1)
                if (enabled) Icon(ZuseIcons.Close, "Remove $name", Modifier.size(12.dp))
            }
        }
    }
}

/** How far setting up a chat has come, shown in place of the title once it is sent. */
@Composable
private fun NewChatProgress(step: String?, files: Boolean, detail: String?) {
    Column(
        Modifier.widthIn(max = 340.dp).padding(horizontal = 32.dp).semantics(mergeDescendants = true) {
            liveRegion = LiveRegionMode.Polite
        },
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Text("Setting up your chat", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
        if (files) ProgressStep("Adding files", null, if (step == "files") StepState.Active else StepState.Done)
        ProgressStep(
            "Starting chat",
            detail,
            if (step == "files") StepState.Pending else StepState.Active,
        )
    }
}

enum class StepState {
    Done,
    Active,
    Pending,
    Failed,
}

@Composable
fun ProgressStep(title: String, detail: String?, state: StepState) {
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Box(Modifier.size(20.dp), contentAlignment = Alignment.Center) {
            when (state) {
                StepState.Done ->
                    Icon(ZuseIcons.CheckCircle, "Done", Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
                StepState.Active -> CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp)
                StepState.Failed ->
                    Icon(ZuseIcons.AlertCircle, "Failed", Modifier.size(18.dp), tint = MaterialTheme.colorScheme.error)
                StepState.Pending ->
                    Icon(
                        ZuseIcons.Loading,
                        "Waiting",
                        Modifier.size(16.dp),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .5f),
                    )
            }
        }
        Column {
            Text(
                title,
                style = MaterialTheme.typography.bodyMedium,
                color =
                    if (state == StepState.Pending) MaterialTheme.colorScheme.onSurfaceVariant
                    else MaterialTheme.colorScheme.onSurface,
            )
            if (detail != null && (state == StepState.Active || state == StepState.Failed))
                Text(
                    detail,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
        }
    }
}

/** The composer's "+": files for the first message, where the chat works, permissions and plan. */
@Composable
private fun NewChatOptionsSheet(
    agent: String,
    access: String,
    plan: Boolean,
    mode: CheckoutMode,
    branch: Branch?,
    branches: List<Branch>,
    modes: List<CheckoutMode>,
    onClose: () -> Unit,
    onFiles: () -> Unit,
    onAccess: (String) -> Unit,
    onPlan: (Boolean) -> Unit,
    onMode: (CheckoutMode, Branch?) -> Unit,
) {
    ModalBottomSheet(
        onDismissRequest = onClose,
        sheetMaxWidth = 560.dp,
        dragHandle = { SheetHandle() },
        containerColor = groupedBackground, contentColor = MaterialTheme.colorScheme.onSurface,
    ) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = 16.dp)) {
            OptionRow(ZuseIcons.Paperclip, "Add files", onClick = onFiles)
            HorizontalDivider(Modifier.padding(vertical = 6.dp), color = MaterialTheme.colorScheme.outlineVariant)
            if (modes.size > 1) {
                var open by remember { mutableStateOf(false) }
                Box {
                    OptionRow(ZuseIcons.GitBranch, "Work in", workInLabel(mode, branch, branches)) { open = true }
                    ZuseMenu(open, { open = false }, minWidth = 240.dp) {
                        WorkInItems(mode, branch, branches, onMode)
                    }
                }
            }
            var accessOpen by remember { mutableStateOf(false) }
            Box {
                OptionRow(accessIcon(access), "Permissions", AccessLevel.label(access)) { accessOpen = true }
                ZuseMenu(accessOpen, { accessOpen = false }, minWidth = 220.dp) {
                    AccessLevel.choices(agent).forEach { level ->
                        MenuItem(AccessLevel.label(level), accessIcon(level), selected = level == access) {
                            onAccess(level)
                        }
                    }
                }
            }
            Row(
                Modifier.fillMaxWidth()
                    .heightIn(min = 52.dp)
                    .clickable(role = Role.Switch) { onPlan(!plan) }
                    .padding(horizontal = 20.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Icon(ZuseIcons.Checklist, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                Text("Plan first", Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
                Switch(plan, onPlan)
            }
        }
    }
}

@Composable
private fun OptionRow(icon: ImageVector, title: String, value: String? = null, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 52.dp).clickable(onClick = onClick).padding(horizontal = 20.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Icon(icon, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(title, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
        if (value != null) {
            Text(
                value,
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.widthIn(max = 180.dp),
            )
            Icon(ZuseIcons.AltArrowDown, null, Modifier.size(14.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

/** The computer's projects by repository, to pick the new chat's; one can be added here too. */
@Composable
private fun RepositorySheet(
    workspace: WorkspaceViewModel,
    selected: String?,
    onClose: () -> Unit,
    onSelect: (Project) -> Unit,
) {
    var search by remember { mutableStateOf("") }
    var adding by remember { mutableStateOf(false) }
    val choices = repositoryChoices(workspace.projects)
    val shown = choices.filter { search.isBlank() || it.second.contains(search.trim(), ignoreCase = true) }
    ModalBottomSheet(
        onDismissRequest = onClose,
        sheetMaxWidth = 560.dp,
        dragHandle = { SheetHandle() },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = groupedBackground, contentColor = MaterialTheme.colorScheme.onSurface,
    ) {
        if (adding) {
            AddProjectPane(workspace, onBack = { adding = false }) { onClose() }
            return@ModalBottomSheet
        }
        Column(Modifier.fillMaxWidth().fillMaxHeight(.72f).padding(horizontal = 16.dp)) {
            PaneHeader("Project", actions = { RoundIconButton(ZuseIcons.Close, "Close projects", onClose, size = 32.dp) })
            if (choices.size > 8) CompactField("Search", search, { search = it })
            LazyColumn(Modifier.weight(1f)) {
                items(shown, key = { it.first }) { (id, title) ->
                    val on = id == selected
                    Row(
                        Modifier.fillMaxWidth()
                            .clip(RoundedCornerShape(10.dp))
                            .clickable { workspace.projects.firstOrNull { it.id == id }?.let(onSelect) }
                            .semantics { if (on) this.selected = true }
                            .heightIn(min = 48.dp)
                            .padding(horizontal = 12.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Icon(
                            if (id == CanonicalWorkspace.PROJECTLESS) ZuseIcons.ChatRoundLine
                            else ZuseIcons.Folder,
                            null,
                            Modifier.size(18.dp),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        Text(
                            title,
                            Modifier.weight(1f),
                            style = MaterialTheme.typography.bodyMedium,
                            maxLines = 1,
                            overflow = TextOverflow.MiddleEllipsis,
                        )
                        if (on)
                            Icon(ZuseIcons.Check, "Selected", Modifier.size(17.dp), tint = MaterialTheme.colorScheme.primary)
                    }
                }
                item("add") {
                    HorizontalDivider(Modifier.padding(vertical = 6.dp), color = MaterialTheme.colorScheme.outlineVariant)
                    Row(
                        Modifier.fillMaxWidth()
                            .clip(RoundedCornerShape(10.dp))
                            .clickable(enabled = workspace.canManageChats) { adding = true }
                            .heightIn(min = 48.dp)
                            .padding(horizontal = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Icon(ZuseIcons.Plus, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                        Text("Add a project", style = MaterialTheme.typography.bodyMedium)
                    }
                }
            }
        }
    }
}

/** Adds a folder on the open computer as a project: type its path or browse to it. */
@Composable
private fun AddProjectPane(workspace: WorkspaceViewModel, onBack: () -> Unit, onAdded: () -> Unit) {
    var path by remember { mutableStateOf("") }
    var listing by remember { mutableStateOf<JsonElement?>(null) }
    var busy by remember { mutableStateOf(false) }
    var failure by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    fun browse(requested: String?) {
        scope.launch {
            busy = true
            failure = null
            try {
                val result = workspace.listFolders(requested)
                listing = result
                path = result.text("path") ?: requested.orEmpty()
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                failure = error.message ?: "Could not open this folder."
            } finally {
                busy = false
            }
        }
    }
    LaunchedEffect(Unit) { browse(null) }
    Column(Modifier.fillMaxWidth().fillMaxHeight(.8f).padding(horizontal = 16.dp)) {
        PaneHeader(
            "Add project",
            subtitle = workspace.sourceLabel,
            leading = { RoundIconButton(ZuseIcons.ArrowLeft, "Back to projects", onBack) },
        )
        CompactField("Folder path", path, { path = it }, enabled = !busy)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            TextButton({ browse(path) }, enabled = !busy && path.isNotBlank()) { Text("Open") }
            if (busy) CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp)
        }
        failure?.let {
            Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
        }
        val current = listing?.text("path")
        LazyColumn(Modifier.weight(1f)) {
            val parent = current?.trimEnd('/')?.substringBeforeLast('/', "")?.ifEmpty { if (current != "/") "/" else null }
            if (parent != null && parent != current)
                item("parent") {
                    FolderRow(ZuseIcons.ArrowUp, "Parent folder") { browse(parent) }
                }
            items(
                listing?.array("entries").orEmpty().filter { it.flag("isDir") },
                key = { it.text("name").orEmpty() },
            ) { entry ->
                val name = entry.text("name").orEmpty()
                FolderRow(
                    if (entry.flag("isRepo")) ZuseIcons.FolderWithFiles else ZuseIcons.Folder,
                    name,
                ) {
                    browse(current?.trimEnd('/')?.let { "$it/$name" } ?: name)
                }
            }
        }
        CompactAction("Add project", enabled = !busy && path.isNotBlank()) {
            scope.launch {
                busy = true
                failure = null
                try {
                    workspace.addProject(path)
                    onAdded()
                } catch (cancelled: kotlinx.coroutines.CancellationException) {
                    throw cancelled
                } catch (error: Exception) {
                    failure = error.message ?: "Could not add this project."
                } finally {
                    busy = false
                }
            }
        }
        Spacer(Modifier.height(16.dp))
    }
}

@Composable
private fun FolderRow(icon: ImageVector, title: String, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .clickable(onClick = onClick)
            .heightIn(min = 44.dp)
            .padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(icon, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(title, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}
