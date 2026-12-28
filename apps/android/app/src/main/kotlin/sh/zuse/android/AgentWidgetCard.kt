package sh.zuse.android

import android.text.format.DateUtils
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import sh.zuse.core.AgentWidget
import sh.zuse.core.AgentWidget.Entry
import sh.zuse.core.AgentWidget.Item
import sh.zuse.core.AgentWidget.Style
import sh.zuse.core.AgentWidget.Tone

/** A widget an agent made, in the chat it was made in. */
@Composable
internal fun AgentWidgetCard(json: JsonObject) {
    val widget = remember(json) { AgentWidget.read(json) }
    if (widget == null) {
        Text("Update Zuse to see this widget.", color = MaterialTheme.colorScheme.onSurfaceVariant)
        return
    }
    val widgets = (LocalContext.current.applicationContext as ZuseApplication).homeWidgets
    // One that is on the Home Screen already takes over what is new in it.
    LaunchedEffect(json) { widgets.saw(json) }
    AgentWidgetTile(widget, Modifier.widthIn(max = 360.dp).padding(vertical = 6.dp)) {
        AddToHomeScreen(widget, widgets) { widgets.add(json) }
    }
}

@Composable
private fun RowScope.AddToHomeScreen(widget: AgentWidget, widgets: HomeWidgets, add: () -> Unit) {
    var steps by remember { mutableStateOf(false) }
    Row(
        Modifier.weight(1f)
            .clickable(role = Role.Button) { if (widgets.canAdd) add() else steps = true }
            .heightIn(min = 48.dp)
            .padding(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(ZuseIcons.AddCircle, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurface)
        Line("Add to Home Screen", MaterialTheme.typography.labelLarge, MaterialTheme.colorScheme.onSurface)
    }
    if (steps)
        ZuseNotice(
            "Add it from your Home Screen",
            "Touch and hold an empty spot, open the widgets and find Zuse. Then pick “${widget.title}”.",
        ) {
            steps = false
        }
}

/**
 * A widget as it looks on the Home Screen, at its full height. A button without a link opens the
 * chat there; here it does nothing, like links when [openLink] is null. [actions] are what a person
 * can do with the widget itself, in a strip below it.
 */
@Composable
internal fun AgentWidgetTile(
    widget: AgentWidget,
    modifier: Modifier = Modifier,
    saved: String? = null,
    openLink: ((String) -> Unit)? = LocalUriHandler.current::openUri,
    actions: (@Composable RowScope.() -> Unit)? = null,
) =
    Column(modifier.fillMaxWidth().clip(RoundedCornerShape(22.dp)).background(groupFill)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                val quiet = MaterialTheme.colorScheme.onSurfaceVariant
                Line(widget.title, MaterialTheme.typography.labelLarge, quiet, Modifier.weight(1f))
                if (saved != null) Line(saved, MaterialTheme.typography.bodySmall, quiet)
            }
            widget.items.forEach { ItemView(it, openLink) }
        }
        if (actions != null) {
            HorizontalDivider(color = chromeFill)
            Row(verticalAlignment = Alignment.CenterVertically, content = actions)
        }
    }

@Composable
private fun ItemView(item: Item, openLink: ((String) -> Unit)?) {
    val type = MaterialTheme.typography
    val text = MaterialTheme.colorScheme.onSurface
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    when (item) {
        is Item.Words ->
            Text(
                item.text,
                style =
                    when (item.style) {
                        Style.Title -> type.titleMedium
                        Style.Body -> type.bodyMedium
                        Style.Caption -> type.bodySmall
                    },
                color = item.tone.color(if (item.style == Style.Caption) quiet else text),
            )
        is Item.Number ->
            Column(Modifier.semantics(mergeDescendants = true) {}) {
                Line(
                    item.value,
                    type.headlineMedium.copy(fontWeight = FontWeight.SemiBold, fontFeatureSettings = "tnum"),
                    item.tone.color(text),
                )
                Line(item.label, type.bodySmall, quiet)
            }
        is Item.Gauge ->
            Column(
                Modifier.clearAndSetSemantics { contentDescription = "${item.label}, ${item.text}" },
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Line(item.label, type.bodySmall, text, Modifier.weight(1f))
                    Line(item.text, type.bodySmall, quiet)
                }
                Box(Modifier.fillMaxWidth().height(6.dp).clip(CircleShape).background(chromeFill)) {
                    Box(
                        Modifier.fillMaxWidth(item.value.toFloat())
                            .fillMaxHeight()
                            .clip(CircleShape)
                            .background(item.tone.color(sendFill))
                    )
                }
            }
        is Item.Entries ->
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) { item.entries.forEach { EntryView(it, openLink) } }
        is Item.Button ->
            Box(
                Modifier.fillMaxWidth()
                    .clip(RoundedCornerShape(12.dp))
                    .background(chromeFill)
                    .opens(item.link, openLink)
                    .padding(horizontal = 12.dp, vertical = 10.dp),
                contentAlignment = Alignment.Center,
            ) {
                Line(item.label, type.labelLarge, text)
            }
        is Item.Row ->
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                item.items.forEach { Box(Modifier.weight(1f)) { ItemView(it, openLink) } }
            }
    }
}

@Composable
private fun EntryView(entry: Entry, openLink: ((String) -> Unit)?) {
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val done = entry.done
    Row(
        Modifier.fillMaxWidth().semantics(mergeDescendants = true) {}.opens(entry.link, openLink),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        when (done) {
            null -> Box(Modifier.padding(horizontal = 4.dp).size(8.dp).clip(CircleShape).background(entry.tone.color(quiet)))
            true -> Icon(ZuseIcons.CheckCircle, "Done", Modifier.size(16.dp), tint = quiet)
            false ->
                Box(Modifier.size(16.dp).border(1.5.dp, quiet, CircleShape).semantics { contentDescription = "Not done" })
        }
        Text(
            entry.text,
            Modifier.weight(1f),
            style = MaterialTheme.typography.bodyMedium,
            color = if (done == true) quiet else MaterialTheme.colorScheme.onSurface,
            textDecoration = if (done == true) TextDecoration.LineThrough else null,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        entry.detail?.let {
            Line(it, MaterialTheme.typography.bodySmall, quiet, Modifier.widthIn(max = 140.dp))
        }
    }
}

@Composable
private fun Line(text: String, style: TextStyle, color: Color, modifier: Modifier = Modifier) =
    Text(text, modifier, style = style, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis)

private fun Modifier.opens(link: String?, openLink: ((String) -> Unit)?) =
    if (link == null || openLink == null) this else clickable(role = Role.Button) { openLink(link) }

@Composable
private fun Tone.color(plain: Color): Color =
    when (this) {
        Tone.Neutral -> plain
        Tone.Good -> PullRequestTint.open
        Tone.Warn -> PullRequestTint.attention
        Tone.Bad -> destructive
    }

/** Settings: every widget this phone knows. */
@Composable
internal fun WidgetsPage(widgets: HomeWidgets) {
    var deleting by remember { mutableStateOf<AgentWidget?>(null) }
    var busy by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(Unit) { widgets.refresh() }
    if (widgets.all.isEmpty()) NoAgentWidgets()
    widgets.all.forEach { widget ->
        key(widget.id) {
            AgentWidgetTile(widget, saved = DateUtils.getRelativeTimeSpanString(widget.updatedAt).toString()) {
                AddToHomeScreen(widget, widgets) { widgets.add(widget) }
                SmallIcon(ZuseIcons.TrashBinMinimalistic, "Delete ${widget.title}", { deleting = widget })
            }
        }
    }
    deleting?.let { widget ->
        ZuseConfirm(
            "Delete “${widget.title}”?",
            "It also goes from your Home Screen and the computer that made it.",
            "Delete",
            onConfirm = {
                busy = true
                scope.launch {
                    widgets.delete(widget)
                    busy = false
                    deleting = null
                }
            },
            onDismiss = { deleting = null },
            busy = busy,
        )
    }
    widgets.problem?.let { ZuseNotice("The widget wasn’t deleted", it) { widgets.problem = null } }
}

@Composable
internal fun NoAgentWidgets() =
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 48.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(ZuseIcons.Widget, null, Modifier.size(28.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(
            "No widgets yet",
            style = MaterialTheme.typography.titleMedium,
            color = MaterialTheme.colorScheme.onSurface,
        )
        Text(
            "Ask an agent for one, such as “a widget with my open pull requests”. It shows in the chat, and here.",
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
        )
    }
