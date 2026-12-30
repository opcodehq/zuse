package sh.zuse.android

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.Typeface
import android.text.Layout
import android.text.StaticLayout
import android.text.TextPaint
import android.text.TextUtils
import androidx.annotation.DrawableRes
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.roundToInt
import kotlin.math.sin

/**
 * How much of a tile is filled: solid up to [done], dotted for what is being done now. An [endless]
 * one has dots all along, for work nobody can say the length of.
 */
internal class Fill
private constructor(val color: Int, val done: Float, val next: Float, val endless: Boolean) {
    constructor(
        color: Int,
        done: Float,
        next: Float = 0f,
    ) : this(color, done.coerceIn(0f, 1f), next.coerceIn(0f, 1 - done.coerceIn(0f, 1f)), false)

    /** How likely a dot is at [place] of the whole, for one that takes [size] of it. */
    fun density(place: Float, size: Float): Float {
        if (endless) {
            val wave = max(0f, sin(place * 15))
            return .12f + .62f * wave * wave * (.5f + .5f * place)
        }
        // A dot the full part ends in is drawn too, so there is no gap.
        return if (place + size / 2 <= done || place >= done + next) 0f
        else .92f - .8f * max(0f, place - done) / next
    }

    companion object {
        fun endless(color: Int) = Fill(color, 0f, 1f, true)
    }
}

/**
 * Draws Zuse's widgets, the same as on an iPhone: a near-black card in light and dark, tiles on it,
 * and color only for work. The Home Screen can't run code of ours, so it gets pictures. Every
 * measure is in dp.
 */
internal class WidgetSheet(private val context: Context, private val canvas: Canvas) {
    private val scale = scale(context)
    private val shape = Paint(Paint.ANTI_ALIAS_FLAG)
    private val dots = Paint().also { it.isAntiAlias = false }
    /** Where the tile being drawn has text; dots stay away from it. */
    private var texts: MutableList<RectF>? = null

    enum class Align { Left, Right }

    /** One line at [baseline], cut where it gets wider than [most]. */
    fun text(
        text: String,
        x: Float,
        baseline: Float,
        size: Float,
        color: Int,
        weight: Int = 600,
        align: Align = Align.Left,
        most: Float = Float.MAX_VALUE,
        tight: Boolean = false,
    ): RectF {
        val paint = paint(size, color, weight, tight)
        val shown = TextUtils.ellipsize(text, paint, most, TextUtils.TruncateAt.END).toString()
        val width = paint.measureText(shown)
        val left = if (align == Align.Left) x else x - width
        canvas.drawText(shown, left, baseline, paint)
        return RectF(left, baseline - size * scale * .8f, left + width, baseline + size * scale * .22f)
            .also { texts?.add(it) }
    }

    /** At most [lines] lines from [top]. */
    fun paragraph(text: String, x: Float, top: Float, width: Float, lines: Int, size: Float, color: Int) {
        val layout =
            StaticLayout.Builder.obtain(text, 0, text.length, paint(size, color, 600, false), width.toInt())
                .setAlignment(Layout.Alignment.ALIGN_NORMAL)
                .setMaxLines(lines)
                .setEllipsize(TextUtils.TruncateAt.END)
                .setIncludePad(false)
                .build()
        canvas.save()
        canvas.translate(x, top)
        layout.draw(canvas)
        canvas.restore()
        texts?.add(RectF(x, top, x + width, top + layout.height))
    }

    fun width(text: String, size: Float, weight: Int = 600) = paint(size, 0, weight, false).measureText(text)

    private fun paint(size: Float, color: Int, weight: Int, tight: Boolean) =
        TextPaint(Paint.ANTI_ALIAS_FLAG or Paint.SUBPIXEL_TEXT_FLAG).also {
            it.textSize = size * scale
            it.color = color
            it.typeface = Typeface.create(Typeface.SANS_SERIF, weight, false)
            it.fontFeatureSettings = "tnum"
            it.letterSpacing = if (tight) -.05f else 0f
        }

    fun icon(@DrawableRes icon: Int, x: Float, y: Float, size: Float, color: Int) {
        val drawable = context.getDrawable(icon)?.mutate() ?: return
        drawable.setTint(color)
        drawable.setBounds(0, 0, 1000, 1000)
        canvas.save()
        canvas.translate(x, y)
        canvas.scale(size / 1000, size / 1000)
        drawable.draw(canvas)
        canvas.restore()
    }

    fun check(x: Float, y: Float, size: Float, color: Int) {
        shape.color = color
        shape.style = Paint.Style.STROKE
        shape.strokeWidth = size * .15f
        shape.strokeCap = Paint.Cap.ROUND
        shape.strokeJoin = Paint.Join.ROUND
        val path = Path()
        path.moveTo(x + size * .16f, y + size * .54f)
        path.lineTo(x + size * .4f, y + size * .78f)
        path.lineTo(x + size * .86f, y + size * .24f)
        canvas.drawPath(path, shape)
        shape.style = Paint.Style.FILL
    }

    /** A small square before a line: a step that is done, being done or still ahead. */
    fun mark(done: Boolean, now: Boolean, x: Float, y: Float) {
        val box = RectF(x, y, x + 15, y + 15)
        rounded(box, 2f) {
            when {
                done -> {
                    fill(box, CITRON)
                    check(x + 2.5f, y + 2.5f, 10f, INK)
                }
                now -> dots(box, Fill(CITRON, 0f, 1f), upwards = false)
                else -> fill(box, 0x33FBFBF4)
            }
        }
    }

    /**
     * A tile that fills up behind what [content] draws, [upwards] from its foot or from the left.
     * [content] is drawn light on the empty part and dark on the full one; dots that would run
     * through its text are left out.
     */
    fun tile(
        box: RectF,
        fill: Fill? = null,
        radius: Float = 16f,
        upwards: Boolean = false,
        content: (color: Int) -> Unit = {},
    ) =
        rounded(box, radius) {
            fill(box, TILE)
            val full = RectF(box)
            val dotted = RectF(box)
            if (fill == null) full.right = full.left
            else if (upwards) {
                full.top = box.bottom - box.height() * fill.done
                dotted.bottom = full.top
                dotted.top = full.top - box.height() * fill.next
            } else {
                full.right = box.left + box.width() * fill.done
                dotted.left = full.right
                dotted.right = full.right + box.width() * fill.next
            }
            if (fill != null) fill(full, fill.color)
            if (fill != null && fill.next > 0) {
                val found = mutableListOf<RectF>()
                texts = found
                canvas.save()
                canvas.clipRect(0f, 0f, 0f, 0f)
                content(TEXT)
                canvas.restore()
                texts = null
                if (found.none { RectF.intersects(it, dotted) }) dots(box, fill, upwards)
            }
            canvas.save()
            canvas.clipOutRect(full)
            content(TEXT)
            canvas.restore()
            if (!full.isEmpty) {
                canvas.save()
                canvas.clipRect(full)
                content(INK)
                canvas.restore()
            }
        }

    private fun rounded(box: RectF, radius: Float, draw: () -> Unit) {
        // A clip has hard edges; the layer's corners are cut out softly at the end.
        val layer = canvas.saveLayer(box, null)
        draw()
        val corners = Path()
        corners.fillType = Path.FillType.INVERSE_WINDING
        corners.addRoundRect(box, radius, radius, Path.Direction.CW)
        canvas.clipRect(box)
        canvas.drawPath(corners, ERASER)
        canvas.restoreToCount(layer)
    }

    private fun fill(box: RectF, color: Int) {
        shape.color = color
        canvas.drawRect(box, shape)
    }

    /** Squares of whole pixels: others would leave lines between them. */
    private fun dots(box: RectF, fill: Fill, upwards: Boolean) {
        dots.color = fill.color
        val density = context.resources.displayMetrics.density
        fun whole(place: Float) = (place * density).roundToInt() / density
        val dot = whole(DOT)
        val columns = ceil(box.width() / dot).toInt()
        val rows = ceil(box.height() / dot).toInt()
        val size = dot / if (upwards) box.height() else box.width()
        for (row in 0 until rows) for (column in 0 until columns) {
            val place = if (upwards) 1 - (row + .5f) * size else (column + .5f) * size
            if (fill.density(place, size) <= (PATTERN[row % 4 * 4 + column % 4] + .5f) / 16) continue
            val x = whole(box.left) + column * dot
            val y = whole(box.top) + row * dot
            canvas.drawRect(x, y, x + dot, y + dot, dots)
        }
    }

    companion object {
        const val TILE = 0xFF1C1C1A.toInt()
        const val TEXT = 0xFFFBFBF4.toInt()
        const val QUIET = 0xFF9B9B90.toInt()
        /** Text on a color. */
        const val INK = 0xFF141413.toInt()
        const val CITRON = 0xFFE6F451.toInt()
        const val ORANGE = 0xFFFF9F2E.toInt()
        const val RED = 0xFFFF7D6E.toInt()
        const val GREEN = 0xFF5FDC93.toInt()

        private const val DOT = 3f
        /** When a dot of a four by four square shows: the higher, the denser it has to be there. */
        private val PATTERN = intArrayOf(0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5)
        private val ERASER =
            Paint(Paint.ANTI_ALIAS_FLAG).also {
                it.xfermode = android.graphics.PorterDuffXfermode(android.graphics.PorterDuff.Mode.CLEAR)
            }

        /** Larger letters where the person asked for them, as far as the tiles have room. */
        fun scale(context: Context) = context.resources.configuration.fontScale.coerceIn(.85f, 1.2f)

        /** A picture of [width] by [height], at the density of this phone's screen. */
        fun picture(context: Context, width: Float, height: Float, draw: WidgetSheet.() -> Unit): Bitmap {
            val metrics = context.resources.displayMetrics
            val picture =
                Bitmap.createBitmap(
                    max(1, (width * metrics.density).roundToInt()),
                    // Rounded down, so that several below each other still fit.
                    max(1, (height * metrics.density).toInt()),
                    Bitmap.Config.ARGB_8888,
                )
            picture.density = metrics.densityDpi
            val canvas = Canvas(picture)
            canvas.scale(metrics.density, metrics.density)
            WidgetSheet(context, canvas).draw()
            return picture
        }
    }
}
