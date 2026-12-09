package sh.zuse.android

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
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
internal fun ZapperDocumentScreen(
    store: ZapperStore,
    zapperID: String,
    path: String,
    onBack: (() -> Unit)?,
    embedded: Boolean = false,
) {
    val zapper = store.zapper(zapperID)
    var versions by remember(zapperID, path) { mutableStateOf<List<ZapperFile>>(emptyList()) }
    var shown by remember(zapperID, path) { mutableStateOf<Int?>(null) }
    var problem by remember { mutableStateOf<String?>(null) }
    var editing by remember { mutableStateOf(false) }
    var restoring by remember { mutableStateOf<ZapperFile?>(null) }
    val scope = rememberCoroutineScope()
    val latest = versions.maxByOrNull { it.version }
    val current = shown?.let { version -> versions.firstOrNull { it.version == version } } ?: latest
    suspend fun load() {
        try {
            versions = store.files(zapperID, history = true).filter { it.path == path }
            problem = if (versions.isEmpty()) "This document has no saved versions." else null
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            problem = error.message ?: "Couldn’t open this document."
        }
    }
    LaunchedEffect(zapperID, zapper?.revision, store.connected) { load() }
    val actions: @Composable () -> Unit = {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (versions.size > 1) {
                var menu by remember { mutableStateOf(false) }
                Box {
                    SmallIcon(Icons.Outlined.History, "History", { menu = true })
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
            SmallIcon(Icons.Outlined.EditNote, "Edit", { editing = true }, enabled = latest != null && zapper != null)
        }
    }
    Column(Modifier.fillMaxSize()) {
        if (!embedded) ZapperPageHeader(ZapperDrive.title(path), onBack, actions)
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
                            Icon(Icons.Outlined.History, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                            Text("Version ${file.version} of ${latest.version}", Modifier.weight(1f), fontSize = 15.sp)
                            TextButton(
                                onClick = { restoring = file },
                                enabled = zapper != null && store.busy[zapperID] == null,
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
                    NativeEmptyState(Icons.Outlined.FindInPage, "Couldn’t open ${ZapperDrive.title(path)}", problem!!)
                else -> Box(Modifier.fillMaxWidth().padding(top = 60.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
            }
        }
    }
    val base = latest
    if (editing && base != null && zapper != null)
        ZapperAnswerSheet(
            ZapperDrive.title(base.path),
            "",
            "Write the document in Markdown",
            "Save",
            initial = base.content,
            monospace = true,
            onDismiss = { editing = false },
        ) { content ->
            val saved = store.perform(ZapperAction.WriteFile(path, content, base.version), zapper, "Save")
            if (saved) load()
            saved
        }
    restoring?.let { file ->
        ZapperConfirm(
            "Restore version ${file.version}?",
            "Restoring saves it as a new version. Nothing is lost.",
            "Restore version ${file.version}",
            destructive = false,
            onDismiss = { restoring = null },
        ) {
            val base = latest ?: return@ZapperConfirm
            val owner = zapper ?: return@ZapperConfirm
            scope.launch {
                if (store.perform(ZapperAction.RestoreFile(path, file.version, base.version), owner, "Restore")) {
                    shown = null
                    load()
                }
            }
        }
    }
    ZapperFailureAlert(store, zapperID, "Couldn’t save ${ZapperDrive.title(path)}")
}
