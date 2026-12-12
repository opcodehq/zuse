package sh.zuse.core

import kotlin.math.abs
import kotlin.math.floor
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.sqrt

/**
 * Zapper pixel mascots, ported from `crates/protocol/src/presentation/zapper_mascots.rs` so every
 * client draws the same face for the same saved avatar. Only still poses are drawn here.
 */
object ZapperMascots {
    data class Eye(val x: Double, val y: Double, val w: Double, val h: Double)

    data class Mascot(
        val id: String,
        val name: String,
        val a: Double,
        val b: Double,
        val n: Double,
        val taper: Double,
        val dy: Double,
        val eyes: List<Eye>,
    )

    /** [body] is 0xRRGGBB. */
    data class Color(val id: String, val body: Long)

    enum class Cell {
        Body,
        Eye,
    }

    /** Eye colour on every body colour. */
    const val EYE = 0x18181cL

    private fun e(x: Double, y: Double, w: Double, h: Double) = Eye(x, y, w, h)

    val mascots =
        listOf(
            Mascot("bolt", "Pebble", 0.70, 0.64, 2.4, 0.0, 0.06, listOf(e(-0.21, -0.06, 0.18, 0.38), e(0.21, -0.06, 0.18, 0.38))),
            Mascot("ace", "Comet", 0.64, 0.72, 2.2, 0.38, 0.04, listOf(e(-0.18, 0.06, 0.17, 0.34), e(0.18, 0.06, 0.17, 0.34))),
            Mascot("brawler", "Brick", 0.76, 0.62, 3.6, 0.0, 0.08, listOf(e(-0.22, -0.04, 0.2, 0.3), e(0.22, -0.04, 0.2, 0.3))),
            Mascot("hex", "Orbit", 0.68, 0.68, 2.0, 0.0, 0.06, listOf(e(-0.15, -0.04, 0.2, 0.24), e(0.15, -0.04, 0.2, 0.24))),
            Mascot("squire", "Bean", 0.56, 0.80, 2.5, 0.0, 0.04, listOf(e(-0.17, -0.16, 0.2, 0.3), e(0.17, -0.16, 0.2, 0.3))),
            Mascot("shade", "Slab", 0.82, 0.54, 3.2, 0.0, 0.10, listOf(e(-0.25, -0.02, 0.26, 0.22), e(0.25, -0.02, 0.26, 0.22))),
            Mascot("rogue", "Wink", 0.70, 0.66, 2.6, 0.0, 0.06, listOf(e(-0.21, -0.06, 0.18, 0.38), e(0.22, 0.0, 0.22, 0.22))),
            Mascot("viking", "Doze", 0.80, 0.64, 2.8, 0.0, 0.08, listOf(e(-0.23, 0.04, 0.28, 0.12), e(0.23, 0.04, 0.28, 0.12))),
            Mascot("bones", "Rosy", 0.66, 0.70, 2.2, 0.0, 0.06, listOf(e(-0.2, -0.08, 0.2, 0.3), e(0.2, -0.08, 0.2, 0.3))),
        )

    val colors =
        listOf(
            Color("coral", 0xef6b5f),
            Color("yellow", 0xf6c94a),
            Color("green", 0x7fd05a),
            Color("lime", 0xc3e45a),
            Color("violet", 0xa98bf5),
            Color("teal", 0x5fd0c0),
            Color("blue", 0x6ea8ff),
            Color("pink", 0xff8fbf),
        )

    /** FNV-1a, matching the Rust `hash`, so unsaved avatars look the same everywhere. */
    internal fun hash(text: String): UInt =
        text.toByteArray().fold(0x811c9dc5u) { acc, byte -> (acc xor byte.toUByte().toUInt()) * 0x01000193u }

    fun defaultAvatar(seed: String): ZapperAvatar {
        val value = hash(seed)
        return ZapperAvatar(
            mascots[(value % mascots.size.toUInt()).toInt()].id,
            colors[((value shr 8) % colors.size.toUInt()).toInt()].id,
        )
    }

    /** Unknown ids fall back to the first of each, so newer avatars still draw. */
    fun resolve(avatar: ZapperAvatar): Pair<Mascot, Color> =
        (mascots.firstOrNull { it.id == avatar.mascot } ?: mascots[0]) to
            (colors.firstOrNull { it.id == avatar.color } ?: colors[0])

    /** Swift's `rounded()`: half away from zero. */
    private fun round(value: Double): Int = (if (value < 0) -floor(-value + 0.5) else floor(value + 0.5)).toInt()

    /** Cells across for an avatar [size] points wide. */
    fun grid(size: Double): Int = (round(size / 1.5).coerceIn(16, 44) / 2) * 2

    private const val ZOOM = 1.16

    /**
     * [mascot] facing forward on a [grid]×[grid] raster, row by row. [blink] 1 closes the eyes
     * (resting); [wide] grows them (working or asking).
     */
    fun raster(mascot: Mascot, grid: Int, blink: Double = 0.0, wide: Double = 0.0): List<Cell?> {
        val g = grid.toDouble()
        val depth = 0.9 * min(mascot.a, mascot.b)
        val centreY = mascot.dy
        fun inside(qx: Double, qy: Double): Boolean {
            val along = (qy / mascot.b).coerceIn(-1.0, 1.0)
            val half = mascot.a * (1 - mascot.taper * (0.5 - 0.5 * along))
            return abs(qx / half).pow(mascot.n) + abs(qy / mascot.b).pow(mascot.n) <= 1
        }
        val out = arrayOfNulls<Cell>(grid * grid)
        for (y in 0 until grid) {
            for (x in 0 until grid) {
                val px = ((x + 0.5) / g * 2 - 1) / ZOOM
                val py = ((y + 0.5) / g * 2 - 1) / ZOOM - centreY
                if (inside(px, py)) out[y * grid + x] = Cell.Body
            }
        }
        val bodies = out.map { it != null }
        fun solid(x: Int, y: Int) = x in 0 until grid && y in 0 until grid && bodies[y * grid + x]
        val minSide = 2 / g * 1.05 / ZOOM
        for (eye in mascot.eyes) {
            val u = eye.x / mascot.a
            val v = eye.y / mascot.b
            val z0 = depth * sqrt(max(1 - u * u - v * v, 0.05))
            if (z0 < 0.12 * depth) continue
            val grow = 1 + wide
            val shut = blink > 0.8
            val slit = eye.h * ZOOM * g / 2 < 2.5
            val w = max(eye.w * grow * (if (shut && slit) 0.7 else 1.0), minSide)
            val h = max(eye.h * grow * (1 - blink), minSide)
            val cx = (eye.x * ZOOM + 1) / 2 * g
            var wc = max(round(w * ZOOM * g / 2), 1)
            val parity = ((round(cx * 2) % 2) + 2) % 2
            if (wc % 2 != parity) {
                wc += if (w * ZOOM * g / 2 > wc) 1 else -1
                wc = max(wc, 1)
            }
            val hc = max(round(h * ZOOM * g / 2), 1)
            val cy = ((eye.y + centreY) * ZOOM + 1) / 2 * g
            val x0 = floor(cx - wc / 2.0 + 0.5).toInt()
            val y0 = floor(cy - hc / 2.0 + 0.5).toInt()
            val rounded = wc >= 3 && hc >= 3 && wc + hc >= 7
            for (yy in y0 until y0 + hc) {
                for (xx in x0 until x0 + wc) {
                    val corner = (xx == x0 || xx == x0 + wc - 1) && (yy == y0 || yy == y0 + hc - 1)
                    if ((corner && rounded) || xx < 0 || yy < 0 || xx >= grid || yy >= grid) continue
                    // Keep a ring of body around every eye cell so the silhouette stays whole.
                    val ring = listOf(0 to 0, 1 to 0, -1 to 0, 0 to 1, 0 to -1)
                    if (ring.all { (dx, dy) -> solid(xx + dx, yy + dy) }) out[yy * grid + xx] = Cell.Eye
                }
            }
        }
        return out.toList()
    }
}
