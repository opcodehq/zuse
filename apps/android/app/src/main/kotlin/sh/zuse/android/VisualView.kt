package sh.zuse.android

import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.*
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kotlin.math.roundToInt
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import sh.zuse.core.*

/** What a visual's elements need while they are drawn. */
private class VisualScope(
    val session: VisualSession,
    val state: VisualState,
    val script: String,
    val connected: Boolean,
    val theme: (VisualToken) -> Int,
) {
    fun color(color: VisualColor) = Color(color.argb(theme))

    fun use(node: VisualNode, argument: VisualArgument) = session.use(node, argument)
}

/** A visual an agent made, drawn in the reply with the phone's own controls. */
@Composable
fun VisualMessage(message: Message) {
    val title = message.content.text("title") ?: "Visual"
    val id = message.content.text("id")
    val panes = LocalChatPanes.current
    if (id == null || panes == null) {
        MediaRow(ZuseIcons.MagicStick3, title, "Open this chat on your computer to see the visual.")
        return
    }
    val workspace = panes.workspace
    val session = remember(panes.chatId, id) { workspace.visuals.session(panes.chatId, id) }
    val host = workspace.visuals.host(workspace.paneClient)
    var attempt by remember(session) { mutableIntStateOf(0) }
    LaunchedEffect(session, host, attempt) { if (attempt > 0) session.retry() else session.show(host) }
    DisposableEffect(session) { onDispose { session.hide() } }
    val state by session.state.collectAsState()
    VisualContent(title, session, state, message.content.text("path").orEmpty(), host != null) { attempt += 1 }
}

@Composable
internal fun VisualContent(
    title: String,
    session: VisualSession,
    state: VisualState,
    script: String,
    connected: Boolean,
    retry: () -> Unit,
) {
    val tree = state.tree
    val error = state.error
    val theme = visualTheme()
    Column(
        Modifier.fillMaxWidth().padding(vertical = 4.dp).semantics { paneTitle = title },
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (tree != null) VisualElement(tree, VisualScope(session, state, script, connected && error == null, theme))
        when {
            error != null -> MediaRow(ZuseIcons.MagicStick3, title, error, action = "Retry".takeIf { connected }, onClick = retry.takeIf { connected })
            tree == null ->
                MediaRow(
                    ZuseIcons.MagicStick3,
                    title,
                    if (connected) null else "Shown once your computer is connected",
                    busy = connected,
                )
        }
    }
}

/** The theme's colors, opaque: a visual mixes and fades them itself. */
@Composable
private fun visualTheme(): (VisualToken) -> Int {
    val dark = isZuseDarkTheme()
    val scheme = MaterialTheme.colorScheme
    return remember(dark, scheme) {
        val chart =
            listOf(scheme.primary.toArgb()) +
                (if (dark) listOf(0x2DD4BF, 0xFBBF24, 0xFB7185, 0xA78BFA, 0x38BDF8)
                    else listOf(0x0D9488, 0xD97706, 0xE11D48, 0x7C3AED, 0x0284C7))
                    .map { it or OPAQUE }
        val token: (VisualToken) -> Int = {
            when (it.name) {
                "Muted" -> scheme.onSurfaceVariant.toArgb()
                "Faint" -> (if (dark) 0x7D7D78 else 0x8F8F88) or OPAQUE
                "Accent" -> scheme.primary.toArgb()
                "OnAccent" -> scheme.onPrimary.toArgb()
                "Success" -> (if (dark) 0x3FB950 else 0x1F8A3B) or OPAQUE
                "Warning" -> (if (dark) 0xE3A23C else 0xB4690E) or OPAQUE
                "Danger" -> (if (dark) 0xFF6B5E else 0xD93B2E) or OPAQUE
                "Border" -> (if (dark) 0x323232 else 0xDCDCD8) or OPAQUE
                "Chart" -> chart[it.index.mod(chart.size)]
                "Rgb" -> it.index or OPAQUE
                else -> scheme.onSurface.toArgb()
            }
        }
        token
    }
}

private const val OPAQUE = 0xFF000000.toInt()

@Composable
private fun VisualElement(node: VisualNode, scope: VisualScope) {
    when (val kind = node.kind) {
        is VisualKind.Stack -> VisualStack(node, kind, scope)
        is VisualKind.Grid -> VisualGrid(kind, scope)
        is VisualKind.Text -> VisualText(kind, scope)
        VisualKind.Rule -> Box(Modifier.fillMaxWidth().height(1.dp).background(scope.color(VisualColor(VisualToken("Border")))))
        is VisualKind.Space -> Spacer(Modifier.size(kind.size.dp))
        is VisualKind.Stat -> VisualStat(kind, scope)
        is VisualKind.Table -> VisualTable(kind, scope)
        is VisualKind.Chart -> VisualChartView(kind.chart, scope)
        is VisualKind.Canvas -> VisualCanvas(node, kind, scope)
        is VisualKind.Button ->
            JoinedButton(
                kind.label,
                Joined.Alone,
                { scope.use(node, VisualArgument.None) },
                tone = if (kind.primary) ButtonTone.Primary else ButtonTone.Quiet,
                enabled = scope.connected && kind.onClick != null,
            )
        is VisualKind.Tabs -> VisualTabs(node, kind, scope)
        is VisualKind.Toggle ->
            Row(
                Modifier.heightIn(min = 44.dp)
                    .toggleable(kind.value, enabled = scope.connected, role = Role.Switch) { scope.use(node, VisualArgument.Bool(it)) },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Switch(kind.value, null, enabled = scope.connected)
                Text(kind.label, style = MaterialTheme.typography.bodyMedium)
            }
        is VisualKind.Slider -> VisualSlider(node, kind, scope)
        is VisualKind.Link -> VisualLink(kind)
        is VisualKind.Image -> VisualImage(kind, scope)
        is VisualKind.Unsupported ->
            MediaRow(
                ZuseIcons.MagicStick3,
                when (kind.name) {
                    "Scene" -> "3D scene"
                    "Shader" -> "Live shader"
                    else -> "Part of this visual"
                },
                "Open this chat on your computer to see it.",
            )
    }
}

@Composable
private fun VisualStack(node: VisualNode, stack: VisualKind.Stack, scope: VisualScope) {
    val tap =
        if (stack.onClick == null) Modifier
        else
            Modifier.clip(RoundedCornerShape(6.dp)).clickable(enabled = scope.connected, role = Role.Button) {
                scope.use(node, VisualArgument.None)
            }
    if (!stack.horizontal) {
        Column(
            Modifier.fillMaxWidth().then(tap),
            verticalArrangement = Arrangement.spacedBy(stack.gap.dp),
            horizontalAlignment =
                when (stack.align) {
                    VisualAlign.Start -> Alignment.Start
                    VisualAlign.Center -> Alignment.CenterHorizontally
                    VisualAlign.End -> Alignment.End
                },
        ) {
            stack.children.forEach { child ->
                key(child.path) { Box(child.width?.let { Modifier.width(it.dp) } ?: Modifier) { VisualElement(child, scope) } }
            }
        }
        return
    }
    Layout({ stack.children.forEach { child -> key(child.path) { Box { VisualElement(child, scope) } } } }, Modifier.fillMaxWidth().then(tap)) {
        measurables,
        constraints ->
        val gap = stack.gap.dp.roundToPx()
        val children =
            measurables.mapIndexed { index, it ->
                val child = stack.children[index]
                val fixed = child.width?.dp?.roundToPx()
                VisualRows.Child(
                    fixed ?: it.maxIntrinsicWidth(Constraints.Infinity),
                    fixed ?: maxOf(it.minIntrinsicWidth(Constraints.Infinity), child.least.dp.roundToPx()),
                    child.fluid,
                    fixed != null,
                )
            }
        val lines = VisualRows.lines(children, constraints.maxWidth, gap, stack.wraps)
        var index = 0
        val placed =
            lines.map { widths ->
                widths.map { width -> measurables[index++].measure(Constraints(maxWidth = width)) to width }
            }
        val heights = placed.map { line -> line.maxOf { it.first.height } }
        layout(constraints.maxWidth, heights.sum() + gap * maxOf(0, heights.size - 1)) {
            var y = 0
            placed.forEachIndexed { at, line ->
                val used = line.sumOf { it.second } + gap * (line.size - 1)
                val spare = maxOf(0, constraints.maxWidth - used)
                val between = if (stack.justify == "Between" && line.size > 1) spare / (line.size - 1) else 0
                var x = if (stack.justify == "Center") spare / 2 else if (stack.justify == "End") spare else 0
                for ((child, width) in line) {
                    val top =
                        when (stack.align) {
                            VisualAlign.Start -> 0
                            VisualAlign.Center -> (heights[at] - child.height) / 2
                            VisualAlign.End -> heights[at] - child.height
                        }
                    child.placeRelative(x, y + top)
                    x += width + gap + between
                }
                y += heights[at] + gap
            }
        }
    }
}

@Composable
private fun VisualGrid(grid: VisualKind.Grid, scope: VisualScope) {
    Layout({ grid.children.forEach { child -> key(child.path) { Box { VisualElement(child, scope) } } } }, Modifier.fillMaxWidth()) {
        measurables,
        constraints ->
        val gap = grid.gap.dp.roundToPx()
        val least =
            measurables.withIndex().maxOfOrNull { (index, it) ->
                maxOf(it.minIntrinsicWidth(Constraints.Infinity), grid.children[index].least.dp.roundToPx())
            } ?: 0
        val columns = VisualRows.columns(grid.columns, least, constraints.maxWidth, gap)
        val width = (constraints.maxWidth - gap * (columns - 1)) / columns
        val rows = measurables.map { it.measure(Constraints(maxWidth = width)) }.chunked(columns)
        val heights = rows.map { row -> row.maxOf { it.height } }
        layout(constraints.maxWidth, heights.sum() + gap * maxOf(0, heights.size - 1)) {
            var y = 0
            rows.forEachIndexed { at, row ->
                row.forEachIndexed { column, cell -> cell.placeRelative(column * (width + gap), y) }
                y += heights[at] + gap
            }
        }
    }
}

private fun VisualTextStyle.span(color: Color) =
    SpanStyle(
        color = color,
        fontWeight = FontWeight(weight),
        fontStyle = if (italic) FontStyle.Italic else null,
        fontFamily = if (mono) FontFamily.Monospace else null,
    )

@Composable
private fun VisualText(text: VisualKind.Text, scope: VisualScope) {
    val base = text.style.color?.let(scope::color) ?: MaterialTheme.colorScheme.onSurface
    Text(
        buildAnnotatedString {
            text.spans.forEach { span ->
                withStyle(span.style.span(span.style.color?.let(scope::color) ?: base)) { append(span.text) }
            }
        },
        fontSize = text.style.size.sp,
        lineHeight = text.style.line.sp,
        textAlign =
            when (text.align) {
                VisualAlign.Start -> TextAlign.Start
                VisualAlign.Center -> TextAlign.Center
                VisualAlign.End -> TextAlign.End
            },
        maxLines = if (text.truncates) 1 else Int.MAX_VALUE,
        overflow = TextOverflow.Ellipsis,
        modifier = if (text.align == VisualAlign.Start) Modifier else Modifier.fillMaxWidth(),
    )
}

/** A headline figure over a short label. A tone marks the change, or the figure when nothing changed. */
@Composable
private fun VisualStat(stat: VisualKind.Stat, scope: VisualScope) {
    val tone = stat.tone?.let(scope::color)
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Column(Modifier.semantics(mergeDescendants = true) {}, verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(
                stat.value,
                Modifier.alignByBaseline(),
                fontSize = 21.sp,
                lineHeight = 28.sp,
                fontWeight = FontWeight.Medium,
                color = tone.takeIf { stat.delta == null } ?: MaterialTheme.colorScheme.onSurface,
            )
            stat.delta?.let { Text(it, Modifier.alignByBaseline(), fontSize = 12.sp, lineHeight = 18.sp, color = tone ?: muted) }
        }
        if (stat.label.isNotEmpty()) Text(stat.label, fontSize = 12.sp, lineHeight = 17.sp, color = muted)
    }
}

/** A bold header and hairlines between rows. One too wide for the phone scrolls sideways. */
@Composable
private fun VisualTable(table: VisualKind.Table, scope: VisualScope) {
    val columns = table.width
    if (columns == 0) return
    val header = table.columns.any { it.label.isNotEmpty() }
    val line = scope.color(VisualColor(VisualToken("Border")))
    val rules = remember { mutableStateOf(emptyList<Int>()) }
    Layout(
        {
            if (header)
                repeat(columns) { column ->
                    VisualCell(table.columns.getOrNull(column)?.align) {
                        Text(table.columns.getOrNull(column)?.label.orEmpty(), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                    }
                }
            table.rows.forEach { row ->
                repeat(columns) { column ->
                    VisualCell(table.columns.getOrNull(column)?.align) { row.getOrNull(column)?.let { VisualElement(it, scope) } }
                }
            }
        },
        // Scrolling lifts the greatest width and leaves the least, which is the width on screen.
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).drawBehind {
            rules.value.forEach { drawRect(line, Offset(0f, it.toFloat()), Size(size.width, 1.dp.toPx())) }
        },
    ) { measurables, constraints ->
        val rows = measurables.chunked(columns)
        val screen = constraints.minWidth
        val least =
            (0 until columns).map { column ->
                table.columns.getOrNull(column)?.width?.dp?.roundToPx()?.plus(16.dp.roundToPx())
                    ?: rows.maxOf { it[column].minIntrinsicWidth(Constraints.Infinity) }
            }
        val fixed = (0 until columns).map { table.columns.getOrNull(it)?.width != null }
        val open = fixed.count { !it }
        val room = screen - least.filterIndexed { index, _ -> fixed[index] }.sum()
        val even = if (open > 0) room / open else 0
        // Equal columns, as on desktop, until a word doesn't fit in one.
        val widths =
            if (least.withIndex().all { fixed[it.index] || it.value <= even }) least.mapIndexed { index, it -> if (fixed[index]) it else even }
            else {
                val spare = maxOf(0, room - least.filterIndexed { index, _ -> !fixed[index] }.sum())
                least.mapIndexed { index, it -> if (fixed[index]) it else it + spare / maxOf(1, open) }
            }
        val cells = rows.map { row -> row.mapIndexed { index, it -> it.measure(Constraints.fixedWidth(widths[index])) } }
        val heights = cells.map { row -> row.maxOf { it.height } }
        var total = 0
        val lines = ArrayList<Int>()
        heights.forEachIndexed { index, height ->
            if (index > 0) lines += total
            total += height
        }
        layout(maxOf(screen, widths.sum()), total) {
            rules.value = lines
            var y = 0
            cells.forEachIndexed { at, row ->
                var x = 0
                row.forEachIndexed { index, cell ->
                    cell.placeRelative(x, y)
                    x += widths[index]
                }
                y += heights[at]
            }
        }
    }
}

@Composable
private fun VisualCell(align: VisualAlign?, content: @Composable () -> Unit) {
    Box(
        Modifier.padding(horizontal = 8.dp, vertical = 8.dp),
        contentAlignment =
            when (align) {
                VisualAlign.Center -> Alignment.TopCenter
                VisualAlign.End -> Alignment.TopEnd
                else -> Alignment.TopStart
            },
    ) {
        content()
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun VisualTabs(node: VisualNode, tabs: VisualKind.Tabs, scope: VisualScope) {
    Row(Modifier.horizontalScroll(rememberScrollState()).selectableGroupSemantics(), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
        tabs.options.forEach { option ->
            val chosen = option == tabs.value
            Box(
                Modifier.heightIn(min = 44.dp)
                    .selectable(chosen, enabled = scope.connected, role = Role.Tab) { if (!chosen) scope.use(node, VisualArgument.Text(option)) }
                    .padding(vertical = 5.dp)
                    .clip(CircleShape)
                    .background(if (chosen) chromeFill else Color.Transparent)
                    .padding(horizontal = 12.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    option,
                    Modifier.padding(vertical = 6.dp),
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = if (chosen) FontWeight.Medium else FontWeight.Normal,
                    color = if (chosen) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                )
            }
        }
    }
}

private fun Modifier.selectableGroupSemantics() = semantics { selectableGroup() }

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun VisualSlider(node: VisualNode, slider: VisualKind.Slider, scope: VisualScope) {
    val value = scope.state.slider?.takeIf { it.first == node.path }?.second ?: slider.value
    val colors = MaterialTheme.colorScheme
    val track = scope.color(VisualColor(VisualToken("Border")))
    Column(Modifier.fillMaxWidth()) {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(slider.label, Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
            Text(slider.format.format(value), style = MaterialTheme.typography.bodySmall)
        }
        Slider(
            value.toFloat(),
            { moved ->
                val next = slider.snapped(moved.toDouble())
                if (next != value) scope.use(node, VisualArgument.Number(next))
            },
            Modifier.fillMaxWidth().height(36.dp).semantics {
                contentDescription = slider.label
                stateDescription = slider.format.format(value)
            },
            enabled = scope.connected && slider.onChange != null,
            valueRange = slider.min.toFloat()..slider.max.toFloat().coerceAtLeast(slider.min.toFloat() + 1e-6f),
            thumb = { Box(Modifier.size(20.dp).background(colors.onSurface, CircleShape)) },
            track = { state ->
                val span = state.valueRange.endInclusive - state.valueRange.start
                val along = ((state.value - state.valueRange.start) / span).coerceIn(0f, 1f)
                Canvas(Modifier.fillMaxWidth().height(4.dp)) {
                    drawRoundRect(track, cornerRadius = CornerRadius(size.height / 2))
                    drawRoundRect(colors.primary, size = Size(size.width * along, size.height), cornerRadius = CornerRadius(size.height / 2))
                }
            },
        )
    }
}

@Composable
private fun VisualLink(link: VisualKind.Link) {
    val openPullRequest = LocalPullRequestOpener.current
    val uris = LocalUriHandler.current
    val url = link.url
    Text(
        link.label,
        if (url == null) Modifier
        else
            Modifier.clickable(role = Role.Button) {
                val pull = PullRequestLink.parse(url)
                if (pull != null && openPullRequest != null) openPullRequest(pull) else runCatching { uris.openUri(url) }
            },
        style = MaterialTheme.typography.bodyMedium,
        color = if (url == null) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.primary,
    )
}

@Composable
private fun VisualImage(image: VisualKind.Image, scope: VisualScope) {
    val path = VisualFiles.asset(scope.script, image.asset)
    if (path == null)
        Text("Couldn't show ${image.asset}", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    else InlinePicture(ChatPicture(path, attached = true), image.alt ?: image.asset, image.height.dp, radius = 6.dp)
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun VisualChartView(chart: VisualChart, scope: VisualScope) {
    val measurer = rememberTextMeasurer(256)
    val density = LocalDensity.current
    val style = TextStyle(fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
    var width by remember { mutableFloatStateOf(0f) }
    val line = with(density) { measurer.measure("0", style).size.height.toDp().value }
    val plan =
        remember(chart, width, density, line) {
            chart.plan(width, line) { with(density) { measurer.measure(it, style, maxLines = 1).size.width.toDp().value } }
        }
    val laid by rememberUpdatedState(plan)
    var touch by remember(chart) { mutableStateOf<Offset?>(null) }
    val index = touch?.let { chart.index(plan, it.x, it.y) }
    val point = touch?.let { chart.nearest(plan, it.x, it.y) }?.takeIf { chart.kind == VisualChart.Kind.Scatter }
    val text = MaterialTheme.colorScheme.onSurface
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    val border = scope.color(VisualColor(VisualToken("Border")))
    val surface = MaterialTheme.colorScheme.background
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        FlowRow(
            Modifier.heightIn(min = 18.dp),
            horizontalArrangement = Arrangement.spacedBy(14.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            val small = MaterialTheme.typography.labelMedium
            index?.let { chart.labels.getOrNull(it) }?.let { Text(it, style = small, fontWeight = FontWeight.SemiBold) }
            point?.let {
                val (x, y) = chart.series[it.series].points[it.index]
                Text("${chart.xFormat.format(x)} · ${chart.format.format(y)}", style = small)
            }
            if (chart.showsLegend || index != null)
                chart.series.forEach { series ->
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Box(Modifier.size(8.dp).background(scope.color(series.color), RoundedCornerShape(2.dp)))
                        if (series.name.isNotEmpty()) Text(series.name, style = small, color = muted)
                        index?.let { series.values.getOrNull(it) }?.let { Text(chart.format.format(it), style = small, color = text) }
                    }
                }
        }
        Canvas(
            Modifier.fillMaxWidth()
                .height(chart.height.dp)
                .onSizeChanged { width = it.width / density.density }
                .semantics { contentDescription = chart.summary(plan) }
                .pointerInput(chart) {
                    detectTapGestures { at ->
                        val spot = at / density.density
                        // The same place again puts the readout away.
                        val same = touch?.let { chart.index(laid, it.x, it.y) == chart.index(laid, spot.x, spot.y) } == true
                        touch = if (same) null else spot
                    }
                }
                .pointerInput(chart) {
                    detectHorizontalDragGestures(onDragStart = { touch = it / density.density }) { change, _ ->
                        change.consume()
                        touch = change.position / density.density
                    }
                }
        ) {
            drawChart(chart, plan, index, point, measurer, style, scope::color, border, muted, surface)
        }
    }
}

private fun DrawScope.drawChart(
    chart: VisualChart,
    plan: VisualChart.Plan,
    index: Int?,
    point: VisualChart.Mark.Dot?,
    measurer: TextMeasurer,
    style: TextStyle,
    color: (VisualColor) -> Color,
    border: Color,
    muted: Color,
    surface: Color,
) {
    val unit = density
    plan.grid.forEach { (x1, y1, x2, y2) -> drawLine(border, Offset(x1, y1) * unit, Offset(x2, y2) * unit, 1f * unit) }
    val plot = plan.plot
    if (index != null) {
        if (chart.kind == VisualChart.Kind.Bar) {
            val band = (if (chart.horizontal) plot.height else plot.width) / plan.count
            val at =
                if (chart.horizontal) Offset(plot.x, plot.y + band * index) to Size(plot.width, band)
                else Offset(plot.x + band * index, plot.y) to Size(band, plot.height)
            drawRect(muted.copy(alpha = .1f), at.first * unit, at.second * unit)
        } else {
            val x = chart.along(plot, index)
            drawLine(muted.copy(alpha = .5f), Offset(x, plot.y) * unit, Offset(x, plot.y + plot.height) * unit, unit)
        }
    }
    fun path(points: List<Pair<Float, Float>>, close: Boolean) =
        Path().apply {
            points.forEachIndexed { at, (x, y) -> if (at == 0) moveTo(x * unit, y * unit) else lineTo(x * unit, y * unit) }
            if (close) close()
        }
    plan.marks.forEach { mark ->
        val paint = color(mark.color)
        when (mark) {
            is VisualChart.Mark.Bar ->
                drawRoundRect(
                    paint,
                    Offset(mark.rect.x, mark.rect.y) * unit,
                    Size(mark.rect.width, mark.rect.height) * unit,
                    CornerRadius(minOf(mark.radius, mark.rect.width / 2, mark.rect.height / 2) * unit),
                )
            is VisualChart.Mark.Area -> drawPath(path(mark.points, true), paint.copy(alpha = paint.alpha * .16f))
            is VisualChart.Mark.Line ->
                drawPath(path(mark.points, false), paint, style = Stroke(2f * unit, cap = StrokeCap.Round, join = StrokeJoin.Round))
            is VisualChart.Mark.Dot -> drawCircle(paint, (if (mark == point) mark.radius + 2 else mark.radius) * unit, Offset(mark.x, mark.y) * unit)
        }
    }
    if (index != null && (chart.kind == VisualChart.Kind.Line || chart.kind == VisualChart.Kind.Area))
        chart.series.forEach { series ->
            val value = series.values.getOrNull(index) ?: return@forEach
            val y = plot.y + plot.height * (1 - ((value - plan.low) / (plan.high - plan.low)).toFloat())
            val at = Offset(chart.along(plot, index), y) * unit
            drawCircle(surface, 5.5f * unit, at)
            drawCircle(color(series.color), 3.5f * unit, at)
        }
    plan.labels.forEach { label ->
        val words = measurer.measure(label.text, style, maxLines = 1)
        val x =
            when (label.align) {
                VisualAlign.Start -> label.x * unit
                VisualAlign.Center -> label.x * unit - words.size.width / 2f
                VisualAlign.End -> label.x * unit - words.size.width
            }
        drawText(words, topLeft = Offset(x, label.y * unit - if (label.middle) words.size.height / 2f else 0f))
    }
}

/** A drawing the visual's script makes for this phone's width, again as it moves or is touched. */
@Composable
private fun VisualCanvas(node: VisualNode, canvas: VisualKind.Canvas, scope: VisualScope) {
    val density = LocalDensity.current
    val measurer = rememberTextMeasurer(64)
    var width by remember { mutableFloatStateOf(0f) }
    var pointer by remember { mutableStateOf<Triple<Float, Float, Boolean>?>(null) }
    val session = scope.session
    LaunchedEffect(session, node.path, scope.state.drawn, canvas.animates, scope.connected) {
        if (!scope.connected) return@LaunchedEffect
        if (canvas.animates) {
            // Each frame is asked for once the last one is here, so a slow connection only slows it.
            while (width <= 0f) delay(16)
            while (session.draw(node, width, pointer)) delay(33)
        } else
            snapshotFlow { width to pointer }.distinctUntilChanged().collectLatest { (width, pointer) ->
                if (width > 0f) session.draw(node, width, pointer)
            }
    }
    val drawings = scope.state.canvases[node.path].orEmpty()
    val tap by rememberUpdatedState { at: Offset ->
        if (canvas.onClick != null && scope.connected) scope.use(node, VisualArgument.Point(at.x, at.y))
    }
    Canvas(
        Modifier.fillMaxWidth()
            .height(canvas.height.dp)
            .clipToBounds()
            .onSizeChanged { width = it.width / density.density }
            .pointerInput(node.path) { detectTapGestures { tap(it / density.density) } }
            .pointerInput(node.path) {
                awaitEachGesture {
                    // Follows the finger without taking it from the transcript's scrolling.
                    awaitFirstDown(requireUnconsumed = false)
                    do {
                        val event = awaitPointerEvent()
                        val change = event.changes.first()
                        pointer =
                            if (change.pressed && !change.isConsumed) Triple(change.position.x / density.density, change.position.y / density.density, true)
                            else null
                    } while (event.changes.any { it.pressed })
                    pointer = null
                }
            }
    ) {
        val unit = this.density
        drawings.forEach { drawing ->
            val paint = scope.color(drawing.color)
            when (drawing) {
                is VisualDrawing.Shape -> {
                    val path =
                        Path().apply {
                            drawing.points.forEachIndexed { at, (x, y) -> if (at == 0) moveTo(x * unit, y * unit) else lineTo(x * unit, y * unit) }
                            if (drawing.closed) close()
                        }
                    val stroke = drawing.stroke
                    if (stroke == null) drawPath(path, paint)
                    else
                        drawPath(
                            path,
                            paint,
                            style =
                                Stroke(
                                    stroke * unit,
                                    pathEffect = drawing.dash?.let { PathEffect.dashPathEffect(floatArrayOf(it * unit, it * unit)) },
                                ),
                        )
                }
                is VisualDrawing.Label -> {
                    // The script placed its words by their size, so they don't follow the phone's text size.
                    val words =
                        measurer.measure(
                            drawing.text,
                            TextStyle(
                                color = paint,
                                fontSize = drawing.style.size.dp.toSp(),
                                fontWeight = FontWeight(drawing.style.weight),
                                fontFamily = if (drawing.style.mono) FontFamily.Monospace else null,
                            ),
                            maxLines = 1,
                        )
                    fun shift(align: VisualAlign, size: Int) =
                        when (align) {
                            VisualAlign.Start -> 0f
                            VisualAlign.Center -> size / 2f
                            VisualAlign.End -> size.toFloat()
                        }
                    drawText(
                        words,
                        topLeft =
                            Offset(
                                drawing.x * unit - shift(drawing.align, words.size.width),
                                drawing.y * unit - shift(drawing.baseline, words.size.height),
                            ),
                    )
                }
            }
        }
    }
}
