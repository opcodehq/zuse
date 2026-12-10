@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package sh.zuse.android

import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleStartEffect
import androidx.lifecycle.viewmodel.compose.viewModel
import sh.zuse.core.*

@Composable
private fun CloudPicker(
    label: String,
    selected: String,
    rows: List<Pair<String, String>>,
    onSelect: (String) -> Unit,
) {
    var expanded by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
        Text(
            label,
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Box {
            TextButton(
                onClick = { expanded = true },
                modifier = Modifier.height(28.dp),
                contentPadding = PaddingValues(horizontal = 4.dp),
            ) {
                Text(rows.firstOrNull { it.first == selected }?.second ?: "Choose…", maxLines = 1)
                Icon(Icons.Outlined.ExpandMore, null, Modifier.size(16.dp))
            }
            ZuseMenu(expanded, { expanded = false }, alignEnd = false) {
                rows.forEach { (id, title) ->
                    MenuItem(title, selected = id == selected) { onSelect(id) }
                }
            }
        }
    }
}

@Composable
fun CloudSheet(
    workspace: WorkspaceViewModel,
    openUri: (Uri) -> Unit,
    onClose: () -> Unit,
    cloud: CloudViewModel = viewModel(),
) {
    var tab by rememberSaveable { mutableStateOf(0) }
    val memory = NewChatMemory.choices
    var project by rememberSaveable { mutableStateOf("") }
    var size by rememberSaveable { mutableStateOf(memory.size.orEmpty()) }
    var agent by rememberSaveable { mutableStateOf(memory.agent.orEmpty()) }
    var model by rememberSaveable { mutableStateOf(memory.model.orEmpty()) }
    var reasoning by remember { mutableStateOf<Map<String, String>>(emptyMap()) }
    var access by rememberSaveable { mutableStateOf(memory.access ?: AccessLevel.ASK) }
    var branch by rememberSaveable { mutableStateOf("") }
    var message by rememberSaveable { mutableStateOf("") }
    var files by remember { mutableStateOf<List<CloudViewModel.LaunchFile>>(emptyList()) }
    var modelMenu by remember { mutableStateOf(false) }
    var repository by rememberSaveable { mutableStateOf("") }
    var repositoryBranch by rememberSaveable { mutableStateOf("main") }
    var privateRepo by rememberSaveable { mutableStateOf(true) }
    var addRepository by rememberSaveable { mutableStateOf(false) }
    var credentialProvider by rememberSaveable { mutableStateOf("claude") }
    var method by rememberSaveable { mutableStateOf("api-key") }
    var credential by remember { mutableStateOf("") }
    val context = LocalContext.current
    val picker =
        rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
            files =
                files +
                    uris.map { uri ->
                        val name =
                            context.contentResolver
                                .query(uri, arrayOf(android.provider.OpenableColumns.DISPLAY_NAME), null, null, null)
                                ?.use { if (it.moveToFirst()) it.getString(0) else null } ?: "File"
                        CloudViewModel.LaunchFile(java.util.UUID.randomUUID().toString(), uri, name)
                    }
        }
    val pending = cloud.pendingLaunch != kotlinx.serialization.json.JsonNull
    val runtimeMode = if (access in AccessLevel.choices(agent)) access else AccessLevel.ASK
    val selectedProject = cloud.projects.firstOrNull { it.projectId == project }
    val options = cloud.options
    val needsConnection =
        options?.requiresConnection == true && agent.isNotEmpty() && options.connection(agent) == null
    val blocker = cloud.providerProblem ?: options?.allocationProblem
    LaunchedEffect(Unit) { cloud.load() }
    // Sign-in polling pauses while the app is in the background or the sheet is closed.
    LifecycleStartEffect(cloud) {
        cloud.setVisible(true)
        onStopOrDispose { cloud.setVisible(false) }
    }
    LaunchedEffect(cloud.pendingRepository) {
        if (cloud.pendingRepository != kotlinx.serialization.json.JsonNull) {
            repository = cloud.pendingRepository.text("repositoryUrl").orEmpty()
            repositoryBranch = cloud.pendingRepository.text("defaultBranch") ?: "main"
            privateRepo = cloud.pendingRepository.text("visibility") != "public"
            addRepository = true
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
        message = request.firstMessage?.takeIf { it != CloudLaunchFiles.FILES_ONLY }.orEmpty()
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
    ModalBottomSheet(
        onDismissRequest = { if (!cloud.busy) onClose() },
        sheetMaxWidth = 560.dp,
        dragHandle = { SheetHandle() },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = MaterialTheme.colorScheme.surface,
    ) {
        Column(
            Modifier.fillMaxHeight(.9f)
                .fillMaxWidth()
                .widthIn(max = 620.dp)
                .align(Alignment.CenterHorizontally)
        ) {
            PaneHeader(
                "Zuse Cloud",
                actions = {
                    SmallIcon(
                        Icons.Outlined.Refresh,
                        "Refresh cloud",
                        { cloud.load() },
                        !cloud.busy,
                    )
                    SmallIcon(Icons.Outlined.Close, "Close cloud", onClose, !cloud.busy)
                },
            )
            CompactTabs(listOf("New cloud chat", "Cloud providers"), tab) { tab = it }
            if (cloud.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
            Column(
                Modifier.weight(1f)
                    .verticalScroll(rememberScrollState())
                    .padding(16.dp)
                    .imePadding()
            ) {
                cloud.failure?.let {
                    Text(
                        it,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
                if (tab == 0) {
                    if (cloud.uploading) Notice("Adding files…")
                    if (needsConnection) Notice(cloud.connectHint(agent), Icons.Outlined.Computer)
                    blocker?.let { Notice(it, Icons.Outlined.WarningAmber) }
                    if (pending && !cloud.busy)
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text(
                                "Your last message didn’t go through. Send it again?",
                                Modifier.weight(1f),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            TextButton({ cloud.discardLaunch() }) { Text("Discard") }
                        }
                    val labels =
                        RepositoryNames.labels(
                            cloud.projects.map { RepositoryNames.Entry(it.displayName, it.repository) }
                        )
                    CloudPicker(
                        "Repository",
                        project,
                        cloud.projects.zip(labels).map { (row, label) -> row.projectId to label },
                    ) {
                        if (pending) return@CloudPicker
                        project = it
                        cloud.projects.firstOrNull { row -> row.projectId == it }?.let { row ->
                            NewChatMemory.update { choices ->
                                choices.pick(row.projectId, row.repository, NewChatChoices.CLOUD_PLACE)
                            }
                        }
                    }
                    TextButton(onClick = { addRepository = !addRepository }) {
                        Text("Connect a repository")
                    }
                    if (addRepository) {
                        CompactField("Repository URL", repository, { repository = it })
                        CompactField("Default branch", repositoryBranch, { repositoryBranch = it })
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Checkbox(privateRepo, { privateRepo = it })
                            Text("Private repository", style = MaterialTheme.typography.bodySmall)
                        }
                        CompactAction(
                            "Connect repository",
                            !cloud.busy && repository.isNotBlank() && repositoryBranch.isNotBlank(),
                        ) {
                            cloud.connectRepository(repository, repositoryBranch, privateRepo) {
                                project = it
                                repository = ""
                                addRepository = false
                            }
                        }
                    }
                    Column(Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
                        Text(
                            "Agent and model",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        ModelTrigger(
                            listOfNotNull(
                                    modelLabel(cloud.catalog, agent, model),
                                    reasoningLabel(cloud.catalog, agent, model, reasoning),
                                )
                                .joinToString(" · "),
                            !pending && cloud.catalog.isNotEmpty(),
                            provider = agent,
                        ) {
                            modelMenu = true
                        }
                    }
                    CloudPicker(
                        "Permissions",
                        runtimeMode,
                        AccessLevel.choices(agent).map { it to AccessLevel.label(it) },
                    ) {
                        if (pending) return@CloudPicker
                        access = it
                        NewChatMemory.update { choices -> choices.copy(access = it) }
                    }
                    val sizes = options?.sizeChoices(cloud.provider).orEmpty()
                    if (sizes.size > 1) {
                        val resolved = options?.size(cloud.provider, size.ifEmpty { null })?.getOrNull()
                        CloudPicker(
                            "Computer",
                            resolved ?: size,
                            sizes.map { choice ->
                                choice.id to
                                    (if (options?.planSizes?.isNotEmpty() == true) choice.label
                                    else "${choice.label} · ${choice.vcpus} vCPU · ${choice.memoryMib / 1024} GB") +
                                        (if (!choice.available)
                                            choice.requiresPlan?.let { " · needs ${CloudErrorText.humanize(it)}" }.orEmpty()
                                        else "")
                            },
                        ) {
                            if (pending) return@CloudPicker
                            size = it
                            NewChatMemory.update { choices -> choices.copy(size = it) }
                        }
                    }
                    CompactField(
                        "Branch",
                        branch,
                        { if (!pending) branch = it },
                        placeholder = selectedProject?.defaultBranch ?: "Default branch",
                    )
                    OutlinedTextField(
                        message,
                        { if (!pending) message = it },
                        Modifier.fillMaxWidth().heightIn(min = 96.dp).padding(vertical = 4.dp),
                        label = { Text("First message") },
                        enabled = !pending && !cloud.busy,
                        shape = androidx.compose.foundation.shape.RoundedCornerShape(12.dp),
                    )
                    if (files.isNotEmpty())
                        FileStrip(files.map { it.id to it.name }, enabled = !pending && !cloud.busy) { id ->
                            files = files.filterNot { it.id == id }
                        }
                    TextButton({ picker.launch(arrayOf("*/*")) }, enabled = !pending && !cloud.busy) {
                        Icon(Icons.Outlined.AttachFile, null, Modifier.size(16.dp))
                        Text("Add files")
                    }
                    Text(
                        "Runs this repository and agent on a cloud computer. The chat opens right away and the agent answers once the computer is up.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    CompactAction(
                        "Start cloud chat",
                        !cloud.busy &&
                            (pending ||
                                (selectedProject != null &&
                                    cloud.provider.isNotEmpty() &&
                                    cloud.catalog.any { it.id == agent } &&
                                    model.isNotEmpty() &&
                                    blocker == null &&
                                    !needsConnection)),
                    ) {
                        val chosen = selectedProject ?: return@CompactAction
                        val levels =
                            cloud.catalog.firstOrNull { it.id == agent }
                                ?.models?.firstOrNull { it.id == model }
                                ?.reasoning?.options?.map { it.id }.orEmpty()
                        cloud.launch(
                            CloudViewModel.Launch(
                                chosen,
                                agent,
                                model,
                                reasoning["reasoning"]?.takeIf { it in levels },
                                runtimeMode,
                                size.ifEmpty { null },
                                branch,
                                message,
                                files,
                            )
                        ) { launched ->
                            NewChatMemory.update {
                                it.pick(launched.agent, launched.model)
                                    .pick(chosen.projectId, chosen.repository, NewChatChoices.CLOUD_PLACE)
                                    .copy(cloud = true)
                            }
                            message = ""
                            files = emptyList()
                            workspace.openCloudLaunch(launched.chat, launched.prompt, launched.agent, launched.model)
                            onClose()
                        }
                    }
                } else {
                    cloud.auth.array("providers").forEach { row ->
                        ListItem(
                            headlineContent = { Text(row.text("providerId") ?: "Agent") },
                            supportingContent = {
                                Text(row.text("accountLabel") ?: row.text("state") ?: "Unknown")
                            },
                            colors =
                                ListItemDefaults.colors(
                                    containerColor = MaterialTheme.colorScheme.surface
                                ),
                        )
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        CompactAction("Sign in to Codex", !cloud.busy) { cloud.login("codex") }
                        CompactAction("Sign in to Grok", !cloud.busy) { cloud.login("grok") }
                    }
                    if (cloud.operation.text("state") == "authorizing") {
                        SelectionContainer {
                            Text(
                                cloud.operation.text("verificationCode").orEmpty(),
                                style = MaterialTheme.typography.titleMedium,
                            )
                        }
                        cloud.operation.text("verificationUrl")?.let { address ->
                            if (address.startsWith("https://"))
                                TextButton(onClick = { openUri(Uri.parse(address)) }) {
                                    Text("Open sign-in page")
                                }
                        }
                        Text("Waiting for sign-in…", style = MaterialTheme.typography.bodySmall)
                        TextButton(onClick = { cloud.cancelLogin() }) { Text("Cancel sign-in") }
                    }
                    Spacer(Modifier.height(16.dp))
                    Text("Connect with a credential", style = MaterialTheme.typography.titleSmall)
                    CloudPicker(
                        "Agent",
                        credentialProvider,
                        listOf("claude", "codex", "cursor", "grok").map {
                            it to it.replaceFirstChar(Char::uppercaseChar)
                        },
                    ) {
                        credentialProvider = it
                    }
                    CloudPicker(
                        "Authentication",
                        method,
                        listOf("api-key" to "API key", "subscription" to "Subscription token"),
                    ) {
                        method = it
                    }
                    CompactField("Credential", credential, { credential = it }, secret = true)
                    CompactAction("Connect agent", !cloud.busy && credential.isNotBlank()) {
                        cloud.configure(credentialProvider, method, credential) { credential = "" }
                    }
                    Text(
                        "Credentials are encrypted on this device for your cloud authentication service.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
    }
    if (modelMenu)
        ModelPickerSheet(
            cloud.catalog,
            agent,
            model,
            { modelMenu = false },
            remembers = true,
            options = reasoning,
            onOptions = { reasoning = it },
        ) { pickedAgent, pickedModel ->
            agent = pickedAgent
            model = pickedModel
        }
}

@Composable
private fun Notice(text: String, icon: androidx.compose.ui.graphics.vector.ImageVector? = null) {
    Row(
        Modifier.fillMaxWidth().padding(vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (icon != null)
            Icon(icon, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(text, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}
