package sh.zuse.android

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.spring
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.*
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlinx.coroutines.launch

/** A button a row reveals when swiped, like a list row's swipe actions. */
data class SwipeAction(val label: String, val icon: ImageVector, val tint: Color, val run: () -> Unit)

private val SwipeButtonWidth = 76.dp

/**
 * A row that slides aside to reveal [leading] actions (swiped toward the end) and [trailing] ones
 * (swiped toward the start). A long swipe runs the outermost action. The actions are also offered to
 * accessibility services, so they don't depend on the gesture.
 */
@Composable
fun SwipeActionsRow(
    leading: List<SwipeAction> = emptyList(),
    trailing: List<SwipeAction> = emptyList(),
    background: Color = MaterialTheme.colorScheme.surfaceContainer,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    val density = LocalDensity.current
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    val button = with(density) { SwipeButtonWidth.toPx() }
    val start = button * leading.size
    val end = button * trailing.size
    val offset = remember { Animatable(0f) }
    val scope = rememberCoroutineScope()
    var width by remember { mutableIntStateOf(0) }
    // Positive offsets reveal the leading edge; flipped for right-to-left layouts.
    val signed = if (rtl) -1f else 1f
    fun settle(to: Float) = scope.launch { offset.animateTo(to, spring(stiffness = 600f)) }
    fun run(action: SwipeAction) {
        settle(0f)
        action.run()
    }
    val full = width * 0.6f
    Box(
        modifier
            .fillMaxWidth()
            .clipToBounds()
            .onSizeChanged { width = it.width }
            .semantics {
                customActions = (leading + trailing).map { action ->
                    CustomAccessibilityAction(action.label) {
                        action.run()
                        true
                    }
                }
            }
    ) {
        val shown = offset.value * signed
        if (shown != 0f)
            Row(Modifier.matchParentSize()) {
                if (shown > 0) {
                    leading.forEach { SwipeButton(it) { run(it) } }
                    Spacer(Modifier.weight(1f))
                } else {
                    Spacer(Modifier.weight(1f))
                    // The first action sits at the outer edge, as the long swipe's action.
                    trailing.asReversed().forEach { SwipeButton(it) { run(it) } }
                }
            }
        Box(
            Modifier.offset { IntOffset(offset.value.roundToInt(), 0) }
                .background(background)
                .draggable(
                    rememberDraggableState { delta ->
                        val next = (offset.value + delta) * signed
                        val limit = if (next > 0) (if (leading.isEmpty()) 0f else width.toFloat()) else (if (trailing.isEmpty()) 0f else width.toFloat())
                        scope.launch { offset.snapTo(next.coerceIn(-limit, limit) * signed) }
                    },
                    Orientation.Horizontal,
                    enabled = leading.isNotEmpty() || trailing.isNotEmpty(),
                    onDragStopped = {
                        val value = offset.value * signed
                        when {
                            value > 0 && leading.isNotEmpty() && value > full -> run(leading.first())
                            value < 0 && trailing.isNotEmpty() && -value > full -> run(trailing.first())
                            value > start / 2 && leading.isNotEmpty() -> settle(start * signed)
                            value < -end / 2 && trailing.isNotEmpty() -> settle(-end * signed)
                            else -> settle(0f)
                        }
                    },
                )
        ) {
            content()
            // A tap on a row that is open puts it away rather than opening it.
            if (abs(offset.value) > 1f) Box(Modifier.matchParentSize().clickable { settle(0f) })
        }
    }
}

@Composable
private fun SwipeButton(action: SwipeAction, onClick: () -> Unit) {
    Column(
        Modifier.width(SwipeButtonWidth).fillMaxHeight().background(action.tint).clickable(onClick = onClick),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Icon(action.icon, null, Modifier.size(20.dp), tint = Color.White)
        Text(action.label, Modifier.padding(top = 2.dp), fontSize = 12.sp, color = Color.White, maxLines = 1)
    }
}
