package sh.zuse.core

/**
 * The Intern mascots. The art, names and colours live in `InternMascotArt.kt`, which the
 * tests of `crates/protocol/src/presentation/intern_mascots` write for every client, so the same
 * saved avatar has the same face everywhere. Only still faces are drawn here.
 */
object InternMascots {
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
    const val SIDE = InternMascotArt.SIDE
    val mascots = InternMascotArt.mascots
    val colors = InternMascotArt.colors

    /** FNV-1a, matching the Rust `hash`, so unsaved avatars look the same everywhere. */
    internal fun hash(text: String): UInt =
        text.toByteArray().fold(0x811c9dc5u) { acc, byte -> (acc xor byte.toUByte().toUInt()) * 0x01000193u }

    fun defaultAvatar(seed: String): InternAvatar {
        val value = hash(seed)
        return InternAvatar(
            mascots[(value % InternMascotArt.DEFAULT_MASCOTS.toUInt()).toInt()].id,
            colors[((value shr 8) % InternMascotArt.DEFAULT_COLORS.toUInt()).toInt()].id,
        )
    }

    /** Unknown ids fall back to the first of each, so newer avatars still draw. */
    fun resolve(avatar: InternAvatar): Pair<Mascot, Color> =
        (mascots.firstOrNull { it.id == avatar.mascot } ?: mascots[0]) to
            (colors.firstOrNull { it.id == avatar.color } ?: colors[0])
}
