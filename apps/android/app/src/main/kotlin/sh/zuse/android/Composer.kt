@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package sh.zuse.android

import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import sh.zuse.core.*

@Composable
fun Composer(workspace: WorkspaceViewModel) {
    var focused by remember { mutableStateOf(false) }
    var modelMenu by remember { mutableStateOf(false) }
    val dictation = rememberDictation()
    LaunchedEffect(dictation.problem) {
        dictation.problem?.let {
            workspace.error = it
            dictation.problem = null
        }
    }
    // Leaving the chat stops listening, so its words don't land in another one.
    LaunchedEffect(workspace.selectedSession?.id) { dictation.end() }
    val focus = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    val input = remember { androidx.compose.ui.focus.FocusRequester() }
    // A chat created from the new chat screen keeps writing focus, so the screen does not jump.
    LaunchedEffect(workspace.inputsReady) {
        if (workspace.focusComposer && workspace.inputsReady) {
            withFrameNanos {}
            runCatching { input.requestFocus() }
            workspace.focusComposer = false
        }
    }
    BackHandler(focused) {
        focus.clearFocus()
        keyboard?.hide()
    }
    val expanded =
        focused ||
            modelMenu ||
            dictation.active ||
            workspace.draft.isNotEmpty() ||
            workspace.attachments.isNotEmpty() ||
            workspace.sharing.here.isNotEmpty() ||
            workspace.uploading
    val inset by
        animateDpAsState(if (expanded) 12.dp else 24.dp, tween(180), label = "composer inset")
    val picker =
        rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
            uri?.let { workspace.attach(listOf(it)) }
        }
    val running = workspace.activeTurnId != null
    // Mid-turn a written message is a follow-up, and the host queues it.
    val hasDraft = workspace.draft.isNotBlank() || workspace.attachments.isNotEmpty()
    val stopping = running && !hasDraft
    val placeholder =
        when {
            dictation.active -> "Listening…"
            workspace.source != null && !workspace.connected && !workspace.cloudTakesMessages -> "Reconnecting to your computer…"
            running -> "Send a follow-up…"
            workspace.interns.lead?.coordinatorChatId.let { it != null && it == workspace.selectedSession?.id } -> "Ask Lead"
            else -> "Ask Zuse"
        }
    val sendEnabled =
        if (stopping) workspace.connected
        else
            workspace.inputsReady &&
                !workspace.sending &&
                !workspace.uploading &&
                workspace.sharing.here.isEmpty() &&
                (workspace.draft.isNotBlank() || workspace.attachments.isNotEmpty())
    val session = workspace.selectedSession
    Box(
        Modifier.fillMaxWidth()
            .imePadding()
            .padding(start = inset, end = inset, top = 8.dp, bottom = 12.dp)
    ) {
        ComposerFrame(
            workspace.draft,
            workspace::updateDraft,
            expanded,
            workspace.canType,
            placeholder = placeholder,
            onFocus = { focused = it },
            focusRequester = input,
            topContent = {
                WaitingFiles(workspace)
                if (workspace.attachments.isNotEmpty())
                    Row(
                        Modifier.padding(12.dp).horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        workspace.attachments.forEach { ref ->
                            Row(
                                Modifier.clip(RoundedCornerShape(12.dp))
                                    .background(MaterialTheme.colorScheme.secondaryContainer)
                                    .clickable { workspace.removeAttachment(ref) }
                                    .height(28.dp)
                                    .padding(horizontal = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Text(
                                    ref.text("originalName") ?: "Attachment",
                                    style = MaterialTheme.typography.labelMedium,
                                    maxLines = 1,
                                )
                                Icon(
                                    ZuseIcons.Close,
                                    "Remove attachment",
                                    Modifier.size(12.dp),
                                )
                            }
                        }
                    }
            },
            leadingAction = {
                SmallIcon(
                    ZuseIcons.Plus,
                    "Add attachment",
                    { picker.launch(arrayOf("*/*")) },
                    workspace.synced && !workspace.uploading,
                )
                if (workspace.uploading && workspace.sharing.sending == null)
                    CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp)
            },
            trailingAction = {
                if (expanded)
                    ModelTrigger(
                        modelLabel(
                            workspace.catalog,
                            session?.providerId.orEmpty(),
                            session?.model.orEmpty(),
                        ),
                        provider = session?.providerId.orEmpty(),
                        login = session?.let { loginInUse(workspace.logins.orEmpty(), it.providerId, it.model, it.account) },
                        blocked = workspace.modelsBlocked,
                    ) {
                        val blocked = workspace.modelsBlocked
                        if (blocked != null) workspace.error = blocked
                        else {
                            modelMenu = true
                            workspace.refreshModels()
                        }
                    }
                if (expanded)
                    DictationButton(
                        dictation,
                        { workspace.draft },
                        workspace::updateDraft,
                        enabled = workspace.canType,
                    )
                ComposerSend(sendEnabled, stopping) {
                    dictation.end()
                    if (stopping) workspace.stop() else workspace.send()
                }
            },
        )
    }
    if (modelMenu && session != null)
        ModelPickerSheet(
            workspace.catalog,
            session.providerId,
            session.model,
            { modelMenu = false },
            options = workspace.selectedModelOptions,
            onOptions = { workspace.selectedModelOptions = it },
            logins = workspace.logins.orEmpty(),
            account = session.account,
            onAccount = workspace::changeAccount,
            problem = workspace.modelsProblem,
            onRetry = workspace::refreshModels,
        ) { agent, model ->
            workspace.changeModel(agent, model)
        }
}

/** Shared chat/new-chat chrome; the input keeps its node, selection and IME across size changes. */
@Composable
fun ComposerFrame(
    value: String,
    onChange: (String) -> Unit,
    expanded: Boolean,
    enabled: Boolean = true,
    inputDescription: String = "Ask Zuse",
    placeholder: String = "Ask Zuse",
    onFocus: (Boolean) -> Unit = {},
    focusRequester: androidx.compose.ui.focus.FocusRequester? = null,
    topContent: @Composable () -> Unit = {},
    leadingAction: @Composable RowScope.() -> Unit,
    trailingAction: @Composable RowScope.() -> Unit,
) {
    // A pill at rest; it opens into a card, and the field keeps its node throughout.
    val radius by animateDpAsState(if (expanded) 18.dp else 22.dp, tween(180), label = "radius")
    val shape = RoundedCornerShape(radius)
    Surface(
        shape = shape,
        color = MaterialTheme.colorScheme.surfaceContainer,
        modifier =
            Modifier.fillMaxWidth()
                .border(.5.dp, MaterialTheme.colorScheme.outlineVariant, shape)
                .animateContentSize(tween(180))
                .semantics {
                    contentDescription = "Message composer"
                    stateDescription = if (expanded) "Expanded" else "Collapsed"
                },
    ) {
        Column {
            if (expanded) {
                val focus = LocalFocusManager.current
                // Pulling the handle down puts the keyboard away.
                Box(
                    Modifier.fillMaxWidth().height(16.dp).pointerInput(focus) {
                        detectVerticalDragGestures { _, amount -> if (amount > 0) focus.clearFocus() }
                    },
                    contentAlignment = Alignment.Center,
                ) {
                    Box(
                        Modifier.size(32.dp, 4.dp)
                            .clip(CircleShape)
                            .background(MaterialTheme.colorScheme.onSurface.copy(alpha = .14f))
                    )
                }
            }
            topContent()
            Box(Modifier.fillMaxWidth()) {
                val style =
                    MaterialTheme.typography.bodyLarge.copy(
                        fontSize = if (expanded) 17.sp else 16.sp,
                        lineHeight = if (expanded) 24.sp else 22.sp,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                BasicTextField(
                    value,
                    onChange,
                    enabled = enabled,
                    cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                    textStyle = style,
                    maxLines = 6,
                    modifier =
                        Modifier.fillMaxWidth()
                            .then(
                                if (focusRequester != null) Modifier.focusRequester(focusRequester)
                                else Modifier
                            )
                            .onFocusChanged { onFocus(it.isFocused) }
                            .then(
                                if (expanded) Modifier.heightIn(min = 96.dp, max = 196.dp)
                                else Modifier.heightIn(min = 44.dp)
                            )
                            .padding(
                                start = if (expanded) 16.dp else 46.dp,
                                end = if (expanded) 16.dp else 48.dp,
                                top = if (expanded) 4.dp else 0.dp,
                                bottom = if (expanded) 52.dp else 0.dp,
                            )
                            .semantics { contentDescription = inputDescription },
                    decorationBox = { inner ->
                        Box(
                            Modifier.fillMaxWidth(),
                            contentAlignment =
                                if (expanded) Alignment.TopStart else Alignment.CenterStart,
                        ) {
                            if (value.isEmpty())
                                Text(
                                    placeholder,
                                    style = style,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            inner()
                        }
                    },
                )
                Row(
                    Modifier.align(Alignment.BottomCenter)
                        .fillMaxWidth()
                        .height(44.dp)
                        .padding(horizontal = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    leadingAction()
                    Spacer(Modifier.weight(1f))
                    trailingAction()
                }
            }
        }
    }
}

@Composable
fun ComposerSend(
    enabled: Boolean,
    stopping: Boolean = false,
    label: String = if (stopping) "Stop response" else "Send message",
    onClick: () -> Unit,
) {
    IconButton(onClick, enabled = enabled, modifier = Modifier.size(44.dp)) {
        Box(
            Modifier.size(32.dp)
                .clip(CircleShape)
                .background(
                    if (stopping) MaterialTheme.colorScheme.surfaceContainerHigh
                    else if (enabled) sendFill
                    else MaterialTheme.colorScheme.onSurface.copy(alpha = .12f)
                ),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                if (stopping) ZuseIcons.Stop else ZuseIcons.ArrowUp,
                label,
                Modifier.size(if (stopping) 20.dp else 17.dp),
                tint =
                    if (stopping || !enabled) MaterialTheme.colorScheme.onSurfaceVariant
                    else Color.White,
            )
        }
    }
}

@Composable
fun ModelTrigger(
    name: String,
    enabled: Boolean = true,
    provider: String = "",
    /** Which of the agent's accounts is in use, where it has several. */
    login: AgentLogin? = null,
    /** Why the model can't be changed now: the button is dimmed, and a tap still says so. */
    blocked: String? = null,
    onClick: () -> Unit,
) {
    TextButton(
        onClick,
        enabled = enabled,
        modifier =
            Modifier.height(30.dp).alpha(if (blocked == null) 1f else .5f).semantics {
                blocked?.let { stateDescription = it }
            },
        shape = RoundedCornerShape(15.dp),
        colors = ButtonDefaults.textButtonColors(containerColor = chromeFill, disabledContainerColor = chromeFill),
        contentPadding = PaddingValues(horizontal = 10.dp),
    ) {
        // Until the chat says which agent it has, there is no logo to show.
        if (provider.isNotEmpty())
            ProviderMark(
                provider,
                15.dp,
                Modifier.padding(end = 5.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                model = name,
            )
        if (login != null)
            Text(
                login.initials,
                Modifier.padding(end = 5.dp)
                    .clip(CircleShape)
                    .background(MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .18f))
                    .padding(horizontal = 5.dp, vertical = 1.dp)
                    .semantics { contentDescription = "Account ${login.name}" },
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
            )
        Text(
            name.ifEmpty { "Choose model" },
            style = MaterialTheme.typography.labelMedium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.widthIn(max = 140.dp),
        )
    }
}


/**
 * Above the composer: follow-ups waiting for the agent to finish. Each can go into the running turn
 * (or be sent now when none runs), back into the composer, or away.
 */
@Composable
fun QueuedMessages(workspace: WorkspaceViewModel) {
    val rows = workspace.queue.rows
    androidx.compose.animation.AnimatedVisibility(rows.isNotEmpty()) {
        Surface(
            shape = RoundedCornerShape(18.dp),
            color = MaterialTheme.colorScheme.surfaceContainer,
            modifier =
                Modifier.fillMaxWidth()
                    .padding(start = 12.dp, end = 12.dp, top = 6.dp)
                    .border(.5.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(18.dp))
                    .semantics { contentDescription = "Queued messages" },
        ) {
            LazyColumn(Modifier.heightIn(max = 46.dp * 3.5f)) {
                items(rows, key = { it.id }) { row ->
                    QueuedRow(workspace, row)
                    if (row.id != rows.lastOrNull()?.id)
                        HorizontalDivider(
                            Modifier.padding(start = 40.dp),
                            thickness = .5.dp,
                            color = MaterialTheme.colorScheme.outlineVariant,
                        )
                }
            }
        }
    }
}

@Composable
private fun QueuedRow(workspace: WorkspaceViewModel, row: MessageQueue.Row) {
    val busy = row.id in workspace.actingOnQueue
    val online = workspace.connected || workspace.cloudTakesMessages
    val title =
        SentMessage.line(row.text).ifEmpty {
            if (row.files == 1) "1 file" else "${row.files} files"
        }
    Row(
        Modifier.fillMaxWidth().height(46.dp).padding(start = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            Modifier.weight(1f)
                .fillMaxHeight()
                // Only with every file of it: a local computer's queue doesn't say which they are.
                .clickable(
                    enabled = online && !busy && !row.editing && row.files == row.attachments.size,
                    onClickLabel = "Edit in the composer",
                ) {
                    workspace.rewrite(row)
                }
                .semantics(mergeDescendants = true) { contentDescription = "Queued: $title" },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(
                if (workspace.queue.paused) ZuseIcons.Pause else ZuseIcons.ClockCircle,
                null,
                Modifier.size(16.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Column {
                Text(
                    title,
                    style = MaterialTheme.typography.bodyMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                row.waitText?.let {
                    Text(
                        it,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        if (busy) {
            Box(Modifier.size(44.dp), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp)
            }
        } else {
            if (!row.editing) {
                TextButton(
                    { workspace.actOnQueue(QueueAction.Send, row) },
                    enabled = online,
                    modifier = Modifier.height(32.dp),
                    contentPadding = PaddingValues(horizontal = 12.dp),
                    colors =
                        ButtonDefaults.textButtonColors(
                            containerColor = MaterialTheme.colorScheme.onSurface.copy(alpha = .08f),
                            contentColor = MaterialTheme.colorScheme.onSurface,
                        ),
                ) {
                    Text("Send now", style = MaterialTheme.typography.labelMedium)
                }
            }
            SmallIcon(
                ZuseIcons.Close,
                "Remove queued message",
                { workspace.actOnQueue(QueueAction.Remove, row) },
                online,
            )
        }
    }
}
