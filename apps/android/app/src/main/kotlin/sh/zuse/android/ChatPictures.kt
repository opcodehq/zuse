package sh.zuse.android

import android.content.Intent
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.net.Uri
import android.util.Base64
import android.util.LruCache
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.*
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import java.nio.ByteBuffer
import kotlinx.coroutines.*
import sh.zuse.core.*

/** A picture on a chat's computer: a file someone attached, or one in its folder. */
data class ChatPicture(val path: String, val attached: Boolean, val sessionId: String? = null)

/** Pictures decoded lately, shared by the rows of every chat. Paths repeat across computers. */
object ChatPictures {
    /** The longest side kept: sharp when zoomed on a phone, a few megabytes each. */
    private const val LONGEST = 2048
    private val decoded =
        object : LruCache<Any, Bitmap>(64 * 1024 * 1024) {
            override fun sizeOf(key: Any, value: Bitmap) = value.allocationByteCount
        }

    fun cached(key: Any): Bitmap? = decoded.get(key)

    /** Reads [picture] through [client] and keeps it under [key]. */
    suspend fun load(picture: ChatPicture, chatId: String, client: RpcClient, key: Any): Bitmap {
        cached(key)?.let { return it }
        return withContext(Dispatchers.IO) {
            val bytes =
                when {
                    !picture.attached -> WorkspaceFiles(client, chatId).bytes(picture.path)
                    client.canonical ->
                        java.io.ByteArrayOutputStream().also { CanonicalWorkspace(client).download(picture.path, it) }.toByteArray()
                    else ->
                        client
                            .call("attachments.read", obj("id" to picture.path.json(), "sessionId" to (picture.sessionId ?: chatId).json()))
                            .text("bytes")
                            ?.let { Base64.decode(it, Base64.DEFAULT) } ?: throw ClientException("Missing attachment data.")
                }
            decode(bytes).also { decoded.put(key, it) }
        }
    }

    private fun decode(bytes: ByteArray): Bitmap =
        try {
            ImageDecoder.decodeBitmap(ImageDecoder.createSource(ByteBuffer.wrap(bytes))) { decoder, info, _ ->
                val longest = maxOf(info.size.width, info.size.height)
                if (longest > LONGEST)
                    decoder.setTargetSize(
                        maxOf(1, info.size.width * LONGEST / longest),
                        maxOf(1, info.size.height * LONGEST / longest),
                    )
            }
        } catch (_: java.io.IOException) {
            throw ClientException("This picture's format can't be shown here.")
        }
}

/** A picture's state: here, on its way, or why it isn't. */
class LoadedPicture(val bitmap: Bitmap?, val error: String?, val retry: () -> Unit)

/** Loads [picture] over the chat's connection, again once there is one. */
@Composable
fun rememberPicture(picture: ChatPicture): LoadedPicture {
    val panes = LocalChatPanes.current
    val client = panes?.workspace?.let { it.pictureClient }
    val key = remember(picture, panes?.chatId, panes?.workspace?.source) { Triple(panes?.workspace?.source, panes?.chatId, picture) }
    var attempt by remember(key) { mutableIntStateOf(0) }
    var error by remember(key) { mutableStateOf<String?>(null) }
    var bitmap by remember(key) { mutableStateOf(ChatPictures.cached(key)) }
    LaunchedEffect(key, client, attempt) {
        if (bitmap != null) return@LaunchedEffect
        error = null
        if (client == null || panes == null) {
            error = "Shown once your computer is connected"
            return@LaunchedEffect
        }
        try {
            bitmap = ChatPictures.load(picture, panes.chatId, client, key)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            error = failure.message ?: "Couldn't load this picture"
        }
    }
    return LoadedPicture(bitmap, error) { attempt += 1 }
}

/** A picture someone attached: a square to tap. A lone one gets more room than one of several. */
@Composable
fun AttachedPicture(attachment: TimelineAttachment, sessionId: String, alone: Boolean) {
    val loaded = rememberPicture(ChatPicture(attachment.id, attached = true, sessionId))
    var viewing by remember { mutableStateOf(false) }
    val shape = RoundedCornerShape(16.dp)
    Box(
        Modifier.size(if (alone) 200.dp else 104.dp)
            .clip(shape)
            .background(userMessageFill)
            .border(1.dp, MaterialTheme.colorScheme.outlineVariant, shape)
            .clickable(role = Role.Button) { if (loaded.bitmap != null) viewing = true else loaded.retry() }
            .semantics { contentDescription = "Open ${attachment.name}" },
        contentAlignment = Alignment.Center,
    ) {
        val bitmap = loaded.bitmap
        if (bitmap != null)
            Image(bitmap.asImageBitmap(), null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
        else
            Column(
                Modifier.padding(8.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (loaded.error == null) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                else Icon(ZuseIcons.Gallery, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                Text(
                    attachment.name,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.MiddleEllipsis,
                )
            }
        if (viewing && bitmap != null) PictureViewer(bitmap, attachment.name) { viewing = false }
    }
}

/**
 * A picture in a reply at its own proportions: as wide as the column allows, never wider than its
 * pixels or taller than [tallest]. One that isn't here yet keeps a line's height.
 */
@Composable
fun InlinePicture(picture: ChatPicture, name: String, tallest: Dp = 420.dp, radius: Dp = 12.dp) {
    val loaded = rememberPicture(picture)
    val bitmap = loaded.bitmap
    if (bitmap == null) {
        MediaRow(ZuseIcons.Gallery, name, loaded.error, busy = loaded.error == null, onClick = loaded.retry.takeIf { loaded.error != null })
        return
    }
    var viewing by remember { mutableStateOf(false) }
    val shape = RoundedCornerShape(radius)
    Image(
        bitmap.asImageBitmap(),
        null,
        Modifier.fitting(bitmap.width, bitmap.height, tallest)
            .clip(shape)
            .border(1.dp, MaterialTheme.colorScheme.outlineVariant, shape)
            .clickable(role = Role.Button) { viewing = true }
            .semantics { contentDescription = name.ifEmpty { "Picture" } },
        contentScale = ContentScale.FillBounds,
    )
    if (viewing) PictureViewer(bitmap, name.ifEmpty { picture.path.substringAfterLast('/') }) { viewing = false }
}

/** Its own proportions, as wide as there is room for but not wider than its pixels or taller than [tallest]. */
private fun Modifier.fitting(width: Int, height: Int, tallest: Dp): Modifier =
    this then
        object : LayoutModifier {
            private fun Density.widest() = minOf(width.dp, tallest * (width.toFloat() / height)).roundToPx()

            override fun MeasureScope.measure(measurable: Measurable, constraints: Constraints): MeasureResult {
                val across = maxOf(1, minOf(constraints.maxWidth, widest()))
                val down = maxOf(1, (across.toLong() * height / width).toInt())
                val placed = measurable.measure(Constraints.fixed(across, down))
                return layout(across, down) { placed.place(0, 0) }
            }

            override fun IntrinsicMeasureScope.maxIntrinsicWidth(measurable: IntrinsicMeasurable, height: Int) = widest()

            override fun IntrinsicMeasureScope.minIntrinsicWidth(measurable: IntrinsicMeasurable, height: Int) = 0
        }

/** A picture on the web. Loading it would tell its site who is reading, so it only opens on a tap. */
@Composable
fun RemotePicture(url: String, name: String) {
    val context = LocalContext.current
    MediaRow(ZuseIcons.Gallery, name.ifEmpty { "Picture" }, Uri.parse(url).host, trailing = true) {
        runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
    }
}

/** One line standing in for something that isn't drawn: what it is, why, and what a tap does. */
@Composable
fun MediaRow(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    title: String,
    detail: String?,
    busy: Boolean = false,
    trailing: Boolean = false,
    action: String? = null,
    onClick: (() -> Unit)? = null,
) {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Surface(shape = RoundedCornerShape(12.dp), color = MaterialTheme.colorScheme.surfaceContainer) {
        Row(
            Modifier.fillMaxWidth()
                .clickable(enabled = onClick != null, role = Role.Button) { onClick?.invoke() }
                .padding(12.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (busy) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
            else Icon(icon, null, Modifier.size(18.dp), tint = muted)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    title.ifEmpty { "Picture" },
                    style = MaterialTheme.typography.bodyMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (!detail.isNullOrEmpty())
                    Text(detail, style = MaterialTheme.typography.bodySmall, color = muted)
            }
            if (action != null)
                Text(action, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
            if (trailing) Icon(ZuseIcons.ArrowUpRight, null, Modifier.size(16.dp), tint = muted)
        }
    }
}

/** A picture over the whole screen. Pinch or double-tap to zoom; tap or go back to close. */
@Composable
fun PictureViewer(bitmap: Bitmap, name: String, onDismiss: () -> Unit) {
    Dialog(onDismiss, DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        var scale by remember { mutableFloatStateOf(1f) }
        var offset by remember { mutableStateOf(Offset.Zero) }
        var area by remember { mutableStateOf(IntSize.Zero) }
        // Zoomed in, the picture stops at its edges.
        fun place(to: Offset, zoom: Float): Offset {
            if (area == IntSize.Zero) return Offset.Zero
            val fit = minOf(area.width.toFloat() / bitmap.width, area.height.toFloat() / bitmap.height)
            val x = maxOf(0f, (bitmap.width * fit * zoom - area.width) / 2)
            val y = maxOf(0f, (bitmap.height * fit * zoom - area.height) / 2)
            return Offset(to.x.coerceIn(-x, x), to.y.coerceIn(-y, y))
        }
        Box(
            Modifier.fillMaxSize()
                .background(Color.Black)
                .onSizeChanged { area = it }
                .pointerInput(Unit) {
                    detectTransformGestures { center, pan, zoom, _ ->
                        val next = (scale * zoom).coerceIn(1f, 6f)
                        val middle = Offset(area.width / 2f, area.height / 2f)
                        offset = place((offset - (center - middle)) * (next / scale) + (center - middle) + pan, next)
                        scale = next
                    }
                }
                .pointerInput(Unit) {
                    detectTapGestures(
                        onTap = { if (scale == 1f) onDismiss() },
                        onDoubleTap = { at ->
                            val next = if (scale > 1f) 1f else 2.5f
                            val middle = Offset(area.width / 2f, area.height / 2f)
                            offset = if (next == 1f) Offset.Zero else place((middle - at) * (next - 1), next)
                            scale = next
                        },
                    )
                }
        ) {
            Image(
                bitmap.asImageBitmap(),
                name,
                Modifier.fillMaxSize().graphicsLayer {
                    scaleX = scale
                    scaleY = scale
                    translationX = offset.x
                    translationY = offset.y
                },
                contentScale = ContentScale.Fit,
            )
            Box(Modifier.align(Alignment.TopEnd).safeDrawingPadding().padding(8.dp)) {
                RoundIconButton(ZuseIcons.Close, "Close picture", onDismiss)
            }
        }
    }
}
