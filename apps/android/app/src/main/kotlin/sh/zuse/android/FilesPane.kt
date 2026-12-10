package sh.zuse.android

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Article
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import sh.zuse.core.*

/** A chat checkout's folders, loaded as they are opened, and file-name search. */
class FileTreeModel(val chatId: String) {
    var children by mutableStateOf<Map<String, List<WorkspaceFileEntry>>>(emptyMap())
        private set

    var expanded by mutableStateOf<Set<String>>(emptySet())
        private set

    var loading by mutableStateOf<Set<String>>(emptySet())
        private set

    var failure by mutableStateOf<String?>(null)
        private set

    var results by mutableStateOf<List<WorkspaceFileEntry>?>(null)
        private set

    var searching by mutableStateOf(false)
        private set

    val rows: List<FileTree.Row>
        get() = FileTree.rows(children, expanded)

    val loaded: Boolean
        get() = "" in children

    suspend fun loadRoot(rpc: RpcClient?) {
        if (!loaded) load("", rpc)
    }

    /** Opens or closes a folder; its entries load the first time it opens. */
    suspend fun toggle(folder: WorkspaceFileEntry, rpc: RpcClient?) {
        if (folder.path in expanded) {
            expanded = expanded - folder.path
            return
        }
        expanded = expanded + folder.path
        if (folder.path !in children) load(folder.path, rpc)
    }

    suspend fun refresh(rpc: RpcClient?) {
        for (folder in listOf("") + expanded.sorted()) load(folder, rpc)
    }

    private suspend fun load(folder: String, rpc: RpcClient?) {
        if (rpc == null) {
            failure = "Connect to your computer to browse its files."
            return
        }
        loading = loading + folder
        try {
            children = children + (folder to WorkspaceFiles(rpc, chatId).list(folder))
            if (folder.isEmpty()) failure = null
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            if (folder.isEmpty()) failure = error.message ?: "Couldn't load files."
            else expanded = expanded - folder
        } finally {
            loading = loading - folder
        }
    }

    suspend fun search(query: String, rpc: RpcClient?) {
        val trimmed = query.trim()
        if (trimmed.isEmpty()) {
            results = null
            return
        }
        rpc ?: return
        // Typing settles before asking the computer.
        delay(220)
        searching = true
        try {
            results = WorkspaceFiles(rpc, chatId).search(trimmed)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            results = emptyList()
        } finally {
            searching = false
        }
    }
}

/** The Files pane: a searchable tree. Folders open in place; files open as their own pane. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FilesPane(model: FileTreeModel, rpc: RpcClient?, openFile: (WorkspaceFileEntry) -> Unit) {
    var query by remember { mutableStateOf("") }
    val scope = rememberCoroutineScope()
    var refreshing by remember { mutableStateOf(false) }
    LaunchedEffect(rpc) { model.loadRoot(rpc) }
    LaunchedEffect(query, rpc) { model.search(query, rpc) }
    Column(Modifier.fillMaxSize()) {
        PaneSearchField(query, { query = it }, "Search files", Modifier.padding(horizontal = 16.dp).padding(bottom = 8.dp))
        val results = model.results
        val failure = model.failure
        when {
            results != null ->
                if (results.isEmpty() && !model.searching)
                    PaneUnavailable(Icons.Outlined.SearchOff, "No files match “${query.trim()}”.")
                else
                    LazyColumn(Modifier.fillMaxSize().semantics { contentDescription = "Matching files" }) {
                        items(results, key = { "result:${it.path}" }) { entry ->
                            FileRow(entry, depth = 0, expanded = false, showsPath = true) {
                                if (entry.isDirectory) query = "" else openFile(entry)
                            }
                        }
                    }
            failure != null && !model.loaded ->
                PaneUnavailable(Icons.Outlined.FolderOff, failure, if (rpc != null) "Try again" else null) {
                    scope.launch { model.refresh(rpc) }
                }
            !model.loaded ->
                Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
            model.rows.isEmpty() ->
                PaneUnavailable(Icons.Outlined.Folder, "No files", if (rpc != null) "Reload" else null) {
                    scope.launch { model.refresh(rpc) }
                }
            else ->
                PullToRefreshBox(
                    refreshing,
                    onRefresh = {
                        scope.launch {
                            refreshing = true
                            try {
                                model.refresh(rpc)
                            } finally {
                                refreshing = false
                            }
                        }
                    },
                    Modifier.fillMaxSize(),
                ) {
                    LazyColumn(Modifier.fillMaxSize().semantics { contentDescription = "Workspace files" }) {
                        items(model.rows, key = { it.id }) { row ->
                            FileRow(
                                row.entry,
                                row.depth,
                                expanded = row.entry.path in model.expanded,
                                loading = row.entry.path in model.loading,
                            ) {
                                if (row.entry.isDirectory) scope.launch { model.toggle(row.entry, rpc) }
                                else openFile(row.entry)
                            }
                        }
                    }
                }
        }
    }
}

@Composable
private fun FileRow(
    entry: WorkspaceFileEntry,
    depth: Int,
    expanded: Boolean,
    loading: Boolean = false,
    showsPath: Boolean = false,
    onClick: () -> Unit,
) {
    val turn by animateFloatAsState(if (expanded) 90f else 0f, label = "chevron")
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 44.dp)
            .clickable(onClick = onClick)
            .padding(start = 16.dp + 20.dp * depth, end = 16.dp)
            .semantics(mergeDescendants = true) {
                if (entry.isDirectory) stateDescription = if (expanded) "Open" else "Closed"
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(
            fileIcon(entry),
            null,
            Modifier.size(20.dp),
            tint = if (entry.isDirectory) Color(0xFF3B82F6) else MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Column(Modifier.weight(1f, fill = false)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                Text(
                    entry.name,
                    style = MaterialTheme.typography.bodyMedium.copy(fontSize = 15.sp),
                    color =
                        if (entry.ignored) MaterialTheme.colorScheme.onSurfaceVariant
                        else MaterialTheme.colorScheme.onSurface,
                    maxLines = 1,
                    overflow = TextOverflow.MiddleEllipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                if (entry.isDirectory && !showsPath) {
                    if (loading) CircularProgressIndicator(Modifier.size(10.dp), strokeWidth = 1.5.dp)
                    else
                        Icon(
                            Icons.Outlined.ChevronRight,
                            null,
                            Modifier.size(14.dp).rotate(turn),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f),
                        )
                }
            }
            if (showsPath && entry.path != entry.name)
                Text(
                    entry.path,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.StartEllipsis,
                )
        }
    }
}

/** A file's kind at a glance: folders, then an icon by extension. */
private fun fileIcon(entry: WorkspaceFileEntry): ImageVector {
    if (entry.isDirectory) return Icons.Outlined.Folder
    val name = entry.name.lowercase()
    if (name.startsWith(".git")) return Icons.Outlined.AccountTree
    return when (name.substringAfterLast('.', "")) {
        "md", "markdown", "txt", "rst" -> Icons.AutoMirrored.Outlined.Article
        "json", "toml", "yaml", "yml", "lock", "plist", "xml" -> Icons.Outlined.DataObject
        "png", "jpg", "jpeg", "gif", "svg", "webp", "heic" -> Icons.Outlined.Image
        "sh", "zsh", "bash", "fish" -> Icons.Outlined.Terminal
        "html", "css" -> Icons.Outlined.Language
        "swift", "rs", "ts", "tsx", "js", "jsx", "py", "go", "rb", "kt", "java", "c", "h", "cpp", "m" ->
            Icons.Outlined.Code
        else -> Icons.Outlined.Description
    }
}

/** The rounded search field the list panes share. */
@Composable
fun PaneSearchField(value: String, onChange: (String) -> Unit, prompt: String, modifier: Modifier = Modifier) {
    Row(
        modifier
            .fillMaxWidth()
            .height(40.dp)
            .background(MaterialTheme.colorScheme.onSurface.copy(alpha = .06f), CircleShape)
            .padding(horizontal = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(Icons.Outlined.Search, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Box(Modifier.weight(1f)) {
            if (value.isEmpty())
                Text(prompt, style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
            BasicTextField(
                value,
                onChange,
                Modifier.fillMaxWidth().semantics { contentDescription = prompt },
                singleLine = true,
                textStyle = MaterialTheme.typography.bodyLarge.copy(color = MaterialTheme.colorScheme.onSurface),
                cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                keyboardOptions =
                    KeyboardOptions(
                        capitalization = KeyboardCapitalization.None,
                        autoCorrectEnabled = false,
                        imeAction = ImeAction.Search,
                    ),
            )
        }
        if (value.isNotEmpty())
            Icon(
                Icons.Outlined.Cancel,
                "Clear search",
                Modifier.size(18.dp).clickable { onChange("") },
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
    }
}
