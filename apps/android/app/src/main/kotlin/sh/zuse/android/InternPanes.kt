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

/** The pull requests an Intern's issues link to, newest issue first, each once. */
object InternPullRequests {
    data class Item(val url: String, val title: String, val issue: String)

    fun items(intern: Intern): List<Item> {
        val seen = mutableSetOf<String>()
        return intern.issues.sortedByDescending { it.updatedAt }.flatMap { issue ->
            issue.pullRequests.filter { seen.add(it.url) }.map { Item(it.url, it.title, issue.code) }
        }
    }
}

/**
 * An Intern's panes beside its conversation: threads, linked pull requests, issues, Drive documents and
 * the overview. They only appear on an Intern's coordinator chat.
 */
fun registerInternPanes() {
    ChatPaneProviders.tiles += { scope ->
        val store = scope.workspace.interns
        val intern = store.coordinating(scope.chatId)
        if (intern == null) emptyList()
        else {
            store.refreshDocuments(intern)
            buildList {
                add(ChatPaneTile(ChatPaneKind.Threads, "Threads", intern.workers.size))
                val pulls = InternPullRequests.items(intern)
                if (pulls.isNotEmpty()) add(ChatPaneTile(ChatPaneKind.PullRequests, "Pull requests", pulls.size))
                val open = intern.issues.count { !it.details.status.terminal }
                add(ChatPaneTile(ChatPaneKind.Issues, "Issues", open.takeIf { it > 0 }))
                val documents = store.documents[intern.id].orEmpty()
                if (documents.isNotEmpty()) add(ChatPaneTile(ChatPaneKind.Docs, "Docs", documents.size))
                add(ChatPaneTile(ChatPaneKind.Overview, "Overview"))
            }
        }
    }
    ChatPaneProviders.content[ChatPaneKind.Threads] = { scope, pane -> InternPane(scope, pane) { ThreadsPane(scope, it) } }
    ChatPaneProviders.content[ChatPaneKind.PullRequests] = { scope, pane ->
        InternPane(scope, pane) { PullRequestsPane(scope, it) }
    }
    ChatPaneProviders.content[ChatPaneKind.Issues] = { scope, pane ->
        InternPane(scope, pane) { intern -> PaneStack(scope, pane) { push -> IssuesPane(scope, intern, push) } }
    }
    ChatPaneProviders.content[ChatPaneKind.Docs] = { scope, pane -> InternPane(scope, pane) { DocsPane(scope, it) } }
    ChatPaneProviders.content[ChatPaneKind.Overview] = { scope, pane ->
        InternPane(scope, pane) { intern ->
            PaneStack(scope, pane) { push ->
                InternDetailScreen(scope.workspace, intern.id, push, onBack = null, close = { scope.close(pane.id) }, embedded = true)
            }
        }
    }
    ChatPaneProviders.content[ChatPaneKind.Document] = { scope, pane ->
        val path = pane.target
        InternPane(scope, pane) { intern ->
            if (path == null) PaneUnavailable(pane.kind.icon, "This document isn't available.")
            else InternDocumentScreen(scope.workspace.interns, intern.id, path, onBack = null, embedded = true)
        }
    }
}

/** The pane's Intern, or why there isn't one. */
@Composable
private fun InternPane(scope: ChatPaneScope, pane: ChatPane, content: @Composable (Intern) -> Unit) {
    val store = scope.workspace.interns
    val intern = store.coordinating(scope.chatId)
    when {
        intern != null -> CompositionLocalProvider(LocalInternBesideChat provides true) { content(intern) }
        !store.connected -> PaneUnavailable(pane.kind.icon, "Connect to your computer to see this Intern.")
        !store.loaded -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
        else -> PaneUnavailable(pane.kind.icon, "This chat isn't an Intern’s conversation anymore.")
    }
}

/** Pages a pane pushes inside itself, like an issue opened from the Issues pane. */
@Composable
private fun PaneStack(scope: ChatPaneScope, pane: ChatPane, root: @Composable (push: (InternRoute) -> Unit) -> Unit) {
    var stack by rememberSaveable(pane.id) { mutableStateOf(listOf<String>()) }
    val front = scope.store.deck(scope.chatId).focus == pane.id
    BackHandler(enabled = stack.isNotEmpty() && front) { stack = stack.dropLast(1) }
    val push: (InternRoute) -> Unit = { route ->
        when (route) {
            // Documents open as their own pane, as the Docs pane does.
            is InternRoute.Document -> scope.open(ChatPaneKind.Document, route.path, InternDrive.title(route.path))
            is InternRoute.Overview -> scope.open(ChatPaneKind.Overview)
            else -> if (stack.lastOrNull() != route.key) stack = stack + route.key
        }
    }
    val top = stack.lastOrNull()?.let(InternRoute::parse)
    if (top == null) root(push)
    else
        key(top.key) {
            InternPage(scope.workspace, top, push, onBack = { stack = stack.dropLast(1) }, close = { stack = emptyList() }, embedded = true)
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

/** An Intern's threads; each opens its conversation. */
@Composable
private fun ThreadsPane(scope: ChatPaneScope, intern: Intern) {
    val store = scope.workspace.interns
    var query by rememberSaveable { mutableStateOf("") }
    val threads = store.orderedThreads(intern).filter { matches(query, store.title(it.chatId, it.objective), it.objective) }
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
                InternThreadMark(rank)
            }
        }
    }
}

/** Pull requests linked from an Intern's issues; each opens as its own pane. */
@Composable
private fun PullRequestsPane(scope: ChatPaneScope, intern: Intern) {
    val pulls = scope.workspace.pullRequests
    val uri = androidx.compose.ui.platform.LocalUriHandler.current
    var query by rememberSaveable { mutableStateOf("") }
    val items = InternPullRequests.items(intern).filter { matches(query, it.title, it.url) }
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

/** An Intern's issues by status; finished groups fold away. */
@Composable
private fun IssuesPane(scope: ChatPaneScope, intern: Intern, push: (InternRoute) -> Unit) {
    var query by rememberSaveable { mutableStateOf("") }
    var opened by remember { mutableStateOf(setOf<InternIssueStatus>()) }
    val board =
        intern.issueBoard().map { (status, issues) -> status to issues.filter { matches(query, it.details.title, it.code) } }.filter {
            it.second.isNotEmpty()
        }
    PaneList(
        query,
        { query = it },
        board.size,
        empty = {
            PaneUnavailable(
                ChatPaneKind.Issues.icon,
                if (query.isBlank()) "No issues for ${intern.config.name} yet." else "No issues match.",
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
                    IssueListRow(scope.workspace, issue, intern, Modifier.padding(horizontal = 16.dp)) {
                        push(InternRoute.Issue(intern.id, issue.id))
                    }
                }
        }
    }
}

/** An Intern's Drive documents; each opens as its own pane. */
@Composable
private fun DocsPane(scope: ChatPaneScope, intern: Intern) {
    val store = scope.workspace.interns
    var query by rememberSaveable { mutableStateOf("") }
    LaunchedEffect(intern.id, intern.revision) { store.refreshDocuments(intern) }
    val shown = store.documents[intern.id].orEmpty().filter { matches(query, InternDrive.title(it.path), it.content) }
    PaneList(query, { query = it }, shown.size, empty = { PaneUnavailable(ChatPaneKind.Docs.icon, "Nothing in Drive yet.") }) {
        items(shown, key = { it.path }) { file ->
            PaneRow(
                InternDrive.title(file.path),
                InternDrive.preview(file.content),
                { scope.open(ChatPaneKind.Document, file.path, InternDrive.title(file.path)) },
            ) {
                Icon(Icons.Outlined.Description, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}
