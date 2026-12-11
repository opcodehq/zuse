package sh.zuse.android

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import sh.zuse.core.*

/** The chat checkout's uncommitted changes, as a pane beside the chat. Tapping a file opens it. */
@Composable
fun ChangesPane(workspace: WorkspaceViewModel, openFile: (String) -> Unit) {
    var scope by rememberSaveable { mutableStateOf("unstaged") }
    // Its sessions share the checkout, so switching between them reloads the same changes.
    LaunchedEffect(scope, workspace.selectedSession?.id, workspace.connected) {
        if (workspace.connected) workspace.loadDiff(scope)
    }
    DisposableEffect(Unit) { onDispose { workspace.closeDiff() } }
    Column(Modifier.fillMaxSize()) {
        Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
            val scopes = listOf("unstaged", "staged", "branch")
            Box(Modifier.weight(1f)) {
                CompactTabs(listOf("Working tree", "Staged", "Branch"), scopes.indexOf(scope)) {
                    scope = scopes[it]
                }
            }
            SmallIcon(Icons.Outlined.Refresh, "Refresh changes", { workspace.loadDiff(scope) }, enabled = workspace.connected)
        }
        if (!workspace.connected)
            PaneUnavailable(Icons.Outlined.Difference, "Connect to your computer to see this chat's changes.")
        else {
            if (workspace.diffLoading) LinearProgressIndicator(Modifier.fillMaxWidth())
            LazyColumn(
                Modifier.weight(1f).fillMaxWidth(),
                contentPadding = PaddingValues(vertical = 12.dp),
            ) {
                workspace.patches.forEach { patch ->
                    item(key = "path:${patch.path}") {
                        Text(
                            patch.path,
                            Modifier.clickable { openFile(patch.path) }
                                .fillMaxWidth()
                                .background(MaterialTheme.colorScheme.surfaceContainerHigh)
                                .padding(12.dp),
                            style = MaterialTheme.typography.labelMedium,
                            fontFamily = FontFamily.Monospace,
                        )
                    }
                    if (patch.error != null || patch.mode == "binary" || patch.truncated)
                        item(key = "note:${patch.path}") {
                            Text(
                                patch.error
                                    ?: if (patch.mode == "binary") "Binary file changed"
                                    else "Patch truncated by server",
                                Modifier.padding(12.dp),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    itemsIndexed(
                        patch.lines,
                        key = { index, _ -> "${patch.path}:$index" },
                        contentType = { _, _ -> "diff" },
                    ) { _, line ->
                        val color =
                            when (line.kind) {
                                DiffLine.Kind.ADDITION -> Color(0x24269A3B)
                                DiffLine.Kind.DELETION -> Color(0x24D93F4C)
                                else -> Color.Transparent
                            }
                        Row(
                            Modifier.fillMaxWidth()
                                .background(color)
                                .padding(horizontal = 8.dp, vertical = 2.dp)
                        ) {
                            Text(
                                line.oldLine?.toString().orEmpty(),
                                Modifier.width(34.dp),
                                style =
                                    MaterialTheme.typography.labelSmall.copy(
                                        fontSize = 10.sp,
                                        lineHeight = 20.sp,
                                    ),
                                fontFamily = FontFamily.Monospace,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            Text(
                                line.newLine?.toString().orEmpty(),
                                Modifier.width(34.dp),
                                style =
                                    MaterialTheme.typography.labelSmall.copy(
                                        fontSize = 10.sp,
                                        lineHeight = 20.sp,
                                    ),
                                fontFamily = FontFamily.Monospace,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            androidx.compose.foundation.text.selection.SelectionContainer {
                                Text(
                                    line.text,
                                    fontFamily = FontFamily.Monospace,
                                    style =
                                        MaterialTheme.typography.bodySmall.copy(
                                            fontSize = 11.sp,
                                            lineHeight = 20.sp,
                                        ),
                                    color =
                                        if (line.kind == DiffLine.Kind.HEADER) Color(0xFFA63AA5)
                                        else MaterialTheme.colorScheme.onSurface,
                                    modifier = Modifier.horizontalScroll(rememberScrollState()),
                                )
                            }
                        }
                    }
                }
                if (!workspace.diffLoading && workspace.patches.isEmpty())
                    item {
                        Text(
                            "No changes",
                            Modifier.padding(24.dp),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
            }
        }
    }
}

/** One file from the checkout, read-only, with line numbers. */
@Composable
fun FileContentsPane(workspace: WorkspaceViewModel, chatId: String, path: String) {
    var lines by remember(path) { mutableStateOf<List<String>?>(null) }
    var failure by remember(path) { mutableStateOf<String?>(null) }
    var attempt by remember(path) { mutableIntStateOf(0) }
    // Restarts when a connection arrives, so a file opened offline fills in once connected.
    LaunchedEffect(path, workspace.connected, workspace.selectedSession?.id, attempt) {
        if (!workspace.connected) {
            if (lines == null) failure = "Connect to your computer to read this file."
            return@LaunchedEffect
        }
        failure = null
        try {
            lines =
                workspace.paneClient?.let { WorkspaceFiles(it, chatId).read(path) }
                    ?: workspace.readFile(path)
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            failure = error.message ?: "Couldn't open this file."
        }
    }
    Column(Modifier.fillMaxSize()) {
        if (path.contains('/'))
            Text(
                path,
                Modifier.fillMaxWidth().padding(horizontal = 18.dp).padding(bottom = 6.dp),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = androidx.compose.ui.text.style.TextOverflow.StartEllipsis,
            )
        val shown = lines
        when {
            failure != null && shown == null ->
                PaneUnavailable(Icons.Outlined.ErrorOutline, failure.orEmpty(), "Try again") { attempt++ }
            shown == null ->
                Box(Modifier.fillMaxSize(), contentAlignment = androidx.compose.ui.Alignment.Center) {
                    CircularProgressIndicator()
                }
            else ->
                LazyColumn(
                    Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(start = 8.dp, end = 16.dp, bottom = 24.dp),
                ) {
                    itemsIndexed(shown, contentType = { _, _ -> "line" }) { index, text ->
                        Row(Modifier.padding(vertical = 1.dp)) {
                            Text(
                                "${index + 1}",
                                Modifier.width(40.dp).padding(end = 10.dp),
                                style = MaterialTheme.typography.labelSmall.copy(fontSize = 11.sp, lineHeight = 18.sp),
                                fontFamily = FontFamily.Monospace,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                textAlign = androidx.compose.ui.text.style.TextAlign.End,
                            )
                            androidx.compose.foundation.text.selection.SelectionContainer {
                                Text(
                                    text.ifEmpty { " " },
                                    fontFamily = FontFamily.Monospace,
                                    style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp, lineHeight = 18.sp),
                                    softWrap = false,
                                    modifier = Modifier.horizontalScroll(rememberScrollState()),
                                )
                            }
                        }
                    }
                }
        }
    }
}
