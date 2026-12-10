package sh.zuse.android

import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.*
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.withContext
import kotlinx.coroutines.Dispatchers
import kotlinx.serialization.json.JsonElement
import sh.zuse.core.*

/** The chat whose transcript is on screen, so an agent's line can open its conversation beside it. */
val LocalChatPanes = staticCompositionLocalOf<ChatPaneScope?> { null }

private val removed = Color(0xFFD93F4C)

/**
 * The agents a turn started, a quiet line each: what it's for and how it's going. Tapping one opens
 * its own conversation as a pane. Several fold into a single line once they are done.
 */
@Composable
fun AgentsView(group: TranscriptGroup, live: Boolean, client: RpcClient?) {
    val agents = remember(group, live) { SubagentGroup(group, live) }
    // Set by a tap. Until then they show while they work.
    var opened by rememberSaveable(group.id) { mutableStateOf<Boolean?>(null) }
    val open = opened ?: agents.running
    Column(Modifier.fillMaxWidth().animateContentSize(tween(160)).padding(vertical = 2.dp)) {
        if (agents.several)
            Row(
                Modifier.fillMaxWidth()
                    .heightIn(min = 32.dp)
                    .clickable { opened = !open }
                    .semantics {
                        role = Role.Button
                        stateDescription = if (open) "Expanded" else "Collapsed"
                    },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                ActivityTitle(agents.title, agents.running, Modifier.weight(1f, fill = false))
                val failed = agents.count(Subagent.Status.Failed)
                if (failed > 0)
                    Text("· $failed failed", style = MaterialTheme.typography.labelLarge.copy(fontSize = 14.sp), color = removed, maxLines = 1)
                Icon(
                    if (open) Icons.Outlined.ExpandMore else Icons.Outlined.ChevronRight,
                    null,
                    Modifier.size(14.dp),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f),
                )
            }
        if (open || !agents.several)
            agents.agents.forEach { agent ->
                key(agent.id) {
                    AgentRow(agent, client, alone = !agents.several, Modifier.padding(start = if (agents.several) 12.dp else 0.dp))
                }
            }
    }
}

/** One agent: how it's going, what it's for and, while it works, what it's doing. */
@Composable
private fun AgentRow(agent: Subagent, client: RpcClient?, alone: Boolean, modifier: Modifier) {
    val panes = LocalChatPanes.current
    val reference = agent.reference
    val opens = reference != null && panes != null
    val working = agent.status == Subagent.Status.Running
    // The end of its own conversation, while it works.
    var doing by remember(agent.id) { mutableStateOf<String?>(null) }
    LaunchedEffect(client, if (working) reference else null) {
        if (client == null || reference == null || !working) return@LaunchedEffect
        followSubagent(client, reference, tail = true) { doing = Subagent.doing(it) }
    }
    val detail =
        when (agent.status) {
            Subagent.Status.Queued -> "Waiting to start"
            Subagent.Status.Done -> "Done"
            Subagent.Status.Failed -> "Failed"
            Subagent.Status.Running -> doing ?: agent.note ?: "Working…"
        }
    val pulse by
        rememberInfiniteTransition(label = "agent")
            .animateFloat(1f, .35f, infiniteRepeatable(tween(900), RepeatMode.Reverse), label = "pulse")
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Row(
        modifier
            .fillMaxWidth()
            .heightIn(min = 32.dp)
            .clickable(enabled = opens) {
                if (panes != null && reference != null) panes.open(ChatPaneKind.Subagent, reference, agent.title)
            }
            .semantics(mergeDescendants = true) {
                contentDescription = "Agent: ${agent.title}"
                stateDescription = detail
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        // The agent's logo, breathing while it works.
        ProviderMark(
            agent.provider ?: panes?.chat?.providerId.orEmpty(),
            14.dp,
            Modifier.alpha(if (working) pulse else 1f),
            tint =
                when (agent.status) {
                    Subagent.Status.Running -> MaterialTheme.colorScheme.primary
                    Subagent.Status.Failed -> removed
                    Subagent.Status.Queued -> muted.copy(alpha = .5f)
                    Subagent.Status.Done -> muted
                },
        )
        val style = MaterialTheme.typography.labelLarge.copy(fontSize = 14.sp)
        Text(
            agent.title,
            style = style.copy(fontWeight = FontWeight.Medium),
            color = MaterialTheme.colorScheme.onSurface.copy(alpha = .85f),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false),
        )
        when (agent.status) {
            Subagent.Status.Failed -> Text("failed", style = style, color = removed, maxLines = 1)
            Subagent.Status.Done -> Unit
            else ->
                if (working && alone) ActivityTitle(detail, true, Modifier.weight(1f, fill = false))
                else Text(detail, style = style, color = muted, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
        }
        if (opens && alone)
            Icon(Icons.Outlined.ChevronRight, null, Modifier.size(14.dp), tint = muted.copy(alpha = .6f))
    }
}

/**
 * Streams a subagent's conversation until cancelled, reconnecting as the main chat does. [tail]
 * asks for only as much of the end as a one-line summary needs.
 */
private suspend fun followSubagent(
    client: RpcClient,
    id: String,
    tail: Boolean,
    over: Boolean = false,
    onStart: () -> Unit = {},
    show: (List<Message>) -> Unit,
) {
    var attempt = 0
    while (true) {
        try {
            val transcript = CanonicalTranscript()
            val request =
                obj(
                    "chatId" to id.json(),
                    "openingTail" to true.json(),
                    "summarizeSteps" to true.json(),
                    "tailLimit" to (if (tail) 2 else null)?.json(),
                    "tailBytes" to (if (tail) 8 * 1024 else null)?.json(),
                )
            onStart()
            var last = 0L
            var opening = true
            client.stream("WatchDocMessages", request).collect { update ->
                var messages =
                    withContext(Dispatchers.Default) {
                        transcript.apply(update)
                        transcript.messages(id)
                    }
                if (messages.isEmpty() && update.flag("historyPending")) return@collect
                // A finished agent's conversation can be put away as one file beside its chat.
                if (opening && messages.isEmpty() && over) {
                    readSaved(client, id)?.let { saved ->
                        messages =
                            withContext(Dispatchers.Default) {
                                transcript.apply(obj("reset" to saved))
                                transcript.messages(id)
                            }
                    }
                }
                opening = false
                // What arrives in quick succession is shown together.
                val now = System.currentTimeMillis()
                if (!tail || now - last > 500 || messages.isEmpty()) {
                    last = now
                    show(messages)
                }
                attempt = 0
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            if (!client.isOpen) return
        }
        attempt += 1
        delay((500L shl minOf(attempt, 4)).coerceAtMost(8_000))
    }
}

/** The saved conversation of a finished agent, or null when its computer has none. */
private suspend fun readSaved(client: RpcClient, id: String): JsonElement? =
    try {
        val text = ToolBlobs.read(ToolBlobs.subagentReference(id), client)
        withContext(Dispatchers.Default) {
            WireJson.parseToJsonElement(text).takeIf { it is kotlinx.serialization.json.JsonArray }
        }
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        null
    }

/** What an agent was asked and everything it did, live while it works. */
@Composable
fun SubagentPane(reference: String, client: RpcClient?) {
    var messages by remember(reference) { mutableStateOf<List<Message>>(emptyList()) }
    var loading by remember(reference) { mutableStateOf(true) }
    LaunchedEffect(client, reference) {
        if (client == null) return@LaunchedEffect
        followSubagent(client, reference, tail = false, over = true) {
            messages = it
            loading = false
        }
    }
    // Image notes and empty prompts draw nothing.
    val groups = remember(messages) {
        TranscriptTimeline.project(messages).mapNotNull { (it as? TranscriptEntry.Group)?.group }
    }
    when {
        groups.isNotEmpty() -> {
            // Laid out from the bottom, so it opens on, and follows, what the agent did last.
            val list = rememberLazyListState()
            LaunchedEffect(groups.size, groups.lastOrNull()) {
                if (list.firstVisibleItemIndex <= 1) list.scrollToItem(0)
            }
            LazyColumn(
                state = list,
                modifier = Modifier.fillMaxSize().semantics { contentDescription = "Agent transcript" },
                reverseLayout = true,
                contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.Top),
            ) {
                items(groups.asReversed(), key = { it.id }) { group ->
                    when {
                        group.agents -> AgentsView(group, live = false, client = client)
                        group.isActivity -> ToolActivityGroup(group, live = group.hasRunningTool, client = client)
                        else -> MessageRow(group.rows[0].message)
                    }
                }
            }
        }
        client == null ->
            PaneUnavailable(Icons.Outlined.WifiOff, "What this agent did shows here once your computer is connected.")
        loading ->
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
        else -> PaneUnavailable(Icons.Outlined.Groups, "Your computer doesn’t have what this agent did.")
    }
}
