@file:OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)

package sh.zuse.android

import android.content.Intent
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import sh.zuse.core.*

/**
 * The pull request screens' own stack: the list, then a pull request, then any pull request linked
 * from it. Back pops one page; [onDepth] tells the host whether a pull request is in front.
 */
@Composable
internal fun PullRequestsTab(workspace: WorkspaceViewModel, onPair: () -> Unit, onDepth: (Int) -> Unit = {}) {
    val store = workspace.pullRequests
    var stack by rememberSaveable { mutableStateOf(listOf<String>()) }
    LaunchedEffect(stack.size) { onDepth(stack.size) }
    BackHandler(enabled = stack.isNotEmpty()) { stack = stack.dropLast(1) }
    val push: (PullRequestLink) -> Unit = { link -> if (stack.lastOrNull() != link.url) stack = stack + link.url }
    CompositionLocalProvider(LocalPullRequestOpener provides push) {
        val top = stack.lastOrNull()?.let(PullRequestLink::parse)
        if (top == null) PullRequestListScreen(workspace, onPair, open = push)
        else
            key(top.url) {
                PullRequestDetailScreen(store, top, onBack = { stack = stack.dropLast(1) })
            }
    }
}

@Composable
internal fun PullRequestListScreen(
    workspace: WorkspaceViewModel,
    onPair: () -> Unit,
    selectedUrl: String? = null,
    open: (PullRequestLink) -> Unit,
) {
    val store = workspace.pullRequests
    val model = remember(store) { PullRequestListModel(store) }
    var filterWire by rememberSaveable { mutableStateOf(PullRequestFilter.All.wire) }
    val filter = PullRequestFilter.wire(filterWire)
    var repository by rememberSaveable { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    var refreshing by remember { mutableStateOf(false) }
    LaunchedEffect(store.connectionKey) { store.prepare() }
    fun updateOpenCount() {
        val total = model.total ?: return
        if (filter == PullRequestFilter.All && repository == null && model.failures.isEmpty()) store.setOpenCount(total)
    }
    LaunchedEffect(filter, repository, store.repositories) {
        model.load(filter, repository)
        updateOpenCount()
    }
    Column(Modifier.fillMaxSize()) {
        NativeNavigationHeader(
            "Pull requests",
            actions = {
                if (model.loading && model.items.isNotEmpty())
                    CircularProgressIndicator(Modifier.padding(end = 14.dp).size(16.dp), strokeWidth = 2.dp)
            },
        )
        PullToRefreshBox(
            refreshing,
            {
                scope.launch {
                    refreshing = true
                    try {
                        store.resolveRepositories()
                        model.load(filter, repository, refresh = true)
                        updateOpenCount()
                    } finally {
                        refreshing = false
                    }
                }
            },
            Modifier.weight(1f),
        ) {
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(horizontal = 16.dp, vertical = 4.dp)) {
                item("filters") {
                    PullRequestFilterBar(store, filter, { filterWire = it.wire }, repository, { repository = it })
                }
                when {
                    !store.available ->
                        item("offline") {
                            NativeEmptyState(
                                Icons.Outlined.MergeType,
                                "Pull requests",
                                "Connect a computer to see pull requests for its repositories.",
                            ) {
                                TextButton(onClick = onPair) { Text("Add computer") }
                            }
                        }
                    store.repositories.isEmpty() ->
                        item("repositories") {
                            if (store.resolvingRepositories) PullRequestLoadingRows()
                            else
                                PullRequestUnavailable(
                                    "No GitHub projects",
                                    "Add a project that’s a GitHub repository on your computer to see its pull requests here.",
                                    Icons.Outlined.FolderOff,
                                )
                        }
                    model.items.isEmpty() ->
                        item("empty") {
                            val error = model.error
                            when {
                                model.loading -> PullRequestLoadingRows()
                                error != null ->
                                    PullRequestUnavailable("Couldn’t load pull requests", error, Icons.Outlined.ErrorOutline) {
                                        scope.launch { model.load(filter, repository, refresh = true) }
                                    }
                                else -> PullRequestUnavailable(emptyTitle(filter), emptyMessage(filter, repository, store))
                            }
                        }
                    else -> {
                        val owners = store.repositories.map { it.slug.substringBefore('/') }.toSet().size > 1
                        PullRequestSection.group(model.items).forEach { (section, rows) ->
                            stickyHeader(key = "section:${section.name}") {
                                Row(
                                    Modifier.fillMaxWidth()
                                        .background(MaterialTheme.colorScheme.background)
                                        .padding(top = 10.dp, bottom = 4.dp),
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                ) {
                                    Text(section.label, fontSize = 13.sp, fontWeight = FontWeight.Medium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                    Text("${rows.size}", fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
                                }
                            }
                            items(rows, key = { it.url }) { item ->
                                PullRequestRow(
                                    item,
                                    attention = section == PullRequestSection.Attention,
                                    showsOwner = owners,
                                    selected = item.url == selectedUrl,
                                ) {
                                    PullRequestLink.parse(item.url)?.let(open)
                                }
                            }
                        }
                        item("footer") {
                            Column(Modifier.padding(vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                model.failures.entries.sortedBy { it.key }.forEach { (slug, message) ->
                                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                        Icon(Icons.Outlined.WarningAmber, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                                        Text("$slug: $message", fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                    }
                                }
                                if (model.hasMore) {
                                    val remaining = (model.total ?: 0) - model.items.size
                                    FilledTonalButton(
                                        onClick = { scope.launch { model.loadMore(filter) } },
                                        enabled = !model.loadingMore,
                                        modifier = Modifier.fillMaxWidth(),
                                    ) {
                                        if (model.loadingMore) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                                        else Text(if (remaining > 0) "Load $remaining more" else "Load more")
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun PullRequestFilterBar(
    store: PullRequestStore,
    filter: PullRequestFilter,
    onFilter: (PullRequestFilter) -> Unit,
    repository: String?,
    onRepository: (String?) -> Unit,
) {
    var filters by remember { mutableStateOf(false) }
    var repositories by remember { mutableStateOf(false) }
    Row(
        Modifier.fillMaxWidth().padding(top = 2.dp, bottom = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box {
            Surface(
                onClick = { filters = true },
                shape = CircleShape,
                color = MaterialTheme.colorScheme.onSurface,
                modifier = Modifier.semantics { this.contentDescription = "Showing ${filter.label}" },
            ) {
                Row(
                    Modifier.heightIn(min = 36.dp).padding(horizontal = 14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    Text(filter.label, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.background)
                    Icon(Icons.Outlined.ExpandMore, null, Modifier.size(14.dp), tint = MaterialTheme.colorScheme.background)
                }
            }
            ZuseMenu(filters, { filters = false }, alignEnd = false) {
                PullRequestFilter.entries.forEach { option ->
                    MenuItem(option.label, selected = option == filter) {
                        filters = false
                        onFilter(option)
                    }
                }
            }
        }
        if (store.repositories.size > 1)
            Box {
                NativeFilterChip(repository?.substringAfter('/') ?: "Repository") { repositories = true }
                ZuseMenu(repositories, { repositories = false }, alignEnd = false) {
                    MenuItem("All repositories", selected = repository == null) {
                        repositories = false
                        onRepository(null)
                    }
                    store.repositories.forEach { option ->
                        MenuItem(option.slug, Icons.Outlined.Folder, selected = repository == option.slug) {
                            repositories = false
                            onRepository(option.slug)
                        }
                    }
                }
            }
    }
}

/** One pull request: state mark, title, then author, repository and number, and age. */
@Composable
internal fun PullRequestRow(
    item: PullRequestListItem,
    attention: Boolean = false,
    showsOwner: Boolean = true,
    selected: Boolean = false,
    onClick: () -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    val repository = if (showsOwner) item.repository else item.repository.substringAfter('/')
    val meta =
        listOf(item.author.displayName, "$repository#${item.number}", PullRequestAge.short(item.updatedAt))
            .filter { it.isNotEmpty() }
            .joinToString(" · ")
    Box {
        Row(
            Modifier.fillMaxWidth()
                .clip(androidx.compose.foundation.shape.RoundedCornerShape(12.dp))
                .background(if (selected) MaterialTheme.colorScheme.onSurface.copy(alpha = .07f) else androidx.compose.ui.graphics.Color.Transparent)
                .combinedClickable(role = Role.Button, onClick = onClick, onLongClick = { menu = true })
                .padding(vertical = 9.dp, horizontal = 2.dp)
                .semantics(mergeDescendants = true) {},
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box(Modifier.size(20.dp, 22.dp), contentAlignment = Alignment.Center) {
                PullRequestGlyph(item.state, item.isDraft, 16.dp)
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(
                    item.title.ifEmpty { "Untitled pull request" },
                    fontSize = 16.sp,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                    PullRequestAvatar(item.author, 16.dp)
                    Text(
                        meta,
                        Modifier.weight(1f, fill = false),
                        fontSize = 13.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    val status = if (attention) PullRequestRowStatus.attention(item) else null
                    if (status != null) {
                        Text("·", fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
                        Text(status, fontSize = 13.sp, color = PullRequestTint.attention, maxLines = 1)
                    }
                }
            }
        }
        ZuseMenu(menu, { menu = false }, alignEnd = false) { PullRequestLinkMenu(item.url) { menu = false } }
    }
}

/** Open on GitHub, copy and share a pull request or comment link. */
@Composable
internal fun ZuseMenuScope.PullRequestLinkMenu(url: String, dismiss: () -> Unit) {
    val uri = LocalUriHandler.current
    val clipboard = LocalClipboardManager.current
    val context = LocalContext.current
    if (!url.startsWith("https://")) return
    MenuItem("Open on GitHub", Icons.Outlined.OpenInBrowser) {
        dismiss()
        runCatching { uri.openUri(url) }
    }
    MenuItem("Copy link", Icons.Outlined.Link) {
        dismiss()
        clipboard.setText(AnnotatedString(url))
    }
    MenuItem("Share", Icons.Outlined.Share) {
        dismiss()
        val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, url)
        runCatching { context.startActivity(Intent.createChooser(send, null)) }
    }
}

private fun emptyTitle(filter: PullRequestFilter) =
    when (filter) {
        PullRequestFilter.All -> "No open pull requests"
        PullRequestFilter.Authored -> "Nothing open from you"
        PullRequestFilter.Reviewing -> "No reviews waiting"
        PullRequestFilter.Merged -> "Nothing merged yet"
        PullRequestFilter.AllStates -> "No pull requests"
    }

private fun emptyMessage(filter: PullRequestFilter, repository: String?, store: PullRequestStore): String {
    val place = repository ?: store.repositories.singleOrNull()?.slug ?: "your projects"
    return if (filter == PullRequestFilter.Reviewing) "When someone asks for your review in $place, it shows up here."
    else "Pull requests in $place show up here."
}
