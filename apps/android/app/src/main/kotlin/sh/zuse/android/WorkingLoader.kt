package sh.zuse.android

import androidx.compose.animation.core.*
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import sh.zuse.core.ChatStatus

private const val DOTS = 3
private val RING = arrayOf(intArrayOf(0, 1), intArrayOf(5, 2), intArrayOf(4, 3))
private val BAYER = intArrayOf(0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5)
private val DARK = arrayOf(Color(0xFF8FCFA2), Color(0xFF4BCB71), Color(0xFF00792F))
private val LIGHT = arrayOf(Color(0xFF129242), Color(0xFF006C28), Color(0xFF00702A))

/**
 * The desktop's pixel loader (crates/ui/src/loaders.rs, `retro_loader`): six dithered blocks lit one
 * after another around a 2×3 ring. It stands still with the system's animations off.
 */
@Composable
fun WorkingLoader(modifier: Modifier = Modifier) {
    val phase =
        rememberInfiniteTransition(label = "working")
            .animateFloat(0f, 1f, infiniteRepeatable(tween(750, easing = LinearEasing)), label = "phase")
    val tints = if (MaterialTheme.colorScheme.background.luminance() < .5f) DARK else LIGHT
    Canvas(modifier.size(7.5.dp, 12.dp).semantics { contentDescription = "Working" }) {
        val dot = 1.dp.toPx()
        RING.forEachIndexed { row, blocks ->
            blocks.forEachIndexed { column, place ->
                val level = level(phase.value + place / 6f)
                for (y in 0 until DOTS) for (x in 0 until DOTS)
                    if (level > (BAYER[y * 4 + x] + .5f) / 16)
                        drawRect(
                            tints[row],
                            Offset((column * 4.5f + x) * dot, (row * 4.5f + y) * dot),
                            Size(dot, dot),
                        )
            }
        }
    }
}

/** Full as the light passes, then a faint rest. */
private fun level(phase: Float): Float {
    val t = phase % 1
    val dim = .1f
    return when {
        t < .45f -> 1 - (1 - dim) * t / .45f
        t < .92f -> dim
        else -> dim + (1 - dim) * (t - .92f) / .08f
    }
}

/** What a chat is doing, in place of its age: working, waiting on you, or stopped by an error. */
@Composable
fun ChatRunMark(status: ChatStatus) {
    Box(Modifier.size(16.dp), contentAlignment = Alignment.Center) {
        when (status) {
            ChatStatus.Working -> WorkingLoader()
            ChatStatus.NeedsInput ->
                Icon(ZuseIcons.StatusQuestion, "Needs your answer", tint = Color(0xFFC98A1B))
            ChatStatus.Failed ->
                Icon(ZuseIcons.StatusFailed, "Stopped by an error", tint = MaterialTheme.colorScheme.error)
            ChatStatus.Idle -> Unit
        }
    }
}
