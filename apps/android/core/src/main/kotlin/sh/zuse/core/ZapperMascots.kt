package sh.zuse.core

/**
 * The Zapper mascots. The art, names and colours live in `ZapperMascotArt.kt`, which the
 * tests of `crates/protocol/src/presentation/zapper_mascots` write for every client, so the same
 * saved avatar has the same face everywhere. Only still faces are drawn here.
 */
object ZapperMascots {
    /**
     * A filled outline, as SVG path data with only M, L, C and Z. [color] is 0xRRGGBB, or nothing
     * for the mascot's own colour.
     */
    data class Layer(val color: Long?, val alpha: Float, val path: String)

    /** [awake] is the mascot, back to front; [resting] is the same one asleep. */
    data class Mascot(val id: String, val name: String, val awake: List<Layer>, val resting: List<Layer>)

    /** [body] is 0xRRGGBB. */
    data class Color(val id: String, val body: Long)

    /** The side of the square every path is drawn in, centred on 0. */
    const val SIDE = ZapperMascotArt.SIDE
    val mascots = ZapperMascotArt.mascots
    val colors = ZapperMascotArt.colors

    /** FNV-1a, matching the Rust `hash`, so unsaved avatars look the same everywhere. */
    internal fun hash(text: String): UInt =
        text.toByteArray().fold(0x811c9dc5u) { acc, byte -> (acc xor byte.toUByte().toUInt()) * 0x01000193u }

    fun defaultAvatar(seed: String): ZapperAvatar {
        val value = hash(seed)
        return ZapperAvatar(
            mascots[(value % ZapperMascotArt.DEFAULT_MASCOTS.toUInt()).toInt()].id,
            colors[((value shr 8) % ZapperMascotArt.DEFAULT_COLORS.toUInt()).toInt()].id,
        )
    }

    /** Unknown ids fall back to the first of each, so newer avatars still draw. */
    fun resolve(avatar: ZapperAvatar): Pair<Mascot, Color> =
        (mascots.firstOrNull { it.id == avatar.mascot } ?: mascots[0]) to
            (colors.firstOrNull { it.id == avatar.color } ?: colors[0])
}
