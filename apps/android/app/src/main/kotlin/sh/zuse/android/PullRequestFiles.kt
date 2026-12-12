@file:OptIn(ExperimentalFoundationApi::class)

package sh.zuse.android

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import sh.zuse.core.*

/** Lines shown per file before asking; long generated files stay cheap to scroll past. */
private const val LINE_BUDGET = 600

/** The Files tab: one collapsible section per file with a unified, numbered diff. */
@Composable
internal fun PullRequestFilesList(model: PullRequestDetailModel, bottomPadding: Dp) {
    val files = model.files
    val error = model.filesError
    val scope = rememberCoroutineScope()
    when {
        files != null && files.isEmpty() ->
            PullRequestUnavailable("No file changes", "This pull request doesn’t change any files.", Icons.Outlined.Description)
        files != null -> FilesList(files, bottomPadding)
        error != null ->
            PullRequestUnavailable("Couldn’t load the diff", error, Icons.Outlined.ErrorOutline) {
                scope.launch { model.loadFiles(force = true) }
            }
        else ->
            Column(
                Modifier.fillMaxWidth().padding(top = 80.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
                Text("Loading changes…", color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
    }
}

@Composable
private fun FilesList(files: List<PullRequestDiffFile>, bottomPadding: Dp) {
    var collapsed by remember(files) { mutableStateOf(setOf<String>()) }
    var viewed by remember(files) { mutableStateOf(setOf<String>()) }
    var revealed by remember(files) { mutableStateOf(setOf<String>()) }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = bottomPadding)) {
        item("summary") {
            Row(
                Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(if (files.size == 1) "1 file changed" else "${files.size} files changed", fontSize = 15.sp, fontWeight = FontWeight.Medium)
                PullRequestLineCounts(files.sumOf { it.additions }, files.sumOf { it.deletions })
                Spacer(Modifier.weight(1f))
                Text("${viewed.size}/${files.size} viewed", fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        files.forEach { file ->
            stickyHeader("header:${file.path}") {
                FileHeader(
                    file,
                    collapsed = file.path in collapsed,
                    viewed = file.path in viewed,
                    onToggle = { collapsed = collapsed.toggle(file.path) },
                    onViewed = {
                        viewed = viewed.toggle(file.path)
                        collapsed = if (file.path in viewed) collapsed + file.path else collapsed - file.path
                    },
                )
            }
            if (file.path !in collapsed) {
                when {
                    file.binary -> item("note:${file.path}") { FileNote("Binary file not shown", Icons.Outlined.Description) }
                    file.hunks.isEmpty() ->
                        item("note:${file.path}") {
                            val old = file.oldPath
                            if (file.change == PullRequestDiffFile.Change.Renamed && old != null)
                                FileNote("Renamed from $old without changes", Icons.Outlined.DriveFileRenameOutline)
                            else FileNote("No text changes", Icons.Outlined.Description)
                        }
                    else -> {
                        val (shown, remaining) = visibleHunks(file, file.path in revealed)
                        shown.forEach { hunk ->
                            item("hunk:${file.path}:${hunk.id}") {
                                Column(Modifier.padding(top = 4.dp)) {
                                    if (hunk.hiddenBefore > 0 || hunk.id > 0) UnmodifiedSeparator(hunk.hiddenBefore)
                                    PullRequestCodeBlock(hunk.lines)
                                }
                            }
                        }
                        if (remaining > 0)
                            item("more:${file.path}") {
                                FilledTonalButton(
                                    onClick = { revealed = revealed + file.path },
                                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp),
                                ) {
                                    Text("Show %,d more lines".format(remaining))
                                }
                            }
                    }
                }
                item("gap:${file.path}") { Spacer(Modifier.height(18.dp)) }
            }
        }
    }
}

private fun Set<String>.toggle(value: String) = if (value in this) this - value else this + value

private fun visibleHunks(file: PullRequestDiffFile, revealed: Boolean): Pair<List<PullRequestDiffHunk>, Int> {
    if (revealed) return file.hunks to 0
    var budget = LINE_BUDGET
    var remaining = 0
    val shown = mutableListOf<PullRequestDiffHunk>()
    for (hunk in file.hunks) {
        if (budget <= 0) {
            remaining += hunk.lines.size
            continue
        }
        val part = if (hunk.lines.size > budget) hunk.copy(lines = hunk.lines.take(budget)) else hunk
        remaining += hunk.lines.size - part.lines.size
        budget -= part.lines.size
        shown += part
    }
    return shown to remaining
}

@Composable
private fun FileHeader(
    file: PullRequestDiffFile,
    collapsed: Boolean,
    viewed: Boolean,
    onToggle: () -> Unit,
    onViewed: () -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    val clipboard = LocalClipboardManager.current
    Box(Modifier.background(MaterialTheme.colorScheme.background).padding(horizontal = 10.dp, vertical = 5.dp)) {
        Row(
            Modifier.fillMaxWidth()
                .height(46.dp)
                .clip(RoundedCornerShape(23.dp))
                .background(MaterialTheme.colorScheme.surfaceContainerHigh)
                .padding(start = 12.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                Modifier.weight(1f)
                    .fillMaxHeight()
                    .combinedClickable(onClick = onToggle, onLongClick = { menu = true })
                    .semantics(mergeDescendants = true) {
                        contentDescription = "${file.path}, ${if (collapsed) "collapsed" else "expanded"}"
                    },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    if (collapsed) Icons.Outlined.ChevronRight else Icons.Outlined.ExpandMore,
                    null,
                    Modifier.size(14.dp),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f),
                )
                val (icon, tint) = fileBadge(file)
                Icon(icon, null, Modifier.size(16.dp), tint = tint)
                Text(file.fileName, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (file.directory.isNotEmpty())
                    Text(
                        file.directory,
                        Modifier.weight(1f, fill = false),
                        fontSize = 13.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.StartEllipsis,
                    )
                Spacer(Modifier.weight(1f))
                PullRequestLineCounts(file.additions, file.deletions, 13.sp)
            }
            IconButton(onClick = onViewed, modifier = Modifier.size(36.dp)) {
                Icon(
                    if (viewed) Icons.Outlined.CheckBox else Icons.Outlined.CheckBoxOutlineBlank,
                    if (viewed) "Viewed" else "Mark as viewed",
                    Modifier.size(20.dp),
                    tint = if (viewed) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .7f),
                )
            }
        }
        ZuseMenu(menu, { menu = false }, alignEnd = false) {
            MenuItem("Copy path", Icons.Outlined.ContentCopy) {
                menu = false
                clipboard.setText(AnnotatedString(file.path))
            }
        }
    }
}

/** A small coloured mark for the file's type. */
@Composable
private fun fileBadge(file: PullRequestDiffFile): Pair<ImageVector, Color> {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    when (file.change) {
        PullRequestDiffFile.Change.Added -> return Icons.Outlined.AddBox to PullRequestTint.addition
        PullRequestDiffFile.Change.Deleted -> return Icons.Outlined.IndeterminateCheckBox to PullRequestTint.deletion
        PullRequestDiffFile.Change.Renamed -> return Icons.Outlined.DriveFileRenameOutline to Color(0xFF3B82F6)
        PullRequestDiffFile.Change.Modified -> {}
    }
    val icon =
        when (file.fileExtension) {
            "md", "txt", "rst" -> Icons.Outlined.Description
            "png", "jpg", "jpeg", "gif", "svg", "webp", "ico" -> Icons.Outlined.Image
            "json", "yml", "yaml", "toml", "lock", "plist" -> Icons.Outlined.Settings
            else -> Icons.Outlined.Code
        }
    val tint =
        when (file.fileExtension) {
            "rs" -> Color(0xFFDE6B33)
            "swift" -> Color(0xFFF08A24)
            "kt", "kts" -> Color(0xFF8E5CF6)
            "ts", "tsx" -> Color(0xFF3B82F6)
            "js", "jsx", "mjs" -> Color(0xFFCCA600)
            "py" -> Color(0xFF5B5FD6)
            "go" -> Color(0xFF29B6D8)
            else -> muted
        }
    return icon to tint
}

/** "↕ 218 unmodified lines", between hunks. */
@Composable
private fun UnmodifiedSeparator(count: Int) {
    Row(
        Modifier.fillMaxWidth().padding(vertical = 8.dp).semantics(mergeDescendants = true) {},
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        val rule = MaterialTheme.colorScheme.onSurface.copy(alpha = .07f)
        Box(Modifier.weight(1f).height(1.dp).background(rule))
        Row(
            Modifier.height(24.dp).clip(RoundedCornerShape(12.dp)).background(MaterialTheme.colorScheme.onSurface.copy(alpha = .06f)).padding(horizontal = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            Icon(Icons.Outlined.UnfoldMore, null, Modifier.size(12.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(
                if (count > 0) "%,d unmodified %s".format(count, if (count == 1) "line" else "lines") else "Next change",
                fontSize = 12.sp,
                fontWeight = FontWeight.Medium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Box(Modifier.weight(1f).height(1.dp).background(rule))
    }
}

@Composable
private fun FileNote(text: String, icon: ImageVector) {
    Row(
        Modifier.padding(horizontal = 22.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(icon, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(text, fontSize = 14.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}
