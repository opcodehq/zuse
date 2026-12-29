@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package sh.zuse.android

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import sh.zuse.core.*

/**
 * A new chat that runs in Zuse Cloud, on the new chat page itself: where it runs and its
 * repository sit as chips above the composer, the composer's "+" holds files, the branch,
 * permissions and the computer's size, and the model is picked beside send. The repositories,
 * agents and sizes come from the server. The message and files are the same ones a computer chat
 * would start with, so switching where it runs keeps them.
 */
@Composable
fun CloudLaunchPane(
    workspace: WorkspaceViewModel,
    showBack: Boolean,
    onBack: () -> Unit,
    where: @Composable () -> Unit,
    cloud: CloudViewModel = viewModel(),
) {
    val memory = NewChatMemory.choices
    var project by remember { mutableStateOf("") }
    var size by remember { mutableStateOf(memory.size.orEmpty()) }
    var agent by remember { mutableStateOf(memory.agent.orEmpty()) }
    var model by remember { mutableStateOf(memory.model.orEmpty()) }
    var reasoning by remember { mutableStateOf<Map<String, String>>(emptyMap()) }
    var access by remember { mutableStateOf(memory.access ?: AccessLevel.ASK) }
    var branch by remember { mutableStateOf("") }
    var sheet by remember { mutableStateOf<String?>(null) }
    val input = remember { FocusRequester() }
    val dictation = rememberDictation()
    val prompt = workspace.newChatPrompt
    val picker =
        rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
            if (uris.isNotEmpty()) workspace.addNewChatFiles(uris)
        }
    val pending = cloud.pendingLaunch != kotlinx.serialization.json.JsonNull
    val locked = pending || cloud.busy
    val runtimeMode = if (access in AccessLevel.choices(agent)) access else AccessLevel.ASK
    val selectedProject = cloud.projects.firstOrNull { it.projectId == project }
    val options = cloud.options
    // The account last picked for this agent, here in this workspace.
    val account = NewChatMemory.choices.account(agent, cloud.accountPlace)
    val logins = remember(options) { options?.logins().orEmpty() }
    val needsConnection =
        options?.requiresConnection == true && agent.isNotEmpty() && options.connection(agent, account) == null
    val blocker = cloud.providerProblem ?: options?.allocationProblem
    LaunchedEffect(Unit) {
        cloud.load()
        withFrameNanos {}
        runCatching { input.requestFocus() }
    }
    LaunchedEffect(dictation.problem) {
        dictation.problem?.let {
            cloud.failure = it
            dictation.problem = null
        }
    }
    // A message that didn't go through comes back with its choices, to send again.
    LaunchedEffect(cloud.pendingLaunch) {
        val request = CloudWorkspaceCreateRequest.parse(cloud.pendingLaunch) ?: return@LaunchedEffect
        project = request.projectId
        size = request.sizeId.orEmpty()
        agent = request.agent
        model = request.model
        reasoning = request.reasoning?.let { mapOf("reasoning" to it) }.orEmpty()
        branch = request.baseRef.removePrefix("refs/heads/")
        request.firstMessage?.takeIf { it != CloudLaunchFiles.FILES_ONLY }?.let { workspace.newChatPrompt = it }
    }
    // The repository used last, while it is still offered.
    LaunchedEffect(cloud.projects) {
        if (pending || cloud.projects.any { it.projectId == project }) return@LaunchedEffect
        project =
            NewChatMemory.choices.project(
                cloud.projects.map { it.projectId to it.repository },
                NewChatChoices.CLOUD_PLACE,
            ) ?: cloud.projects.singleOrNull()?.projectId.orEmpty()
    }
    LaunchedEffect(project) { if (!pending) branch = selectedProject?.defaultBranch.orEmpty() }
    // The last agent and model, when that agent can start right away.
    LaunchedEffect(cloud.catalog) {
        if (pending || cloud.catalog.isEmpty()) return@LaunchedEffect
        val usable = { id: String -> options?.requiresConnection != true || options.connection(id) != null }
        if (cloud.catalog.none { it.id == agent })
            agent = NewChatMemory.choices.agent(cloud.catalog, usable)?.id.orEmpty()
        val provider = cloud.catalog.firstOrNull { it.id == agent } ?: return@LaunchedEffect
        if (provider.models.none { it.id == model }) model = NewChatMemory.choices.model(provider)
        reasoning = NewChatMemory.choices.options(provider, model)
    }
    val canSend =
        !cloud.busy &&
            (pending ||
                ((prompt.isNotBlank() || workspace.newChatFiles.isNotEmpty()) &&
                    selectedProject != null &&
                    cloud.provider.isNotEmpty() &&
                    cloud.catalog.any { it.id == agent } &&
                    model.isNotEmpty() &&
                    blocker == null &&
                    !needsConnection))
    fun launch() {
        val chosen =
            selectedProject
                ?: run {
                    cloud.failure =
                        if (cloud.options == null) "Repositories are still loading. Try again in a moment."
                        else if (pending)
                            "The repository for your last message is no longer available. Discard it to start a new chat."
                        else "Choose a repository."
                    return
                }
        val levels =
            cloud.catalog.firstOrNull { it.id == agent }
                ?.models?.firstOrNull { it.id == model }
                ?.reasoning?.options?.map { it.id }.orEmpty()
        val files = workspace.newChatFiles.map { CloudViewModel.LaunchFile(it.id, it.uri, it.name) }
        cloud.launch(
            CloudViewModel.Launch(
                chosen,
                agent,
                model,
                reasoning["reasoning"]?.takeIf { it in levels },
                runtimeMode,
                size.ifEmpty { null },
                branch,
                prompt,
                files,
                account,
            ),
            accepted = { workspace.newChatSent(prompt, files.map { it.id }) },
        ) { launched ->
            NewChatMemory.update {
                it.pick(launched.agent, launched.model)
                    .pick(chosen.projectId, chosen.repository, NewChatChoices.CLOUD_PLACE)
                    .copy(cloud = true)
            }
            // Straight into the conversation while its computer boots in the background.
            workspace.openCloud(
                launched.chat,
                provisional =
                    Session(launched.chat.sessionId, launched.chat.projectId, "New chat", launched.agent, launched.model),
                prompt = launched.prompt,
                repository = chosen.displayName,
                agent = cloud.catalog.firstOrNull { it.id == launched.agent }?.name
                    ?: CloudAgent.of(launched.agent)?.let(CloudAgent::title),
            )
            workspace.refreshCloud()
        }
    }
    Column(
        Modifier.fillMaxHeight()
            .widthIn(max = 760.dp)
            .fillMaxWidth()
            .composerDrop(!locked, workspace::addNewChatFiles)
    ) {
        PaneHeader(
            "New chat",
            leading = {
                if (showBack) RoundIconButton(ZuseIcons.ArrowLeft, "Back to chats", onBack, !cloud.busy)
            },
        )
        Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
            if (cloud.busy && workspace.newChatPrompt.isNotBlank() && cloud.projects.isNotEmpty())
                Column(
                    Modifier.widthIn(max = 340.dp).padding(horizontal = 32.dp).semantics(mergeDescendants = true) {
                        liveRegion = LiveRegionMode.Polite
                    },
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    Text("Setting up your workspace", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                    if (workspace.newChatFiles.isNotEmpty())
                        ProgressStep("Adding files", null, if (cloud.uploading) StepState.Active else StepState.Done)
                    ProgressStep("Creating workspace", null, if (cloud.uploading) StepState.Pending else StepState.Active)
                }
            else
                Text(
                    "What should we work on?",
                    Modifier.padding(horizontal = 32.dp),
                    style = MaterialTheme.typography.headlineSmall,
                    fontWeight = FontWeight.SemiBold,
                    textAlign = TextAlign.Center,
                )
        }
        Column(Modifier.padding(horizontal = 20.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            cloud.failure?.let { LaunchNotice(it, failed = true) }
            if (needsConnection) LaunchNotice(cloud.connectHint(agent, account), ZuseIcons.Monitor)
            blocker?.let { LaunchNotice(it, ZuseIcons.DangerTriangle) }
            // Saved before it is sent, a message only failed once nothing is sending it.
            if (pending && !cloud.busy)
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        if (selectedProject == null && cloud.options != null)
                            "Your last message’s repository is no longer available."
                        else "Your last message didn’t go through. Send it again?",
                        Modifier.weight(1f),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    TextButton({ cloud.discardLaunch() }) { Text("Discard") }
                }
        }
        Row(
            Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 14.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            where()
            val labels = RepositoryNames.labels(cloud.projects.map { RepositoryNames.Entry(it.displayName, it.repository) })
            val title =
                cloud.projects.zip(labels).firstOrNull { it.first.projectId == project }?.second
                    ?: when {
                        cloud.options == null && cloud.failure == null -> memory.repositoryName ?: "Loading…"
                        cloud.projects.isEmpty() -> "Connect a repository"
                        else -> "Choose a repository"
                    }
            SetupChip(ZuseIcons.FolderOpen, title, enabled = !locked, label = "Repository") { sheet = "repository" }
            if (selectedProject != null && branch.isNotEmpty() && branch != selectedProject.defaultBranch)
                SetupChip(ZuseIcons.GitBranch, branch, enabled = !locked, label = "Branch") { sheet = "add" }
        }
        Box(Modifier.fillMaxWidth().imePadding().padding(start = 12.dp, end = 12.dp, top = 8.dp, bottom = 12.dp)) {
            ComposerFrame(
                prompt,
                { if (!pending) workspace.newChatPrompt = it },
                expanded = true,
                enabled = !locked,
                inputDescription = "New chat message",
                placeholder = if (dictation.active) "Listening…" else "Ask Zuse",
                focusRequester = input,
                topContent = {
                    if (workspace.newChatFiles.isNotEmpty())
                        FileStrip(workspace.newChatFiles.map { it.id to it.name }, enabled = !locked) { id ->
                            workspace.newChatFiles.firstOrNull { it.id == id }?.let(workspace::removeNewChatFile)
                        }
                },
                leadingAction = {
                    SmallIcon(ZuseIcons.Plus, "Add files and options", { sheet = "add" }, !locked)
                    if (runtimeMode != AccessLevel.ASK)
                        Icon(
                            accessIcon(runtimeMode),
                            AccessLevel.label(runtimeMode),
                            Modifier.padding(end = 6.dp).size(16.dp).clickable { sheet = "add" },
                            tint =
                                if (runtimeMode == AccessLevel.FULL) MaterialTheme.colorScheme.error
                                else MaterialTheme.colorScheme.primary,
                        )
                },
                trailingAction = {
                    ModelTrigger(
                        listOfNotNull(
                                modelLabel(cloud.catalog, agent, model),
                                reasoningLabel(cloud.catalog, agent, model, reasoning),
                            )
                            .joinToString(" · "),
                        !locked && cloud.catalog.isNotEmpty(),
                        provider = agent,
                        login = loginInUse(logins, agent, model, account),
                    ) {
                        sheet = "model"
                    }
                    DictationButton(
                        dictation,
                        { workspace.newChatPrompt },
                        { workspace.newChatPrompt = it },
                        enabled = !locked,
                    )
                    ComposerSend(canSend, label = "Start cloud chat") {
                        dictation.end()
                        launch()
                    }
                },
            )
        }
    }
    when (sheet) {
        "model" ->
            ModelPickerSheet(
                cloud.catalog,
                agent,
                model,
                { sheet = null },
                remembers = true,
                options = reasoning,
                onOptions = { reasoning = it },
                logins = logins,
                account = account,
                onAccount = { login -> NewChatMemory.update { it.pick(login, cloud.accountPlace) } },
            ) { pickedAgent, pickedModel ->
                agent = pickedAgent
                model = pickedModel
            }
        "repository" ->
            CloudRepositorySheet(cloud, project, onClose = { sheet = null }) { chosen ->
                project = chosen
                cloud.projects.firstOrNull { it.projectId == chosen }?.let { row ->
                    NewChatMemory.update { it.pick(row.projectId, row.repository, NewChatChoices.CLOUD_PLACE) }
                }
                sheet = null
            }
        "add" ->
            CloudOptionsSheet(
                cloud = cloud,
                agent = agent,
                access = runtimeMode,
                branch = branch,
                defaultBranch = selectedProject?.defaultBranch,
                size = size,
                onClose = { sheet = null },
                onFiles = {
                    sheet = null
                    picker.launch(arrayOf("*/*"))
                },
                onBranch = { branch = it },
                onAccess = {
                    access = it
                    NewChatMemory.update { choices -> choices.copy(access = it) }
                },
                onSize = {
                    size = it
                    NewChatMemory.update { choices -> choices.copy(size = it) }
                },
            )
    }
}

@Composable
private fun LaunchNotice(text: String, icon: androidx.compose.ui.graphics.vector.ImageVector? = null, failed: Boolean = false) {
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.Top) {
        if (icon != null)
            Icon(icon, null, Modifier.size(16.dp).padding(top = 2.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(
            text,
            Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            style = MaterialTheme.typography.bodySmall,
            color = if (failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** The account's cloud repositories, to pick the chat's; a new one can be connected here too. */
@Composable
private fun CloudRepositorySheet(
    cloud: CloudViewModel,
    selected: String,
    onClose: () -> Unit,
    onSelect: (String) -> Unit,
) {
    var search by remember { mutableStateOf("") }
    var adding by remember { mutableStateOf(cloud.pendingRepository != kotlinx.serialization.json.JsonNull) }
    var address by remember { mutableStateOf(cloud.pendingRepository.text("repositoryUrl").orEmpty()) }
    var defaultBranch by remember { mutableStateOf(cloud.pendingRepository.text("defaultBranch") ?: "main") }
    var privateRepo by remember { mutableStateOf(cloud.pendingRepository.text("visibility") != "public") }
    val labels = RepositoryNames.labels(cloud.projects.map { RepositoryNames.Entry(it.displayName, it.repository) })
    val choices = cloud.projects.zip(labels).map { (row, label) -> row.projectId to label }
    val shown = choices.filter { search.isBlank() || it.second.contains(search.trim(), ignoreCase = true) }
    ModalBottomSheet(
        onDismissRequest = onClose,
        sheetMaxWidth = 560.dp,
        dragHandle = { SheetHandle() },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = groupedBackground, contentColor = MaterialTheme.colorScheme.onSurface,
    ) {
        Column(Modifier.fillMaxWidth().fillMaxHeight(.72f).padding(horizontal = 16.dp).imePadding()) {
            PaneHeader(
                if (adding) "Connect a repository" else "Repository",
                actions = { RoundIconButton(ZuseIcons.Close, "Close repositories", onClose, size = 32.dp) },
            )
            if (adding) {
                Column(Modifier.verticalScroll(rememberScrollState())) {
                    CompactField("Repository URL", address, { address = it })
                    CompactField("Default branch", defaultBranch, { defaultBranch = it })
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(privateRepo, { privateRepo = it })
                        Text("Private repository", style = MaterialTheme.typography.bodySmall)
                    }
                    cloud.failure?.let { LaunchNotice(it, failed = true) }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        CompactAction("Connect repository", !cloud.busy && address.isNotBlank() && defaultBranch.isNotBlank()) {
                            cloud.connectRepository(address, defaultBranch, privateRepo) { onSelect(it) }
                        }
                        TextButton({ adding = false }, enabled = !cloud.busy) { Text("Cancel") }
                    }
                }
                return@Column
            }
            if (choices.size > 8) CompactField("Search", search, { search = it })
            LazyColumn(Modifier.weight(1f)) {
                items(shown, key = { it.first }) { (id, title) ->
                    val on = id == selected
                    Row(
                        Modifier.fillMaxWidth()
                            .clip(RoundedCornerShape(10.dp))
                            .clickable { onSelect(id) }
                            .semantics { if (on) this.selected = true }
                            .heightIn(min = 48.dp)
                            .padding(horizontal = 12.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Icon(ZuseIcons.Folder, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                        Text(
                            title,
                            Modifier.weight(1f),
                            style = MaterialTheme.typography.bodyMedium,
                            maxLines = 1,
                            overflow = TextOverflow.MiddleEllipsis,
                        )
                        if (on) Icon(ZuseIcons.Check, "Selected", Modifier.size(17.dp), tint = MaterialTheme.colorScheme.primary)
                    }
                }
                item("add") {
                    HorizontalDivider(Modifier.padding(vertical = 6.dp), color = MaterialTheme.colorScheme.outlineVariant)
                    Row(
                        Modifier.fillMaxWidth()
                            .clip(RoundedCornerShape(10.dp))
                            .clickable { adding = true }
                            .heightIn(min = 48.dp)
                            .padding(horizontal = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Icon(ZuseIcons.Plus, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                        Text("Connect a repository", style = MaterialTheme.typography.bodyMedium)
                    }
                }
            }
        }
    }
}

/** The composer's "+" for a cloud chat: files, the branch, permissions and the computer's size. */
@Composable
private fun CloudOptionsSheet(
    cloud: CloudViewModel,
    agent: String,
    access: String,
    branch: String,
    defaultBranch: String?,
    size: String,
    onClose: () -> Unit,
    onFiles: () -> Unit,
    onBranch: (String) -> Unit,
    onAccess: (String) -> Unit,
    onSize: (String) -> Unit,
) {
    val options = cloud.options
    val sizes = options?.sizeChoices(cloud.provider).orEmpty()
    ModalBottomSheet(
        onDismissRequest = onClose,
        sheetMaxWidth = 560.dp,
        dragHandle = { SheetHandle() },
        containerColor = groupedBackground, contentColor = MaterialTheme.colorScheme.onSurface,
    ) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = 16.dp).imePadding()) {
            CloudOptionRow(ZuseIcons.Paperclip, "Add files", onClick = onFiles)
            HorizontalDivider(Modifier.padding(vertical = 6.dp), color = MaterialTheme.colorScheme.outlineVariant)
            Box(Modifier.padding(horizontal = 20.dp)) {
                CompactField("Branch", branch, onBranch, placeholder = defaultBranch ?: "Default branch")
            }
            var accessOpen by remember { mutableStateOf(false) }
            Box {
                CloudOptionRow(accessIcon(access), "Permissions", AccessLevel.label(access)) { accessOpen = true }
                ZuseMenu(accessOpen, { accessOpen = false }, minWidth = 220.dp) {
                    AccessLevel.choices(agent).forEach { level ->
                        MenuItem(AccessLevel.label(level), accessIcon(level), selected = level == access) {
                            accessOpen = false
                            onAccess(level)
                        }
                    }
                }
            }
            if (sizes.size > 1) {
                val resolved = options?.size(cloud.provider, size.ifEmpty { null })?.getOrNull()
                fun title(choice: CloudSizeOption) =
                    // Plan sizes already describe their resources; provider sizes only name themselves.
                    (if (options?.planSizes?.isNotEmpty() == true) choice.label
                    else "${choice.label} · ${choice.vcpus} vCPU · ${choice.memoryMib / 1024} GB") +
                        (if (!choice.available) choice.requiresPlan?.let { " · needs ${CloudErrorText.humanize(it)}" }.orEmpty()
                        else "")
                var sizeOpen by remember { mutableStateOf(false) }
                Box {
                    CloudOptionRow(ZuseIcons.CloudCpu, "Computer", sizes.firstOrNull { it.id == resolved }?.let(::title) ?: "Choose") {
                        sizeOpen = true
                    }
                    ZuseMenu(sizeOpen, { sizeOpen = false }, minWidth = 240.dp) {
                        sizes.forEach { choice ->
                            MenuItem(title(choice), selected = choice.id == resolved, enabled = choice.available) {
                                sizeOpen = false
                                onSize(choice.id)
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun CloudOptionRow(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    title: String,
    value: String? = null,
    onClick: () -> Unit,
) {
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
