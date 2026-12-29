@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package sh.zuse.android

import android.content.Context
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import sh.zuse.core.*

/** Keeps [NewChatChoices] between launches. Use from the main thread. */
object NewChatMemory {
    private const val KEY = "newChat.choices"
    private var preferences: android.content.SharedPreferences? = null

    var choices by mutableStateOf(NewChatChoices())
        private set

    fun init(context: Context) {
        preferences = context.getSharedPreferences("zuse-new-chat", Context.MODE_PRIVATE)
        choices =
            preferences?.getString(KEY, null)?.let {
                runCatching { WireJson.decodeFromString<NewChatChoices>(it) }.getOrNull()
            } ?: NewChatChoices()
    }

    fun update(change: (NewChatChoices) -> NewChatChoices) {
        val next = change(choices)
        if (next == choices) return
        choices = next
        preferences?.edit()?.putString(KEY, WireJson.encodeToString(next))?.apply()
    }

    fun erase() {
        choices = NewChatChoices()
        preferences?.edit()?.clear()?.apply()
    }
}

/** How a model is named before the computer's catalog says: as the transcript does ("Sonnet 4.5"). */
fun modelLabel(catalog: List<ModelProvider>, agent: String, model: String): String =
    catalog.firstOrNull { it.id == agent }?.models?.firstOrNull { it.id == model }?.label
        ?: if (agent.isEmpty() && model.isEmpty()) ""
        else AgentLabel.label(obj("harness" to agent.json(), "model" to model.json()))

/** The reasoning level named on a new chat's model button. */
fun reasoningLabel(
    catalog: List<ModelProvider>,
    agent: String,
    model: String,
    options: Map<String, String>,
): String? {
    val descriptor =
        catalog.firstOrNull { it.id == agent }?.models?.firstOrNull { it.id == model }?.reasoning
            ?: return null
    val level = options[descriptor.id] ?: descriptor.defaultId
    return descriptor.options.firstOrNull { it.id == level }?.label
}

/**
 * Changes a composer's model: agents as pills, then their models, with reasoning levels under them
 * when the model has a choice. A new chat [remembers] the pick for the next one.
 */
@Composable
fun ModelPickerSheet(
    catalog: List<ModelProvider>,
    agent: String,
    model: String,
    onClose: () -> Unit,
    remembers: Boolean = false,
    options: Map<String, String> = emptyMap(),
    onOptions: ((Map<String, String>) -> Unit)? = null,
    /** The logins the agents here can run on, and the one picked. */
    logins: List<AgentLogin> = emptyList(),
    account: String? = null,
    onAccount: (AgentLogin) -> Unit = {},
    /** Why there is no list, when it couldn't be read. */
    problem: String? = null,
    onRetry: () -> Unit = {},
    onSelect: (agent: String, model: String) -> Unit,
) {
    var shownAgent by remember(agent) { mutableStateOf(agent) }
    var shownModel by remember(agent, model) { mutableStateOf(model) }
    var search by rememberSaveable { mutableStateOf("") }
    val provider = catalog.firstOrNull { it.id == shownAgent }
    val rows =
        provider?.models.orEmpty().filter {
            search.isBlank() || it.label.contains(search.trim(), ignoreCase = true)
        }
    val reasoning = provider?.models?.firstOrNull { it.id == shownModel }?.reasoning
    fun choose(next: ModelProvider, id: String, close: Boolean) {
        if (next.id != shownAgent || id != shownModel) {
            shownAgent = next.id
            shownModel = id
            onOptions?.invoke(NewChatMemory.choices.options(next, id))
            if (remembers) NewChatMemory.update { it.pick(next.id, id) }
            onSelect(next.id, id)
        }
        // A model with reasoning levels stays open so they can be picked too.
        val levels = next.models.firstOrNull { it.id == id }?.reasoning?.options.orEmpty()
        if (close && (onOptions == null || levels.size < 2)) onClose()
    }
    ModalBottomSheet(
        onDismissRequest = onClose,
        sheetMaxWidth = 560.dp,
        dragHandle = { SheetHandle() },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = groupedBackground, contentColor = MaterialTheme.colorScheme.onSurface,
    ) {
        Column(Modifier.fillMaxWidth().fillMaxHeight(.72f)) {
            PaneHeader(
                "Model",
                actions = { RoundIconButton(ZuseIcons.Close, "Close models", onClose, size = 32.dp) },
            )
            // The chat's own agent may no longer be on its computer.
            if (catalog.size > 1 || provider == null)
                PillRow(
                    catalog.map { it.id to it.name.removeSuffix(" · sample") },
                    shownAgent,
                    Modifier.padding(bottom = 8.dp),
                    logos = true,
                ) { id ->
                    val next = catalog.firstOrNull { it.id == id } ?: return@PillRow
                    if (id == shownAgent) return@PillRow
                    search = ""
                    choose(next, NewChatMemory.choices.model(next), close = false)
                }
            val accounts = AgentLogin.choices(logins, shownAgent, shownModel, account)
            if (accounts.isNotEmpty()) {
                val current = AgentLogin.current(account, accounts, logins)
                SheetLabel("Account")
                PillRow(accounts.map { it.id to it.name }, current?.id.orEmpty(), Modifier.padding(bottom = 8.dp)) { id ->
                    if (id != current?.id) accounts.firstOrNull { it.id == id }?.let(onAccount)
                }
                if (current == null)
                    Text(
                        "The account picked before isn’t available now.",
                        Modifier.padding(start = 20.dp, end = 20.dp, bottom = 8.dp),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
            }
            if ((provider?.models?.size ?: 0) > 12)
                Box(Modifier.padding(horizontal = 16.dp)) {
                    CompactField("Search models", search, { search = it })
                }
            LazyColumn(Modifier.weight(1f).padding(horizontal = 16.dp)) {
                if (catalog.isEmpty())
                    item("empty") {
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                problem ?: "Loading models…",
                                Modifier.weight(1f),
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            if (problem != null) TextButton(onRetry) { Text("Retry") }
                        }
                    }
                items(rows, key = { "${shownAgent}:${it.id}" }) { row ->
                    val on = row.id == shownModel
                    Row(
                        Modifier.fillMaxWidth()
                            .clip(RoundedCornerShape(10.dp))
                            .clickable { provider?.let { choose(it, row.id, close = true) } }
                            .semantics { if (on) selected = true }
                            .heightIn(min = 48.dp)
                            .padding(horizontal = 12.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        ProviderMark(shownAgent, 16.dp, tint = MaterialTheme.colorScheme.onSurfaceVariant, model = row.id)
                        Text(row.label, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                        if (on)
                            Icon(
                                ZuseIcons.Check,
                                "Selected",
                                Modifier.size(17.dp),
                                tint = MaterialTheme.colorScheme.primary,
                            )
                    }
                }
                if (!remembers)
                    item("footer") {
                        Text(
                            if (catalog.size > 1)
                                "Starts with your next message. A different agent gets this chat’s history."
                            else "Starts with your next message.",
                            Modifier.padding(horizontal = 12.dp, vertical = 12.dp),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
            }
            val levels = reasoning?.options.orEmpty()
            if (onOptions != null && reasoning != null && levels.size > 1) {
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                Spacer(Modifier.height(8.dp))
                SheetLabel("Reasoning")
                PillRow(
                    levels.map { it.id to it.label },
                    options[reasoning.id] ?: reasoning.defaultId.orEmpty(),
                    Modifier.padding(bottom = 12.dp),
                ) { level ->
                    val next = options + (reasoning.id to level)
                    onOptions(next)
                    if (remembers)
                        NewChatMemory.update { it.pick(next, shownAgent, shownModel) }
                }
            }
        }
    }
}

@Composable
private fun SheetLabel(text: String) {
    Text(
        text,
        Modifier.padding(start = 20.dp, top = 4.dp, bottom = 4.dp),
        style = MaterialTheme.typography.labelMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

/** The account a composer's model runs on, where its agent has several. */
fun loginInUse(logins: List<AgentLogin>, agent: String, model: String, account: String?): AgentLogin? =
    AgentLogin.current(account, AgentLogin.choices(logins, agent, model, account), logins)

/** One choice from a few, as capsules in a row that scrolls when they don't fit. */
@Composable
fun PillRow(
    pills: List<Pair<String, String>>,
    selected: String,
    modifier: Modifier = Modifier,
    /** The pills are agents, each shown with its logo. */
    logos: Boolean = false,
    onSelect: (String) -> Unit,
) {
    Row(
        modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        pills.forEach { (id, title) ->
            val on = id == selected
            Box(
                Modifier.heightIn(min = 44.dp)
                    .clickable(role = Role.RadioButton) { onSelect(id) }
                    .semantics { this.selected = on },
                contentAlignment = Alignment.Center,
            ) {
                val ink = if (on) MaterialTheme.colorScheme.surface else MaterialTheme.colorScheme.onSurface
                Row(
                    Modifier.clip(CircleShape)
                        .background(
                            if (on) MaterialTheme.colorScheme.onSurface
                            else MaterialTheme.colorScheme.surfaceContainerHigh
                        )
                        .padding(horizontal = 14.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (logos) ProviderMark(id, 15.dp, tint = ink)
                    Text(
                        title,
                        style = MaterialTheme.typography.labelLarge,
                        color = ink,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}
