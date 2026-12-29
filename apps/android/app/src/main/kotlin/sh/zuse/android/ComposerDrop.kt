package sh.zuse.android

import android.app.Activity
import android.content.ClipDescription
import android.content.Context
import android.content.ContextWrapper
import android.net.Uri
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.draganddrop.dragAndDropTarget
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draganddrop.*
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.dp

/** Drags that carry words or a link, which belong in the text. */
private val words =
    setOf(
        ClipDescription.MIMETYPE_TEXT_PLAIN,
        ClipDescription.MIMETYPE_TEXT_HTML,
        ClipDescription.MIMETYPE_TEXT_URILIST,
        ClipDescription.MIMETYPE_TEXT_INTENT,
    )

/** Takes pictures and files dragged onto this page, from another app or window, for its message. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun Modifier.composerDrop(enabled: Boolean, add: (List<Uri>) -> Unit): Modifier {
    val activity = LocalContext.current.activity()
    val takes by rememberUpdatedState(enabled)
    val adds by rememberUpdatedState(add)
    var over by remember { mutableStateOf(false) }
    val target =
        remember(activity) {
            object : DragAndDropTarget {
                override fun onEntered(event: DragAndDropEvent) {
                    over = true
                }

                override fun onExited(event: DragAndDropEvent) {
                    over = false
                }

                override fun onEnded(event: DragAndDropEvent) {
                    over = false
                }

                override fun onDrop(event: DragAndDropEvent): Boolean {
                    over = false
                    val drag = event.toAndroidDragEvent()
                    val clip = drag.clipData ?: return false
                    val files =
                        (0 until clip.itemCount).mapNotNull { index ->
                            clip.getItemAt(index).uri?.takeIf { it.scheme == "content" }
                        }
                    if (!takes || files.isEmpty()) return false
                    // Lasts as long as the screen, so a new chat can read its files when it is sent.
                    activity?.requestDragAndDropPermissions(drag)
                    adds(files)
                    return true
                }
            }
        }
    val tint = MaterialTheme.colorScheme.primary
    val pill = MaterialTheme.colorScheme.surfaceContainerHighest
    val label =
        rememberTextMeasurer()
            .measure(
                "Drop to add",
                MaterialTheme.typography.labelLarge.copy(
                    color = MaterialTheme.colorScheme.onSurface,
                    fontWeight = FontWeight.Medium,
                ),
            )
    return dragAndDropTarget(
            shouldStartDragAndDrop = { event -> takes && event.mimeTypes().any { it !in words } },
            target = target,
        )
        .drawWithContent {
            drawContent()
            if (!over) return@drawWithContent
            val inset = 6.dp.toPx()
            val frame = Size(size.width - inset * 2, size.height - inset * 2)
            val corner = CornerRadius(24.dp.toPx())
            drawRoundRect(tint.copy(alpha = .07f), Offset(inset, inset), frame, corner)
            drawRoundRect(tint.copy(alpha = .7f), Offset(inset, inset), frame, corner, Stroke(2.dp.toPx()))
            val box = Size(label.size.width + 28.dp.toPx(), 36.dp.toPx())
            val at = Offset((size.width - box.width) / 2, (size.height - box.height) / 2)
            drawRoundRect(pill, at, box, CornerRadius(box.height / 2))
            drawText(
                label,
                topLeft = Offset(at.x + 14.dp.toPx(), at.y + (box.height - label.size.height) / 2),
            )
        }
}

private tailrec fun Context.activity(): Activity? =
    when (this) {
        is Activity -> this
        is ContextWrapper -> baseContext.activity()
        else -> null
    }
