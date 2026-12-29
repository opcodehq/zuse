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
import androidx.compose.ui.unit.sp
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
    Column(
        modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(22.dp))
            .background(MaterialTheme.colorScheme.surfaceContainer)
    ) {
        val last = widget.items.lastOrNull()
        Column(
            // A line has room of its own below it.
            Modifier.padding(start = 18.dp, top = 16.dp, end = 18.dp, bottom = if (last.ruled) 4.dp else 18.dp)
        ) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                val quiet = MaterialTheme.colorScheme.onSurfaceVariant
                Line(
                    widget.title,
                    MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                    MaterialTheme.colorScheme.onSurface,
                    Modifier.weight(1f),
                )
                if (saved != null) Line(saved, MaterialTheme.typography.bodySmall, quiet)
            }
            widget.items.forEachIndexed { index, item ->
                // The lines of a list go on into a button below it.
                val joins = item is Item.Button && widget.items.getOrNull(index - 1).ruled
                Box(Modifier.padding(top = if (joins) 0.dp else 14.dp)) { ItemView(item, openLink) }
            }
        }
        if (actions != null) {
            HorizontalDivider(color = chromeFill)
            Row(verticalAlignment = Alignment.CenterVertically, content = actions)
        }
    }

/** Whether it is drawn as rows with a thin line above each. */
private val Item?.ruled: Boolean
    get() = this is Item.Entries || this is Item.Button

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
                        Style.Title -> type.titleLarge.copy(fontSize = 19.sp, fontWeight = FontWeight.SemiBold)
                        Style.Body -> type.bodyMedium
                        Style.Caption -> type.bodySmall
                    },
                color = item.tone.color(if (item.style == Style.Caption) quiet else text),
            )
        is Item.Number ->
            Column(Modifier.semantics(mergeDescendants = true) {}) {
                Line(
                    item.value,
                    type.headlineLarge.copy(fontSize = 34.sp, fontWeight = FontWeight.SemiBold),
                    item.tone.color(text),
                )
                Line(item.label, type.bodySmall, quiet)
            }
        is Item.Gauge ->
            Column(
                Modifier.clearAndSetSemantics { contentDescription = "${item.label}, ${item.text}" },
                verticalArrangement = Arrangement.spacedBy(8.dp),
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
                            .background(item.tone.alert.color(text))
                    )
                }
            }
        is Item.Entries ->
            Column { item.entries.forEach { EntryView(it, openLink) } }
        is Item.Button ->
            Ruled(Modifier.opens(item.link, openLink)) {
                Line(item.label, type.labelLarge, quiet, Modifier.weight(1f))
                // The arrow ends where the text above it ends.
                Icon(ZuseIcons.AltArrowRight, null, Modifier.size(16.dp).offset(x = 5.dp), tint = quiet)
            }
        is Item.Row ->
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                item.items.forEach { Box(Modifier.weight(1f)) { ItemView(it, openLink) } }
            }
    }
}

@Composable
private fun Ruled(modifier: Modifier, content: @Composable RowScope.() -> Unit) =
    Column(modifier.fillMaxWidth()) {
        HorizontalDivider(color = chromeFill)
        Row(
            Modifier.heightIn(min = 48.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            verticalAlignment = Alignment.CenterVertically,
            content = content,
        )
    }

@Composable
private fun EntryView(entry: Entry, openLink: ((String) -> Unit)?) {
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val done = entry.done
    // Only what needs a person stands out, and only once.
    val alert = entry.tone.alert
    Ruled(Modifier.semantics(mergeDescendants = true) {}.opens(entry.link, openLink)) {
        when (done) {
            null -> Unit
            true -> Icon(ZuseIcons.CheckCircle, "Done", Modifier.size(18.dp), tint = quiet)
            false ->
                Box(Modifier.size(18.dp).border(1.5.dp, quiet, CircleShape).semantics { contentDescription = "Not done" })
        }
        Text(
            entry.text,
            Modifier.weight(1f),
            style = MaterialTheme.typography.bodyMedium,
            color =
                when {
                    done == true -> quiet
                    entry.detail == null -> alert.color(MaterialTheme.colorScheme.onSurface)
                    else -> MaterialTheme.colorScheme.onSurface
                },
            textDecoration = if (done == true) TextDecoration.LineThrough else null,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        entry.detail?.let {
            Line(it, MaterialTheme.typography.bodySmall, alert.color(quiet), Modifier.widthIn(max = 140.dp))
        }
    }
}

@Composable
private fun Line(text: String, style: TextStyle, color: Color, modifier: Modifier = Modifier) =
    Text(text, modifier, style = style, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis)

private fun Modifier.opens(link: String?, openLink: ((String) -> Unit)?) =
    if (link == null || openLink == null) this else clickable(role = Role.Button) { openLink(link) }

/** Good news and no news look alike where only what needs a person has a color. */
internal val Tone.alert: Tone
    get() = if (this == Tone.Good) Tone.Neutral else this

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
