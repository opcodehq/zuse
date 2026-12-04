@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package sh.zuse.android

import android.net.Uri
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.*
import sh.zuse.core.*

/** Workspace list destinations use the same read contracts as the iOS stores. */
@Composable
internal fun WorkspaceBrowse(
    workspace: WorkspaceViewModel,
    zappers: Boolean,
    openUri: (Uri) -> Unit,
    onOpen: (ChatRow) -> Unit,
    onPair: () -> Unit,
) {
    var rows by remember { mutableStateOf<List<JsonElement>>(emptyList()) }
    var loading by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf<String?>(null) }
    var revision by remember { mutableIntStateOf(0) }
    var filter by remember { mutableStateOf("all") }
    var menu by remember { mutableStateOf(false) }
    var selected by remember { mutableStateOf<JsonElement?>(null) }
    var cursors by remember { mutableStateOf<Map<String, String>>(emptyMap()) }
    var more by remember { mutableStateOf(false) }
    val source = workspace.source
    val browser =
        remember(workspace) { WorkspaceBrowser(workspace::browseCall, workspace::browseSnapshot) }
    LaunchedEffect(source, workspace.connected, revision, filter) {
        rows = emptyList()
        cursors = emptyMap()
        problem = null
        selected = null
        if (!workspace.connected) return@LaunchedEffect
        loading = true
        try {
            withTimeout(30_000) {
                if (zappers) {
                    rows = browser.zappers()
                } else {
                    val page = browser.pullRequests(filter, revision > 0)
                    rows = page.items
                    cursors = page.cursors
                    problem = page.failures.entries.firstOrNull()?.let { "${it.key}: ${it.value}" }
                }
            }
        } catch (timeout: TimeoutCancellationException) {
            problem = "This computer took too long to reply. Pull to try again."
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            problem = error.message ?: "Couldn’t load this workspace. Pull to try again."
        } finally {
            loading = false
        }
    }
    LaunchedEffect(more, source, workspace.connected, filter, revision) {
        if (!more || !workspace.connected) return@LaunchedEffect
        try {
            val page = withTimeout(30_000) { browser.pullRequests(filter, false, cursors) }
            rows = (rows + page.items).distinctBy { it.text("url") }
            cursors = page.cursors
            problem = page.failures.entries.firstOrNull()?.let { "${it.key}: ${it.value}" }
        } catch (timeout: TimeoutCancellationException) {
            problem = "This computer took too long to reply. Try again."
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            problem = error.message ?: "Couldn’t load more pull requests."
        } finally {
            more = false
        }
    }
    Column(Modifier.fillMaxSize()) {
        NativeNavigationHeader(
            if (zappers) "Zappers" else "Pull requests",
            actions = {
                Box {
                    SmallIcon(Icons.Outlined.MoreHoriz, "List options", { menu = true })
                    ZuseMenu(menu, { menu = false }) {
                        if (zappers) {
                            MenuItem("Active", Icons.Outlined.Bolt, selected = filter == "all") {
                                filter = "all"
                            }
                            MenuItem(
                                "Archived",
                                Icons.Outlined.Archive,
                                selected = filter == "archived",
                            ) {
                                filter = "archived"
                            }
                        } else {
                            listOf(
                                    "all" to "Open",
                                    "authored" to "Created by you",
                                    "reviewing" to "Review requested",
                                    "merged" to "Merged",
                                    "allStates" to "All",
                                )
                                .forEach { (value, label) ->
                                    MenuItem(
                                        label,
                                        Icons.Outlined.MergeType,
                                        selected = filter == value,
                                    ) {
                                        filter = value
                                    }
                                }
                        }
                        MenuDivider()
                        MenuItem("Refresh", Icons.Outlined.Refresh) { revision++ }
                    }
                }
            },
        )
        PullToRefreshBox(loading, { revision++ }, Modifier.weight(1f)) {
            LazyColumn(
                Modifier.fillMaxSize(),
                contentPadding = PaddingValues(horizontal = 16.dp, vertical = 4.dp),
            ) {
                if (!workspace.connected)
                    item {
                        NativeEmptyState(
                            if (zappers) Icons.Outlined.Bolt else Icons.Outlined.MergeType,
                            if (zappers) "Zappers" else "Pull requests",
                            "Connect a computer to see ${if (zappers) "its Zappers" else "pull requests for its repositories"}.",
                        ) {
                            TextButton(onClick = onPair) { Text("Add computer") }
                        }
                    }
                else if (problem != null)
                    item {
                        QuietBanner(
                            problem!!,
                            icon = Icons.Outlined.ErrorOutline,
                            action = "Retry",
                            onAction = { revision++ },
                        )
                    }
                else if (!loading && rows.isEmpty())
                    item {
                        NativeEmptyState(
                            if (zappers) Icons.Outlined.Bolt else Icons.Outlined.MergeType,
                            if (zappers) "No Zappers yet" else "No pull requests",
                            if (zappers) "Create a Zapper on your computer to keep work moving."
                            else "Pull requests from this computer’s repositories appear here.",
                        )
                    }
                items(
                    rows.filter {
                        !zappers || (it.text("status") == "archived") == (filter == "archived")
                    },
                    key = { it.text(if (zappers) "id" else "url").orEmpty() },
                ) { row ->
                    val config = row.field("config")
                    Row(
                        Modifier.fillMaxWidth()
                            .clickable { selected = row }
                            .heightIn(min = if (zappers) 72.dp else 64.dp)
                            .padding(vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Icon(
                            if (zappers) Icons.Outlined.Bolt else Icons.Outlined.MergeType,
                            null,
                            Modifier.size(if (zappers) 32.dp else 20.dp),
                            tint =
                                if (zappers) MaterialTheme.colorScheme.onSurfaceVariant
                                else Color(0xFF3A7A00),
                        )
                        Column(
                            Modifier.weight(1f),
                            verticalArrangement = Arrangement.spacedBy(3.dp),
                        ) {
                            Text(
                                if (zappers) config.text("name") ?: "Zapper"
                                else row.text("title").orEmpty(),
                                fontSize = 16.sp,
                                fontWeight = FontWeight.Medium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                if (zappers) config.text("purpose").orEmpty()
                                else
                                    "${row.text("repository").orEmpty()} #${row.long("number") ?: ""}",
                                fontSize = 13.sp,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        if (zappers)
                            Text(
                                row.text("status").orEmpty().replaceFirstChar(Char::uppercaseChar),
                                fontSize = 12.sp,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                    }
                }
                if (cursors.isNotEmpty())
                    item {
                        TextButton(onClick = { more = true }, enabled = !more) {
                            Text(if (more) "Loading…" else "Load more")
                        }
                    }
            }
        }
    }
    selected?.let { row ->
        ModalBottomSheet(
            onDismissRequest = { selected = null },
            containerColor = MaterialTheme.colorScheme.background,
            sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        ) {
            Column(
                Modifier.fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 20.dp)
                    .padding(bottom = 32.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                if (zappers) {
                    val config = row.field("config")
                    Text(
                        config.text("name") ?: "Zapper",
                        fontSize = 22.sp,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Text(config.text("purpose").orEmpty(), fontSize = 16.sp)
                    val chats =
                        listOf(
                            obj(
                                "chatId" to row.field("coordinatorChatId"),
                                "objective" to "Conversation".json(),
                            )
                        ) + row.array("workers")
                    Text(
                        "Threads",
                        Modifier.semantics { heading() },
                        fontSize = 14.sp,
                        fontWeight = FontWeight.Medium,
                    )
                    chats.forEach { worker ->
                        val id = worker.text("chatId")
                        val chat = workspace.chatRows().firstOrNull { it.chatId == id }
                        TextButton(
                            onClick = {
                                selected = null
                                chat?.let(onOpen)
                            },
                            enabled = chat != null,
                        ) {
                            Icon(Icons.Outlined.ChatBubbleOutline, null, Modifier.size(18.dp))
                            Text(
                                chat?.title ?: worker.text("objective").orEmpty(),
                                Modifier.padding(start = 10.dp),
                            )
                        }
                    }
                    row.array("issues").forEach { issue ->
                        Text(
                            "ZAP-${issue.long("number")} · ${issue.field("details").text("title").orEmpty()}",
                            fontSize = 15.sp,
                        )
                    }
                } else PullRequestSummary(workspace, row, openUri)
            }
        }
    }
}

@Composable
private fun PullRequestSummary(
    workspace: WorkspaceViewModel,
    row: JsonElement,
    openUri: (Uri) -> Unit,
) {
    var detail by remember(row) { mutableStateOf<JsonElement?>(null) }
    var problem by remember(row) { mutableStateOf<String?>(null) }
    LaunchedEffect(row) {
        try {
            detail =
                withTimeout(30_000) {
                    workspace.browseCall(
                        "GetChangeRequest",
                        obj("url" to row.field("url"), "refresh" to false.json()),
                    )
                }
        } catch (timeout: TimeoutCancellationException) {
            problem = "This computer took too long to reply."
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            problem = error.message
        }
    }
    Text(row.text("title").orEmpty(), fontSize = 22.sp, fontWeight = FontWeight.SemiBold)
    Text(
        "${row.text("repository").orEmpty()} #${row.long("number")}",
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("+${row.long("additions") ?: 0}", color = Color(0xFF3A7A00))
        Text("−${row.long("deletions") ?: 0}", color = MaterialTheme.colorScheme.error)
        Text(row.text("state").orEmpty().replaceFirstChar(Char::uppercaseChar))
    }
    if (detail == null && problem == null) LinearProgressIndicator(Modifier.fillMaxWidth())
    detail?.text("body")?.takeIf { it.isNotBlank() }?.let { Text(it, fontSize = 15.sp) }
    problem?.let { Text(it, color = MaterialTheme.colorScheme.error) }
    row.text("url")?.let { url ->
        val uri = Uri.parse(url)
        if (uri.scheme == "https" && uri.host == "github.com")
            TextButton(onClick = { openUri(uri) }) { Text("Open on GitHub") }
    }
}
