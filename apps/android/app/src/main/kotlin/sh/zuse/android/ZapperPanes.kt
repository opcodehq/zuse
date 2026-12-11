package sh.zuse.android

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import sh.zuse.core.*

/** The pull requests a Zapper's issues link to, newest issue first, each once. */
object ZapperPullRequests {
    data class Item(val url: String, val title: String, val issue: String)

    fun items(zapper: Zapper): List<Item> {
        val seen = mutableSetOf<String>()
        return zapper.issues.sortedByDescending { it.updatedAt }.flatMap { issue ->
            issue.pullRequests.filter { seen.add(it.url) }.map { Item(it.url, it.title, issue.code) }
        }
    }
}

/**
 * A Zapper's panes beside its conversation: threads, linked pull requests, issues, Drive documents and
 * the overview. They only appear on a Zapper's coordinator chat.
 */
fun registerZapperPanes() {
    ChatPaneProviders.tiles += { scope ->
        val store = scope.workspace.zappers
        val zapper = store.coordinating(scope.chatId)
        if (zapper == null) emptyList()
        else {
            store.refreshDocuments(zapper)
            buildList {
                add(ChatPaneTile(ChatPaneKind.Threads, "Threads", zapper.workers.size))
                val pulls = ZapperPullRequests.items(zapper)
                if (pulls.isNotEmpty()) add(ChatPaneTile(ChatPaneKind.PullRequests, "Pull requests", pulls.size))
                val open = zapper.issues.count { !it.details.status.terminal }
                add(ChatPaneTile(ChatPaneKind.Issues, "Issues", open.takeIf { it > 0 }))
                val documents = store.documents[zapper.id].orEmpty()
                if (documents.isNotEmpty()) add(ChatPaneTile(ChatPaneKind.Docs, "Docs", documents.size))
                add(ChatPaneTile(ChatPaneKind.Overview, "Overview"))
            }
        }
    }
    ChatPaneProviders.content[ChatPaneKind.Threads] = { scope, pane -> ZapperPane(scope, pane) { ThreadsPane(scope, it) } }
    ChatPaneProviders.content[ChatPaneKind.PullRequests] = { scope, pane ->
        ZapperPane(scope, pane) { PullRequestsPane(scope, it) }
    }
    ChatPaneProviders.content[ChatPaneKind.Issues] = { scope, pane ->
        ZapperPane(scope, pane) { zapper -> PaneStack(scope, pane) { push -> IssuesPane(scope, zapper, push) } }
    }
    ChatPaneProviders.content[ChatPaneKind.Docs] = { scope, pane -> ZapperPane(scope, pane) { DocsPane(scope, it) } }
    ChatPaneProviders.content[ChatPaneKind.Overview] = { scope, pane ->
        ZapperPane(scope, pane) { zapper ->
            PaneStack(scope, pane) { push ->
                ZapperDetailScreen(scope.workspace, zapper.id, push, onBack = null, close = { scope.close(pane.id) }, embedded = true)
            }
        }
    }
    ChatPaneProviders.content[ChatPaneKind.Document] = { scope, pane ->
        val path = pane.target
        ZapperPane(scope, pane) { zapper ->
            if (path == null) PaneUnavailable(pane.kind.icon, "This document isn't available.")
            else ZapperDocumentScreen(scope.workspace.zappers, zapper.id, path, onBack = null, embedded = true)
        }
    }
}

/** The pane's Zapper, or why there isn't one. */
@Composable
private fun ZapperPane(scope: ChatPaneScope, pane: ChatPane, content: @Composable (Zapper) -> Unit) {
    val store = scope.workspace.zappers
    val zapper = store.coordinating(scope.chatId)
    when {
        zapper != null -> CompositionLocalProvider(LocalZapperBesideChat provides true) { content(zapper) }
        !store.connected -> PaneUnavailable(pane.kind.icon, "Connect to your computer to see this Zapper.")
        !store.loaded -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
        else -> PaneUnavailable(pane.kind.icon, "This chat isn't a Zapper’s conversation anymore.")
    }
}

/** Pages a pane pushes inside itself, like an issue opened from the Issues pane. */
@Composable
private fun PaneStack(scope: ChatPaneScope, pane: ChatPane, root: @Composable (push: (ZapperRoute) -> Unit) -> Unit) {
    var stack by rememberSaveable(pane.id) { mutableStateOf(listOf<String>()) }
    val front = scope.store.deck(scope.chatId).focus == pane.id
    BackHandler(enabled = stack.isNotEmpty() && front) { stack = stack.dropLast(1) }
    val push: (ZapperRoute) -> Unit = { route ->
        when (route) {
            // Documents open as their own pane, as the Docs pane does.
            is ZapperRoute.Document -> scope.open(ChatPaneKind.Document, route.path, ZapperDrive.title(route.path))
            is ZapperRoute.Overview -> scope.open(ChatPaneKind.Overview)
            else -> if (stack.lastOrNull() != route.key) stack = stack + route.key
        }
    }
    val top = stack.lastOrNull()?.let(ZapperRoute::parse)
    if (top == null) root(push)
    else
        key(top.key) {
            ZapperPage(scope.workspace, top, push, onBack = { stack = stack.dropLast(1) }, close = { stack = emptyList() }, embedded = true)
        }
}

private fun matches(query: String, vararg text: String): Boolean {
    val trimmed = query.trim()
    return trimmed.isEmpty() || text.any { it.contains(trimmed, ignoreCase = true) }
}

/** A search field over a list, or [empty] when nothing is listed. */
@Composable
private fun PaneList(query: String, onQuery: (String) -> Unit, count: Int, empty: @Composable () -> Unit, rows: androidx.compose.foundation.lazy.LazyListScope.() -> Unit) {
    Column(Modifier.fillMaxSize()) {
        Surface(
            color = MaterialTheme.colorScheme.surfaceContainerHigh,
            shape = RoundedCornerShape(12.dp),
            modifier = Modifier.padding(horizontal = 16.dp).padding(bottom = 8.dp),
        ) {
            Row(Modifier.fillMaxWidth().heightIn(min = 40.dp).padding(start = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(Icons.Outlined.Search, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                BasicSearch(query, onQuery, Modifier.weight(1f))
                if (query.isNotEmpty()) SmallIcon(Icons.Outlined.Close, "Clear search", { onQuery("") })
            }
        }
        if (count == 0) Box(Modifier.weight(1f).fillMaxWidth()) { empty() }
        else LazyColumn(Modifier.weight(1f).fillMaxWidth(), contentPadding = PaddingValues(bottom = 24.dp), content = rows)
    }
}

@Composable
private fun PaneRow(title: String, detail: String, onClick: (() -> Unit)?, leading: @Composable () -> Unit) {
    Row(
        Modifier.fillMaxWidth()
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
            .heightIn(min = 44.dp)
            .padding(horizontal = 16.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Box(Modifier.width(22.dp), contentAlignment = Alignment.Center) { leading() }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (detail.isNotEmpty())
                Text(detail, fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** A Zapper's threads; each opens its conversation. */
@Composable
private fun ThreadsPane(scope: ChatPaneScope, zapper: Zapper) {
    val store = scope.workspace.zappers
    var query by rememberSaveable { mutableStateOf("") }
    val threads = store.orderedThreads(zapper).filter { matches(query, store.title(it.chatId, it.objective), it.objective) }
    PaneList(
        query,
        { query = it },
        threads.size,
        empty = {
            PaneUnavailable(
                ChatPaneKind.Threads.icon,
                if (query.isBlank()) "No threads yet." else "No threads match “$query”.",
            )
        },
    ) {
        items(threads, key = { it.chatId }) { worker ->
            val rank = store.rank(worker)
            val title = store.title(worker.chatId, worker.objective)
            PaneRow(
                title,
                if (title == worker.objective) rank.label else "${rank.label} · ${worker.objective}",
                if (worker.queued) null else ({ store.openChat(worker.chatId, worker.objective, stack = true) }),
            ) {
                ZapperThreadMark(rank)
            }
        }
    }
}

/** Pull requests linked from a Zapper's issues; each opens as its own pane. */
@Composable
private fun PullRequestsPane(scope: ChatPaneScope, zapper: Zapper) {
    val pulls = scope.workspace.pullRequests
    val uri = androidx.compose.ui.platform.LocalUriHandler.current
    var query by rememberSaveable { mutableStateOf("") }
    val items = ZapperPullRequests.items(zapper).filter { matches(query, it.title, it.url) }
    PaneList(query, { query = it }, items.size, empty = { PaneUnavailable(ChatPaneKind.PullRequests.icon, "No pull requests match.") }) {
        items(items, key = { it.url }) { item ->
            val link = PullRequestLink.parse(item.url)
            val known = pulls.known[item.url]
            PaneRow(
                item.title.ifEmpty { link?.shortLabel ?: item.url },
                listOfNotNull(link?.shortLabel, item.issue).joinToString(" · "),
                {
                    if (link != null && pulls.available) scope.open(ChatPaneKind.PullRequest, item.url, "Pull request #${link.number}")
                    else runCatching { uri.openUri(item.url) }
                },
            ) {
                PullRequestGlyph(known?.state ?: PullRequestState.Open, known?.isDraft ?: false, 15.dp)
            }
        }
    }
}

/** A Zapper's issues by status; finished groups fold away. */
@Composable
private fun IssuesPane(scope: ChatPaneScope, zapper: Zapper, push: (ZapperRoute) -> Unit) {
    var query by rememberSaveable { mutableStateOf("") }
    var opened by remember { mutableStateOf(setOf<ZapperIssueStatus>()) }
    val board =
        zapper.issueBoard().map { (status, issues) -> status to issues.filter { matches(query, it.details.title, it.code) } }.filter {
            it.second.isNotEmpty()
        }
    PaneList(
        query,
        { query = it },
        board.size,
        empty = {
            PaneUnavailable(
                ChatPaneKind.Issues.icon,
                if (query.isBlank()) "No issues for ${zapper.config.name} yet." else "No issues match.",
            )
        },
    ) {
        board.forEach { (status, issues) ->
            val shows = !status.terminal || status in opened || query.isNotBlank()
            item("header:${status.wire}") {
                Row(
                    Modifier.fillMaxWidth()
                        .clickable(enabled = status.terminal) { opened = if (status in opened) opened - status else opened + status }
                        .heightIn(min = 34.dp)
                        .padding(horizontal = 16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(status.label, fontSize = 14.sp, fontWeight = FontWeight.Medium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    Text("${issues.size}", fontSize = 14.sp, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
                    if (status.terminal && query.isBlank())
                        Icon(
                            if (shows) Icons.Outlined.ExpandMore else Icons.Outlined.ChevronRight,
                            null,
                            Modifier.size(14.dp),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                }
            }
            if (shows)
                items(issues, key = { it.id }) { issue ->
                    IssueListRow(scope.workspace, issue, zapper, Modifier.padding(horizontal = 16.dp)) {
                        push(ZapperRoute.Issue(zapper.id, issue.id))
                    }
                }
        }
    }
}

/** A Zapper's Drive documents; each opens as its own pane. */
@Composable
private fun DocsPane(scope: ChatPaneScope, zapper: Zapper) {
    val store = scope.workspace.zappers
    var query by rememberSaveable { mutableStateOf("") }
    LaunchedEffect(zapper.id, zapper.revision) { store.refreshDocuments(zapper) }
    val shown = store.documents[zapper.id].orEmpty().filter { matches(query, ZapperDrive.title(it.path), it.content) }
    PaneList(query, { query = it }, shown.size, empty = { PaneUnavailable(ChatPaneKind.Docs.icon, "Nothing in Drive yet.") }) {
        items(shown, key = { it.path }) { file ->
            PaneRow(
                ZapperDrive.title(file.path),
                ZapperDrive.preview(file.content),
                { scope.open(ChatPaneKind.Document, file.path, ZapperDrive.title(file.path)) },
            ) {
                Icon(Icons.Outlined.Description, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}
