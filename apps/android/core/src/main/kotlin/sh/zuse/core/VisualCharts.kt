package sh.zuse.core

import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.hypot
import kotlin.math.log10
import kotlin.math.pow
import kotlin.math.round
import kotlinx.serialization.json.*

/** A chart in an agent's visual, laid out as `plan_chart` in crates/ui/src/visuals.rs does. */
data class VisualChart(
    val kind: Kind,
    val height: Float,
    val labels: List<String>,
    val series: List<Series>,
    val stacked: Boolean,
    val horizontal: Boolean,
    val min: Double?,
    val max: Double?,
    val format: VisualFormat,
    val xFormat: VisualFormat,
    val legend: Boolean,
) {
    enum class Kind {
        Bar,
        Line,
        Area,
        Scatter,
    }

    data class Series(val name: String, val color: VisualColor, val values: List<Double?>, val points: List<Pair<Double, Double>>)

    data class Rect(val x: Float, val y: Float, val width: Float, val height: Float)

    sealed interface Mark {
        val color: VisualColor

        data class Bar(val rect: Rect, val radius: Float, override val color: VisualColor) : Mark

        data class Dot(val x: Float, val y: Float, val radius: Float, override val color: VisualColor, val series: Int, val index: Int) : Mark

        data class Line(val points: List<Pair<Float, Float>>, override val color: VisualColor) : Mark

        data class Area(val points: List<Pair<Float, Float>>, override val color: VisualColor) : Mark
    }

    /** [align] is where [x] falls along the words; [middle] centers them on [y] instead of hanging from it. */
    data class Label(val text: String, val x: Float, val y: Float, val align: VisualAlign, val middle: Boolean)

    data class Plan(
        val plot: Rect,
        /** x1, y1, x2, y2 of each gridline. */
        val grid: List<List<Float>>,
        val labels: List<Label>,
        val marks: List<Mark>,
        val low: Double,
        val high: Double,
        val count: Int,
    )

    val count: Int
        get() = maxOf(1, labels.size, series.maxOfOrNull { it.values.size } ?: 0)

    val showsLegend: Boolean
        get() = legend && series.size > 1 && series.any { it.name.isNotEmpty() }

    /** What a screen reader says for it. */
    fun summary(plan: Plan): String {
        val names = series.mapIndexed { index, it -> it.name.ifEmpty { "series ${index + 1}" } }.joinToString(", ")
        return "$kind chart of $names, values from ${format.format(plan.low)} to ${format.format(plan.high)}"
    }

    /** Lays the chart out in [width] by its height. [measure] is a label's width, [line] its height. */
    fun plan(width: Float, line: Float = LINE, measure: (String) -> Float): Plan {
        val scatter = kind == Kind.Scatter
        val sideways = kind == Kind.Bar && horizontal
        val (rawLow, rawHigh) = range()
        val (low, high, ticks) = domain(rawLow, rawHigh, zero = !scatter)
        val across = series.flatMap { it.points }.map { it.first }
        val (xLow, xHigh, xTicks) =
            if (scatter) domain(across.minOrNull() ?: Double.NaN, across.maxOrNull() ?: Double.NaN, zero = false)
            else Triple(0.0, 1.0, emptyList())
        val widest = labels.maxOfOrNull(measure) ?: 0f
        val left = (if (sideways) minOf(widest, width * .35f) else ticks.maxOfOrNull { measure(format.format(it)) } ?: 0f) + GAP
        val right = if (sideways || scatter) 12f else 4f
        val plot = Rect(left, line / 2, maxOf(0f, width - left - right), maxOf(0f, height - line * 1.5f - GAP / 2))
        val grid = ArrayList<List<Float>>()
        val words = ArrayList<Label>()
        val marks = ArrayList<Mark>()
        val plan = Plan(plot, grid, words, marks, low, high, count)
        if (plot.width <= 4 || plot.height <= 4) return plan
        val under = plot.y + plot.height + GAP / 2
        fun y(value: Double) = plot.y + plot.height * (1 - ((value - low) / (high - low)).toFloat())
        fun x(value: Double) = plot.x + plot.width * ((value - low) / (high - low)).toFloat()
        for (tick in ticks) {
            val text = format.format(tick)
            if (sideways) {
                grid += listOf(x(tick), plot.y, x(tick), plot.y + plot.height)
                words += Label(text, x(tick), under, VisualAlign.Center, middle = false)
            } else {
                grid += listOf(plot.x, y(tick), plot.x + plot.width, y(tick))
                words += Label(text, plot.x - GAP, y(tick), VisualAlign.End, middle = true)
            }
        }
        // Labels that would touch are thinned out.
        val stride = if (sideways || scatter) 1 else maxOf(1, ceil((widest + 12) / maxOf(1f, plot.width / count)).toInt())
        when (kind) {
            Kind.Bar -> bars(plot, sideways, low, high, ::x, ::y, stride, under, words, marks)
            Kind.Scatter -> {
                fun along(value: Double) = plot.x + plot.width * ((value - xLow) / (xHigh - xLow)).toFloat()
                for (tick in xTicks) {
                    grid += listOf(along(tick), plot.y, along(tick), plot.y + plot.height)
                    words += Label(xFormat.format(tick), along(tick), under, VisualAlign.Center, middle = false)
                }
                series.forEachIndexed { index, one ->
                    one.points.forEachIndexed { at, (px, py) -> marks += Mark.Dot(along(px), y(py), 3.5f, one.color, index, at) }
                }
            }
            else -> {
                val base = y(0.0.coerceIn(low, high))
                series.forEachIndexed { index, one ->
                    val run = ArrayList<Pair<Float, Float>>()
                    var first = 0
                    // A missing value breaks the line.
                    fun close() {
                        if (kind == Kind.Area && run.size > 1)
                            marks += Mark.Area(run + (run.last().first to base) + (run.first().first to base), one.color)
                        if (run.size == 1) marks += Mark.Dot(run[0].first, run[0].second, 2.5f, one.color, index, first)
                        else if (run.isNotEmpty()) marks += Mark.Line(run.toList(), one.color)
                        run.clear()
                    }
                    one.values.forEachIndexed { at, value ->
                        if (value == null) close()
                        else {
                            if (run.isEmpty()) first = at
                            run += along(plot, at) to y(value)
                        }
                    }
                    close()
                }
                labels.take(count).forEachIndexed { index, text ->
                    val align =
                        if (count > 1 && index == 0) VisualAlign.Start
                        else if (count > 1 && index == count - 1) VisualAlign.End
                        else VisualAlign.Center
                    if (index % stride == 0) words += Label(text, along(plot, index), under, align, middle = false)
                }
            }
        }
        return plan
    }

    private fun bars(
        plot: Rect,
        sideways: Boolean,
        low: Double,
        high: Double,
        x: (Double) -> Float,
        y: (Double) -> Float,
        stride: Int,
        under: Float,
        words: MutableList<Label>,
        marks: MutableList<Mark>,
    ) {
        val band = (if (sideways) plot.height else plot.width) / count
        val groups = if (stacked) 1 else maxOf(1, series.size)
        val inner = band * .72f
        val bar = maxOf(1f, inner / groups)
        val gap = if (groups > 1) 1f else 0f
        for (at in 0 until count) {
            val start = band * at + (band - inner) / 2
            var above = 0.0
            var below = 0.0
            series.forEachIndexed { index, one ->
                val value = one.values.getOrNull(at) ?: return@forEachIndexed
                val from: Double
                val to: Double
                if (!stacked) {
                    from = 0.0.coerceIn(low, high)
                    to = value
                } else if (value >= 0) {
                    from = above
                    above += value
                    to = above
                } else {
                    from = below
                    below += value
                    to = below
                }
                val offset = start + if (stacked) 0f else bar * index
                val (a, b) = if (sideways) x(from) to x(to) else y(from) to y(to)
                val thick = maxOf(1f, bar - gap)
                val rect =
                    if (sideways) Rect(minOf(a, b), plot.y + offset, abs(b - a), thick)
                    else Rect(plot.x + offset, minOf(a, b), thick, abs(b - a))
                marks += Mark.Bar(rect, if (stacked) 0f else 2f, one.color)
            }
        }
        labels.take(count).forEachIndexed { index, text ->
            val center = band * (index + .5f)
            if (sideways) words += Label(text, plot.x - GAP, plot.y + center, VisualAlign.End, middle = true)
            else if (index % stride == 0) words += Label(text, plot.x + center, under, VisualAlign.Center, middle = false)
        }
    }

    /** Where a line's sample stands across the plot. */
    fun along(plot: Rect, index: Int): Float =
        if (count <= 1) plot.x + plot.width / 2 else plot.x + plot.width * index / (count - 1)

    /** The label under a finger: the band of a bar, the nearest sample of a line. */
    fun index(plan: Plan, x: Float, y: Float): Int? {
        if (kind == Kind.Scatter || plan.plot.width <= 0) return null
        val along =
            if (kind == Kind.Bar && horizontal) (y - plan.plot.y) / plan.plot.height else (x - plan.plot.x) / plan.plot.width
        val index = if (kind == Kind.Bar || count <= 1) floor(along * count).toInt() else round(along * (count - 1)).toInt()
        return index.coerceIn(0, count - 1)
    }

    /** The scatter point nearest a finger, within reach of it. */
    fun nearest(plan: Plan, x: Float, y: Float): Mark.Dot? =
        plan.marks.filterIsInstance<Mark.Dot>().minByOrNull { hypot(it.x - x, it.y - y) }?.takeIf { hypot(it.x - x, it.y - y) < 32 }

    private fun range(): Pair<Double, Double> {
        val values =
            when {
                kind == Kind.Scatter -> series.flatMap { it.points }.map { it.second }
                stacked ->
                    (0 until count).flatMap { at ->
                        val column = series.mapNotNull { it.values.getOrNull(at) }
                        listOf(column.filter { it < 0 }.sum(), column.filter { it >= 0 }.sum())
                    }
                else -> series.flatMap { it.values.filterNotNull() }
            }
        return (min ?: values.minOrNull() ?: Double.NaN) to (max ?: values.maxOrNull() ?: Double.NaN)
    }

    companion object {
        const val GAP = 8f
        const val LINE = 16f

        fun parse(value: JsonElement): VisualChart? {
            val kind = Kind.entries.firstOrNull { it.name == value.text("kind") } ?: return null
            return VisualChart(
                kind,
                (value.number("height") ?: 200.0).toFloat().coerceIn(40f, 720f),
                value.array("x").map { (it as? JsonPrimitive)?.contentOrNull.orEmpty() },
                value.array("series").mapIndexed { index, one ->
                    Series(
                        one.text("name").orEmpty(),
                        VisualColor.parse(one.field("color")) ?: VisualColor.chart(index),
                        one.array("values").map { finite(it) },
                        one.array("points").mapNotNull { point ->
                            val x = (point as? JsonArray)?.getOrNull(0)?.let(::finite)
                            val y = (point as? JsonArray)?.getOrNull(1)?.let(::finite)
                            if (x != null && y != null) x to y else null
                        },
                    )
                },
                value.flag("stacked"),
                value.flag("horizontal"),
                value.number("y_min"),
                value.number("y_max"),
                VisualFormat.parse(value.field("format")),
                VisualFormat.parse(value.field("x_format")),
                value.field("legend") != JsonPrimitive(false),
            )
        }

        private fun finite(value: JsonElement): Double? = (value as? JsonPrimitive)?.doubleOrNull?.takeIf(Double::isFinite)

        /** Round values between [low] and [high], about [count] of them. */
        fun ticks(low: Double, high: Double, count: Int = 4): List<Double> {
            if (!low.isFinite() || !high.isFinite() || high <= low) return if (low.isFinite()) listOf(low) else emptyList()
            val step = step(low, high, count)
            val digits = 10.0.pow(maxOf(0.0, -floor(log10(step))))
            val ticks = ArrayList<Double>()
            var at = ceil(low / step) * step
            while (at <= high + step * 1e-9 && ticks.size < 100) {
                ticks += round(round(at / step) * step * digits) / digits + 0.0
                at += step
            }
            return ticks
        }

        private fun step(low: Double, high: Double, count: Int): Double {
            val raw = (high - low) / count
            val magnitude = 10.0.pow(floor(log10(raw)))
            val scale = raw / magnitude
            return magnitude * if (scale < 1.5) 1 else if (scale < 3) 2 else if (scale < 7) 5 else 10
        }

        /** The axis for values from [from] to [to]: its ends on round values, and the values between. */
        private fun domain(from: Double, to: Double, zero: Boolean): Triple<Double, Double, List<Double>> {
            if (!from.isFinite() || !to.isFinite()) return Triple(0.0, 1.0, listOf(0.0, 1.0))
            var low = minOf(from, to)
            var high = maxOf(from, to)
            if (zero) {
                low = minOf(low, 0.0)
                high = maxOf(high, 0.0)
            }
            if (high - low < 1e-12) high = low + maxOf(abs(low), 1.0)
            val step = step(low, high, 4)
            low = floor(low / step + 1e-9) * step
            high = ceil(high / step - 1e-9) * step
            return Triple(low, high, ticks(low, high))
        }
    }
}
