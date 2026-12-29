package sh.zuse.core

import java.math.BigDecimal
import java.math.RoundingMode
import kotlin.math.abs
import kotlinx.serialization.json.*

/**
 * An agent's visual as its computer renders it (`zuse_visual::Node`): a tree of plain elements the
 * phone draws with its own controls. [path] finds a node again in the next tree.
 */
data class VisualNode(
    val kind: VisualKind,
    val path: String,
    /** A width the script chose, inside a row. */
    val width: Float? = null,
    /** Takes the row's spare width. */
    val grows: Boolean = false,
) {
    val children: List<VisualNode>
        get() =
            when (kind) {
                is VisualKind.Stack -> kind.children
                is VisualKind.Grid -> kind.children
                is VisualKind.Table -> kind.rows.flatten()
                else -> emptyList()
            }

    /** Fills a row's spare width: asked to, or has no width of its own. */
    val fluid: Boolean
        get() =
            width == null &&
                (grows ||
                    kind is VisualKind.Slider ||
                    kind is VisualKind.Chart ||
                    kind is VisualKind.Canvas ||
                    kind is VisualKind.Table ||
                    kind is VisualKind.Image ||
                    kind is VisualKind.Unsupported ||
                    kind is VisualKind.Rule)

    /** The narrowest this still reads at, beside what its words need. A row or grid with less breaks up. */
    val least: Float
        get() =
            width
                ?: when (kind) {
                    is VisualKind.Chart,
                    is VisualKind.Canvas,
                    is VisualKind.Unsupported -> 150f
                    is VisualKind.Slider -> 120f
                    is VisualKind.Image -> 96f
                    is VisualKind.Table -> kind.width * 56f
                    is VisualKind.Stack,
                    is VisualKind.Grid -> children.maxOfOrNull { it.least } ?: 0f
                    else -> 0f
                }

    fun at(path: String): VisualNode? =
        if (path == this.path) this else children.firstOrNull { path == it.path || path.startsWith(it.path + "/") }?.at(path)

    fun any(test: (VisualNode) -> Boolean): Boolean = test(this) || children.any { it.any(test) }

    /** The handler [argument] goes to, when this node takes such an argument. */
    fun handler(argument: VisualArgument): Int? =
        when (kind) {
            is VisualKind.Button -> kind.onClick.takeIf { argument == VisualArgument.None }
            is VisualKind.Stack -> kind.onClick.takeIf { argument == VisualArgument.None }
            is VisualKind.Tabs -> kind.onChange.takeIf { argument is VisualArgument.Text && argument.value in kind.options }
            is VisualKind.Toggle -> kind.onChange.takeIf { argument is VisualArgument.Bool }
            is VisualKind.Slider -> kind.onChange.takeIf { argument is VisualArgument.Number && argument.value in kind.min..kind.max }
            is VisualKind.Canvas -> kind.onClick.takeIf { argument is VisualArgument.Point }
            else -> null
        }

    companion object {
        /** Reads a tree as a computer sends it. Null when it isn't one. */
        fun parse(value: JsonElement, path: String = "", depth: Int = 0): VisualNode? {
            if (value !is JsonObject || depth > 48) return null
            val tag = value.field("kind")
            val (name, body) =
                when (tag) {
                    is JsonPrimitive -> tag.content to JsonNull
                    is JsonObject -> tag.entries.firstOrNull()?.toPair() ?: return null
                    else -> return null
                }
            return VisualNode(
                kind(name, body, path, depth),
                path,
                value.number("width")?.toFloat()?.coerceIn(0f, 4096f),
                value.flag("grow"),
            )
        }

        private fun nodes(list: List<JsonElement>, path: String, depth: Int) =
            list.mapIndexed { index, child -> parse(child, "$path/$index", depth + 1) ?: VisualNode(VisualKind.Space(0f), "$path/$index") }

        private fun kind(name: String, body: JsonElement, path: String, depth: Int): VisualKind =
            when (name) {
                "Stack" ->
                    VisualKind.Stack(
                        body.text("axis") == "Horizontal",
                        body.size("gap", 8f),
                        VisualAlign.of(body.text("align")),
                        body.text("justify") ?: "Start",
                        body.flag("wrap"),
                        body.handler("on_click"),
                        nodes(body.array("children"), path, depth),
                    )
                "Grid" ->
                    VisualKind.Grid(
                        (body.number("columns") ?: 1.0).toInt().coerceIn(1, 12),
                        body.size("gap", 8f),
                        nodes(body.array("children"), path, depth),
                    )
                "Text" -> {
                    val style = VisualTextStyle.of(body)
                    VisualKind.Text(
                        body.array("spans").map { span ->
                            VisualSpan(
                                span.text("text").orEmpty(),
                                style.copy(
                                    weight = VisualTextStyle.weight(span.text("weight")) ?: style.weight,
                                    color = VisualColor.parse(span.field("color")) ?: style.color,
                                    mono = style.mono || span.flag("mono"),
                                    italic = style.italic || span.flag("italic"),
                                ),
                            )
                        },
                        style,
                        VisualAlign.of(body.text("align")),
                        body.flag("truncate"),
                    )
                }
                "Rule" -> VisualKind.Rule
                "Space" -> VisualKind.Space((body as? JsonPrimitive)?.doubleOrNull?.toFloat()?.coerceIn(0f, 720f) ?: 8f)
                "Stat" ->
                    VisualKind.Stat(
                        body.text("value").orEmpty(),
                        body.text("label").orEmpty(),
                        body.text("delta")?.ifEmpty { null },
                        VisualColor.parse(body.field("tone")),
                    )
                "Table" ->
                    VisualKind.Table(
                        body.array("columns").map {
                            VisualColumn(it.text("label").orEmpty(), VisualAlign.of(it.text("align")), it.number("width")?.toFloat()?.coerceIn(0f, 4096f))
                        },
                        body.array("rows").mapIndexed { index, row -> nodes((row as? JsonArray).orEmpty(), "$path/$index", depth) },
                    )
                "Chart" -> VisualChart.parse(body)?.let(VisualKind::Chart) ?: VisualKind.Unsupported(name)
                "Canvas" ->
                    VisualKind.Canvas(
                        (body.number("height") ?: 200.0).toFloat().coerceIn(40f, 720f),
                        body.handler("draw") ?: 0,
                        body.flag("animate"),
                        body.handler("on_click"),
                    )
                "Button" -> VisualKind.Button(body.text("label") ?: "Button", body.handler("on_click"), body.flag("primary"))
                "Tabs" ->
                    VisualKind.Tabs(
                        body.array("options").mapNotNull { (it as? JsonPrimitive)?.contentOrNull },
                        body.text("value").orEmpty(),
                        body.handler("on_change"),
                    )
                "Toggle" -> VisualKind.Toggle(body.text("label").orEmpty(), body.flag("value"), body.handler("on_change"))
                "Slider" -> {
                    val min = body.number("min") ?: 0.0
                    val max = maxOf(min, body.number("max") ?: 1.0)
                    VisualKind.Slider(
                        body.text("label").orEmpty(),
                        (body.number("value") ?: min).coerceIn(min, max),
                        min,
                        max,
                        (body.number("step") ?: 0.0).coerceAtLeast(0.0),
                        VisualFormat.parse(body.field("format")),
                        body.handler("on_change"),
                    )
                }
                "Link" -> VisualKind.Link(body.text("label") ?: "Open link", body.text("url")?.takeIf { it.startsWith("https://") || it.startsWith("http://") })
                "Image" -> VisualKind.Image(body.text("asset").orEmpty(), body.text("alt")?.ifBlank { null }, (body.number("height") ?: 720.0).toFloat().coerceIn(1f, 720f))
                else -> VisualKind.Unsupported(name)
            }
    }
}

sealed interface VisualKind {
    data class Stack(
        val horizontal: Boolean,
        val gap: Float,
        val align: VisualAlign,
        /** Start, Center, End or Between. */
        val justify: String,
        val wraps: Boolean,
        val onClick: Int?,
        val children: List<VisualNode>,
    ) : VisualKind

    data class Grid(val columns: Int, val gap: Float, val children: List<VisualNode>) : VisualKind

    data class Text(val spans: List<VisualSpan>, val style: VisualTextStyle, val align: VisualAlign, val truncates: Boolean) : VisualKind

    data object Rule : VisualKind

    data class Space(val size: Float) : VisualKind

    data class Stat(val value: String, val label: String, val delta: String?, val tone: VisualColor?) : VisualKind

    data class Table(val columns: List<VisualColumn>, val rows: List<List<VisualNode>>) : VisualKind {
        val width: Int
            get() = maxOf(columns.size, rows.maxOfOrNull { it.size } ?: 0)
    }

    data class Chart(val chart: VisualChart) : VisualKind

    data class Canvas(val height: Float, val draw: Int, val animates: Boolean, val onClick: Int?) : VisualKind

    data class Button(val label: String, val onClick: Int?, val primary: Boolean) : VisualKind

    data class Tabs(val options: List<String>, val value: String, val onChange: Int?) : VisualKind

    data class Toggle(val label: String, val value: Boolean, val onChange: Int?) : VisualKind

    data class Slider(
        val label: String,
        val value: Double,
        val min: Double,
        val max: Double,
        val step: Double,
        val format: VisualFormat,
        val onChange: Int?,
    ) : VisualKind {
        /** The nearest value the slider stops at. */
        fun snapped(to: Double): Double {
            val value = to.coerceIn(min, max)
            return if (step > 0) (min + Math.round((value - min) / step) * step).coerceAtMost(max) else value
        }

        /** The same control, whatever it is set to. */
        fun matches(other: Slider) = label == other.label && min == other.min && max == other.max && step == other.step
    }

    data class Link(val label: String, val url: String?) : VisualKind

    data class Image(val asset: String, val alt: String?, val height: Float) : VisualKind

    /** 3D scenes, shaders, and elements newer than this app. */
    data class Unsupported(val name: String) : VisualKind
}

data class VisualColumn(val label: String, val align: VisualAlign, val width: Float?)

enum class VisualAlign {
    Start,
    Center,
    End;

    companion object {
        fun of(name: String?) = entries.firstOrNull { it.name == name } ?: Start
    }
}

data class VisualSpan(val text: String, val style: VisualTextStyle)

data class VisualTextStyle(
    val size: Float = 14f,
    val line: Float = 22f,
    val weight: Int = 400,
    val color: VisualColor? = null,
    val mono: Boolean = false,
    val italic: Boolean = false,
) {
    companion object {
        /** The transcript's type scale, a step up from desktop's: these are read at arm's length. */
        fun size(name: String?): Pair<Float, Float> =
            when (name) {
                "Xs" -> 12f to 16f
                "Sm" -> 13f to 18f
                "Lg" -> 16f to 23f
                "Xl" -> 18f to 25f
                "Xxl" -> 21f to 28f
                else -> 15f to 22f
            }

        fun weight(name: String?): Int? =
            when (name) {
                "Regular" -> 400
                "Medium" -> 500
                "Semibold" -> 600
                "Bold" -> 700
                else -> null
            }

        fun of(value: JsonElement): VisualTextStyle {
            val (size, line) = size(value.text("size"))
            return VisualTextStyle(
                size,
                line,
                weight(value.text("weight")) ?: 400,
                VisualColor.parse(value.field("color")),
                value.flag("mono"),
                value.flag("italic"),
            )
        }
    }
}

/** A theme color by name (`Text`, `Accent`, …), one of the chart colors, or a plain RGB value. */
data class VisualToken(val name: String, val index: Int = 0)

data class VisualColor(val token: VisualToken, val mix: VisualToken? = null, val amount: Float = 0f, val alpha: Float = 1f) {
    /** The color to paint, from what each token is in the current theme (opaque ARGB). */
    fun argb(theme: (VisualToken) -> Int): Int {
        val base = theme(token)
        val other = mix?.let(theme) ?: base
        fun channel(shift: Int): Int {
            val from = base ushr shift and 0xFF
            return Math.round(from + ((other ushr shift and 0xFF) - from) * amount)
        }
        return (Math.round(alpha * 255) shl 24) or (channel(16) shl 16) or (channel(8) shl 8) or channel(0)
    }

    companion object {
        fun chart(index: Int) = VisualColor(VisualToken("Chart", index))

        fun parse(value: JsonElement): VisualColor? {
            val token = token(value.field("token")) ?: return null
            val mix = value.field("mix") as? JsonArray
            return VisualColor(
                token,
                mix?.getOrNull(0)?.let(::token),
                (mix?.getOrNull(1) as? JsonPrimitive)?.floatOrNull?.coerceIn(0f, 1f) ?: 0f,
                value.number("alpha")?.toFloat()?.coerceIn(0f, 1f) ?: 1f,
            )
        }

        private fun token(value: JsonElement): VisualToken? =
            when (value) {
                is JsonPrimitive -> value.contentOrNull?.let { VisualToken(it) }
                is JsonObject -> value.entries.firstOrNull()?.let { (name, index) -> VisualToken(name, (index as? JsonPrimitive)?.intOrNull ?: 0) }
                else -> null
            }
    }
}

/** How a chart or slider writes a number, as `zuse_visual::NumberFormat` does. */
data class VisualFormat(val prefix: String = "", val unit: String = "", val decimals: Int? = null) {
    fun format(value: Double): String {
        if (!value.isFinite()) return "–"
        val magnitude = abs(value)
        val places =
            decimals ?: if (magnitude == 0.0 || magnitude >= 100 || value % 1.0 == 0.0) 0 else if (magnitude >= 10) 1 else 2
        val text = BigDecimal(value).setScale(places, RoundingMode.HALF_EVEN).toPlainString()
        val sign = if (text.startsWith("-")) "-" else ""
        val digits = text.removePrefix("-")
        val whole = digits.substringBefore('.')
        val grouped = whole.reversed().chunked(3).joinToString(",").reversed()
        val space = if (unit.isEmpty() || unit.startsWith("%")) "" else " "
        return sign + prefix + grouped + digits.substring(whole.length) + space + unit
    }

    companion object {
        fun parse(value: JsonElement) =
            VisualFormat(value.text("prefix").orEmpty(), value.text("unit").orEmpty(), value.number("decimals")?.toInt()?.coerceIn(0, 6))
    }
}

/** What a control was set to, as the computer takes it. */
sealed interface VisualArgument {
    data object None : VisualArgument

    data class Text(val value: String) : VisualArgument

    data class Bool(val value: Boolean) : VisualArgument

    data class Number(val value: Double) : VisualArgument

    data class Point(val x: Float, val y: Float) : VisualArgument

    fun json(): JsonObject =
        when (this) {
            None -> obj("kind" to "none".json())
            is Text -> obj("kind" to "text".json(), "value" to value.json())
            is Bool -> obj("kind" to "bool".json(), "value" to value.json())
            is Number -> obj("kind" to "number".json(), "value" to value.json())
            is Point -> obj("kind" to "point".json(), "value" to JsonArray(listOf(x.json(), y.json())))
        }
}

/** One thing a canvas draws, in its own points from the top left. */
sealed interface VisualDrawing {
    val color: VisualColor

    data class Shape(
        val points: List<Pair<Float, Float>>,
        override val color: VisualColor,
        val closed: Boolean,
        /** Null when it is filled. */
        val stroke: Float?,
        val dash: Float?,
    ) : VisualDrawing

    data class Label(
        val x: Float,
        val y: Float,
        val text: String,
        val style: VisualTextStyle,
        override val color: VisualColor,
        val align: VisualAlign,
        val baseline: VisualAlign,
    ) : VisualDrawing

    companion object {
        fun parse(value: JsonElement): VisualDrawing? {
            val (name, body) = (value as? JsonObject)?.entries?.firstOrNull() ?: return null
            val color = VisualColor.parse(body.field("color")) ?: VisualColor(VisualToken("Text"))
            if (name == "Text")
                return Label(
                    body.number("x")?.toFloat() ?: 0f,
                    body.number("y")?.toFloat() ?: 0f,
                    body.text("text").orEmpty(),
                    // A drawing places its text by desktop's sizes.
                    VisualTextStyle.of(body).let { it.copy(size = desktopSize(body.text("size"))) },
                    color,
                    VisualAlign.of(body.text("align")),
                    VisualAlign.of(body.text("baseline")),
                )
            val points =
                body.array("points").mapNotNull { point ->
                    val x = ((point as? JsonArray)?.getOrNull(0) as? JsonPrimitive)?.floatOrNull
                    val y = ((point as? JsonArray)?.getOrNull(1) as? JsonPrimitive)?.floatOrNull
                    if (x != null && y != null && x.isFinite() && y.isFinite()) x to y else null
                }
            if (points.isEmpty()) return null
            return when (name) {
                "Fill" -> Shape(points, color, true, null, null)
                "Stroke" ->
                    Shape(points, color, body.flag("closed"), body.number("width")?.toFloat() ?: 1f, body.number("dash")?.toFloat()?.takeIf { it > 0 })
                else -> null
            }
        }

        private fun desktopSize(name: String?) =
            when (name) {
                "Xs" -> 11f
                "Sm" -> 12f
                "Lg" -> 15f
                "Xl" -> 16f
                "Xxl" -> 19f
                else -> 14f
            }
    }
}

/** Where a visual's files are on its computer: beside its script, which the message names. */
object VisualFiles {
    fun asset(script: String, name: String): String? {
        val stem = script.removeSuffix("-visual.luau")
        val plain = name.isNotEmpty() && name.length <= 64 && !name.startsWith(".") && name.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it in ".-_" }
        return if (stem != script && plain) "$stem-asset-$name" else null
    }
}

/** A row's children on the lines they fit on. */
object VisualRows {
    /** One child: the width it would like, the least it reads at, and whether it takes spare width. */
    data class Child(val ideal: Int, val least: Int, val fluid: Boolean, val fixed: Boolean = false)

    /** The width of each child, line by line. A row keeps one line unless it [wraps] or can't. */
    fun lines(children: List<Child>, available: Int, gap: Int, wraps: Boolean): List<List<Int>> {
        if (children.isEmpty()) return emptyList()
        val fits = children.sumOf { minOf(it.least, available) } + gap * (children.size - 1) <= available
        if (!wraps && fits) return listOf(line(children, available, gap))
        val lines = ArrayList<List<Int>>()
        var at = ArrayList<Child>()
        var used = 0
        for (child in children) {
            // What takes spare width starts from its least, so several still share a line.
            val want = minOf(available, if (child.fluid) maxOf(child.least, 1) else maxOf(child.least, minOf(child.ideal, available)))
            if (at.isNotEmpty() && used + gap + want > available) {
                lines += line(at, available, gap)
                at = ArrayList()
                used = 0
            }
            used += want + if (at.isEmpty()) 0 else gap
            at += child
        }
        lines += line(at, available, gap)
        return lines
    }

    private fun line(children: List<Child>, available: Int, gap: Int): List<Int> {
        val room = maxOf(0, available - gap * (children.size - 1))
        val fluid = children.filter { it.fluid }
        val fixed = children.filter { it.fixed }.sumOf { minOf(it.ideal, room) }
        val solid = children.filter { !it.fluid && !it.fixed }
        val shared = maxOf(0, room - fixed - fluid.sumOf { minOf(it.least, room) })
        val widths = VisualWidths.share(shared, solid.map { it.ideal }).iterator()
        val taken = solid.zip(VisualWidths.share(shared, solid.map { it.ideal })).sumOf { it.second }
        var spare = maxOf(0, room - fixed - taken)
        var left = fluid.size
        return children.map { child ->
            when {
                child.fixed -> minOf(child.ideal, room)
                !child.fluid -> widths.next()
                else -> (spare / left).also { spare -= it; left -= 1 }
            }
        }
    }

    /** How many of a grid's [columns] fit when each needs [least]. */
    fun columns(columns: Int, least: Int, available: Int, gap: Int): Int =
        (columns downTo 2).firstOrNull { (available - gap * (it - 1)) / it >= least } ?: 1
}

/** Splits a row's width between columns: small ones keep their size and large ones share the rest. */
object VisualWidths {
    fun share(available: Int, ideals: List<Int>): List<Int> {
        if (ideals.sum() <= available) return ideals
        val widths = IntArray(ideals.size)
        var room = available.coerceAtLeast(0)
        var left = ideals.size
        for (index in ideals.indices.sortedBy { ideals[it] }) {
            widths[index] = minOf(ideals[index], room / left)
            room -= widths[index]
            left -= 1
        }
        return widths.toList()
    }
}

internal fun JsonElement.number(key: String): Double? = (field(key) as? JsonPrimitive)?.doubleOrNull?.takeIf(Double::isFinite)

private fun JsonElement.handler(key: String): Int? = (field(key) as? JsonPrimitive)?.intOrNull

private fun JsonElement.size(key: String, fallback: Float) = (number(key)?.toFloat() ?: fallback).coerceIn(0f, 512f)
