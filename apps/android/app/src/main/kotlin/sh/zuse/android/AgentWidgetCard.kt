package sh.zuse.android

import android.text.format.DateUtils
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.colorResource
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import sh.zuse.core.AgentWidget
import sh.zuse.core.AgentWidget.Entry
import sh.zuse.core.AgentWidget.Item
import sh.zuse.core.AgentWidget.Style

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
 * can do with the widget itself, below it.
 */
@Composable
internal fun AgentWidgetTile(
    widget: AgentWidget,
    modifier: Modifier = Modifier,
    saved: String? = null,
    openLink: ((String) -> Unit)? = LocalUriHandler.current::openUri,
    actions: (@Composable RowScope.() -> Unit)? = null,
) =
    Column(modifier.fillMaxWidth()) {
        Column(
            Modifier.fillMaxWidth()
                .clip(RoundedCornerShape(22.dp))
                .background(colorResource(R.color.widget_background))
                // A line of a list has room of its own below it.
                .padding(start = 8.dp, top = 8.dp, end = 8.dp, bottom = if (widget.items.lastOrNull() is Item.Entries) 5.dp else 8.dp),
            verticalArrangement = Arrangement.spacedBy(7.dp),
        ) {
            Row(
                Modifier.padding(start = 11.dp, top = 7.dp, end = 11.dp, bottom = 2.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Line(widget.title, words(16, FontWeight.SemiBold), TEXT, Modifier.weight(1f).alignByBaseline())
                if (saved != null) Line(saved, words(12), QUIET, Modifier.alignByBaseline())
            }
            widget.items.forEach { ItemView(it, openLink) }
        }
        if (actions != null) Row(verticalAlignment = Alignment.CenterVertically, content = actions)
    }

private val TEXT = Color(WidgetSheet.TEXT)
private val QUIET = Color(WidgetSheet.QUIET)
private val INK = Color(WidgetSheet.INK)

@Composable
private fun words(size: Int, weight: FontWeight = FontWeight.Medium) =
    MaterialTheme.typography.bodyMedium.copy(
        fontSize = size.sp,
        lineHeight = (size * 1.3f).sp,
        fontWeight = weight,
        fontFeatureSettings = "tnum",
    )

@Composable
private fun ItemView(item: Item, openLink: ((String) -> Unit)?) {
    when (item) {
        is Item.Words ->
            Text(
                item.text,
                Modifier.padding(horizontal = 11.dp, vertical = 2.dp),
                style =
                    when (item.style) {
                        Style.Title -> words(20, FontWeight.SemiBold)
                        Style.Body -> words(15)
                        Style.Caption -> words(12)
                    },
                color = Color(item.tone.color(if (item.style == Style.Caption) WidgetSheet.QUIET else WidgetSheet.TEXT)),
            )
        is Item.Number -> {
            val alert = item.tone.alert
            Column(
                Modifier.fillMaxWidth()
                    .clip(TILE)
                    .background(alert?.let(::Color) ?: colorResource(R.color.widget_tile))
                    .padding(horizontal = 13.dp, vertical = 8.dp)
                    .semantics(mergeDescendants = true) {}
            ) {
                val style = words(30, FontWeight.SemiBold).copy(letterSpacing = (-1.2).sp, lineHeight = 34.sp)
                Line(item.value, style, if (alert == null) TEXT else INK)
                Line(item.label, words(12), if (alert == null) QUIET else INK)
            }
        }
        is Item.Gauge ->
            BoxWithConstraints(Modifier.fillMaxWidth()) {
                val context = LocalContext.current
                val lane = remember(item, maxWidth) { gauge(context, item, maxWidth.value).asImageBitmap() }
                Image(lane, "${item.label}, ${item.text}", Modifier.fillMaxWidth(), contentScale = ContentScale.FillWidth)
            }
        is Item.Entries -> Column { item.entries.forEach { EntryView(it, openLink) } }
        is Item.Button ->
            Row(
                Modifier.fillMaxWidth()
                    .clip(TILE)
                    .background(colorResource(R.color.widget_tile))
                    .opens(item.link, openLink)
                    .heightIn(min = 44.dp)
                    .padding(horizontal = 13.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Line(item.label, words(14, FontWeight.SemiBold), TEXT, Modifier.weight(1f))
                Icon(painterResource(R.drawable.widget_open), null, Modifier.size(14.dp), tint = TEXT)
            }
        is Item.Row ->
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                item.items.forEach { Box(Modifier.weight(1f)) { ItemView(it, openLink) } }
            }
    }
}

private val TILE = RoundedCornerShape(16.dp)

@Composable
private fun EntryView(entry: Entry, openLink: ((String) -> Unit)?) {
    val done = entry.done
    Row(
        Modifier.fillMaxWidth()
            .semantics(mergeDescendants = true) {}
            .opens(entry.link, openLink)
            .heightIn(min = 44.dp)
            .padding(horizontal = 11.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (done != null)
            Icon(
                painterResource(if (done) R.drawable.widget_checked else R.drawable.widget_unchecked),
                if (done) "Done" else "Not done",
                Modifier.size(15.dp),
                tint = Color.Unspecified,
            )
        val color =
            when {
                done == true -> WidgetSheet.QUIET
                entry.detail == null -> entry.tone.color(WidgetSheet.TEXT)
                else -> WidgetSheet.TEXT
            }
        Line(entry.text, words(15), Color(color), Modifier.weight(1f))
        entry.detail?.let {
            Line(it, words(13), Color(entry.tone.color(WidgetSheet.QUIET)), Modifier.widthIn(max = 140.dp))
        }
    }
}

@Composable
private fun Line(text: String, style: TextStyle, color: Color, modifier: Modifier = Modifier) =
    Text(text, modifier, style = style, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis)

private fun Modifier.opens(link: String?, openLink: ((String) -> Unit)?) =
    if (link == null || openLink == null) this else clickable(role = Role.Button) { openLink(link) }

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
