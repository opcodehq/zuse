package sh.zuse.android

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import sh.zuse.core.*

/**
 * One Drive document: rendered Markdown, its version history, and editing. As a pane ([embedded])
 * history and editing sit above the text instead of in a header.
 */
@Composable
internal fun InternDocumentScreen(
    store: InternStore,
    internID: String,
    path: String,
    onBack: (() -> Unit)?,
    embedded: Boolean = false,
) {
    val intern = store.intern(internID)
    var versions by remember(internID, path) { mutableStateOf<List<InternFile>>(emptyList()) }
    var shown by remember(internID, path) { mutableStateOf<Int?>(null) }
    var problem by remember { mutableStateOf<String?>(null) }
    var editing by remember { mutableStateOf(false) }
    var restoring by remember { mutableStateOf<InternFile?>(null) }
    val scope = rememberCoroutineScope()
    val latest = versions.maxByOrNull { it.version }
    val current = shown?.let { version -> versions.firstOrNull { it.version == version } } ?: latest
    suspend fun load() {
        try {
            versions = store.files(internID, history = true).filter { it.path == path }
            problem = if (versions.isEmpty()) "This document has no saved versions." else null
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            problem = error.message ?: "Couldn’t open this document."
        }
    }
    LaunchedEffect(internID, intern?.revision, store.connected) { load() }
    val actions: @Composable () -> Unit = {
        JoinedButtons {
            if (versions.size > 1) {
                var menu by remember { mutableStateOf(false) }
                Box {
                    JoinedIconButton(ZuseIcons.History, "History", Joined.Start, { menu = true })
                    ZuseMenu(menu, { menu = false }) {
                        MenuLabel("Version")
                        versions.sortedByDescending { it.version }.forEach { file ->
                            val isLatest = file.version == latest?.version
                            MenuItem(
                                if (isLatest) "Version ${file.version} · Latest" else "Version ${file.version}",
                                selected = (shown ?: latest?.version) == file.version,
                            ) {
                                shown = if (isLatest) null else file.version
                            }
                        }
                    }
                }
            }
            JoinedIconButton(
                ZuseIcons.Pen,
                "Edit",
                if (versions.size > 1) Joined.End else Joined.Alone,
                { editing = true },
                enabled = latest != null && intern != null,
            )
        }
    }
    Column(Modifier.fillMaxSize()) {
        if (!embedded) InternPageHeader(InternDrive.title(path), onBack, actions)
        Column(
            Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (embedded && latest != null) Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) { actions() }
            val file = current
            when {
                file != null -> {
                    if (latest != null && file.version != latest.version)
                        Row(
                            Modifier.fillMaxWidth()
                                .clip(RoundedCornerShape(12.dp))
                                .background(MaterialTheme.colorScheme.surfaceContainer)
                                .padding(horizontal = 12.dp, vertical = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Icon(ZuseIcons.History, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                            Text("Version ${file.version} of ${latest.version}", Modifier.weight(1f), fontSize = 15.sp)
                            TextButton(
                                onClick = { restoring = file },
                                enabled = intern != null && store.busy[internID] == null,
                            ) {
                                Text("Restore", fontWeight = FontWeight.SemiBold)
                            }
                            TextButton(onClick = { shown = null }) { Text("Latest") }
                        }
                    if (file.content.isBlank())
                        Text("This version is empty.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                    else Markdown(file.content)
                }
                problem != null ->
                    NativeEmptyState(ZuseIcons.Magnifer, "Couldn’t open ${InternDrive.title(path)}", problem!!)
                else -> Box(Modifier.fillMaxWidth().padding(top = 60.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
            }
        }
    }
    val base = latest
    if (editing && base != null && intern != null)
        InternDocumentEditor(store, internID, base, onDismiss = { editing = false }) { content ->
            val saved = store.perform(InternAction.WriteFile(path, content, base.version), intern, "Save")
            if (saved) load()
            saved
        }
    restoring?.let { file ->
        InternConfirm(
            "Restore version ${file.version}?",
            "Restoring saves it as a new version. Nothing is lost.",
            "Restore version ${file.version}",
            destructive = false,
            onDismiss = { restoring = null },
        ) {
            val base = latest ?: return@InternConfirm
            val owner = intern ?: return@InternConfirm
            scope.launch {
                if (store.perform(InternAction.RestoreFile(path, file.version, base.version), owner, "Restore")) {
                    shown = null
                    load()
                }
            }
        }
    }
    InternFailureAlert(store, internID, "Couldn’t save ${InternDrive.title(path)}")
}

/** Editing a document's Markdown over the whole window, with Cancel and Save in its header. */
@Composable
private fun InternDocumentEditor(
    store: InternStore,
    internID: String,
    file: InternFile,
    onDismiss: () -> Unit,
    save: suspend (String) -> Boolean,
) {
    var text by remember(file.path, file.version) { mutableStateOf(file.content) }
    var saving by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
    Dialog(
        onDismissRequest = { if (!saving) onDismiss() },
        properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
        Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
            Column(Modifier.fillMaxSize().systemBarsPadding().imePadding()) {
                Row(Modifier.fillMaxWidth().heightIn(min = 52.dp).padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    TextButton(onClick = onDismiss, enabled = !saving) { Text("Cancel") }
                    Text(
                        InternDrive.title(file.path),
                        Modifier.weight(1f).semantics { heading() },
                        fontSize = 17.sp,
                        fontWeight = FontWeight.SemiBold,
                        textAlign = TextAlign.Center,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    TextButton(
                        onClick = {
                            saving = true
                            scope.launch {
                                val saved =
                                    try {
                                        save(text)
                                    } finally {
                                        saving = false
                                    }
                                if (saved) onDismiss()
                            }
                        },
                        enabled = !saving && text != file.content,
                    ) {
                        if (saving) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                        else Text("Save", fontWeight = FontWeight.SemiBold)
                    }
                }
                store.failure[internID]?.let { failure ->
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(ZuseIcons.DangerTriangle, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.error)
                        Text(failure, fontSize = 13.sp, color = MaterialTheme.colorScheme.error)
                    }
                }
                BasicTextField(
                    text,
                    { text = it },
                    Modifier.weight(1f)
                        .fillMaxWidth()
                        .focusRequester(focus)
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 16.dp, vertical = 8.dp)
                        .semantics { contentDescription = "Document text" },
                    textStyle =
                        TextStyle(fontFamily = FontFamily.Monospace, fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurface),
                    cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                )
            }
        }
    }
}
