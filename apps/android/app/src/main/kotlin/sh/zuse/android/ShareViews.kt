@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package sh.zuse.android

import android.graphics.BitmapFactory
import android.text.format.Formatter
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import sh.zuse.core.*

/** Asks which chat a share is for. [onNewChat] opens the new chat page once it is in its message. */
@Composable
fun SharePickerHost(workspace: WorkspaceViewModel, onNewChat: () -> Unit, onAddComputer: () -> Unit) {
    val sharing = workspace.sharing
    val share = sharing.asking ?: return
    key(share.id) {
        SharePicker(
            workspace,
            share,
            onLater = { sharing.askLater(share) },
            onPick = { chat ->
                sharing.choose(share, chat)
                if (chat == null) onNewChat()
            },
            onAddComputer = {
                sharing.askLater(share)
                onAddComputer()
            },
        )
    }
}

@Composable
private fun SharePicker(
    workspace: WorkspaceViewModel,
    share: Share,
    onLater: () -> Unit,
    onPick: (ChatRow?) -> Unit,
    onAddComputer: () -> Unit,
) {
    var search by remember { mutableStateOf("") }
    ZuseSheet("Add to a chat", onLater, expand = true) {
        SharePreview(share) { workspace.sharing.file(share, it) }
        if (workspace.unconfigured) {
            GroupedSection(footer = "What you shared stays here until you can pick a chat.") {
                GroupedRow("Connect a computer or sign in", ZuseIcons.Monitor, chevron = true, onClick = onAddComputer)
            }
        } else {
            val chats = workspace.sharing.chats
            GroupedRows { GroupedRow("New chat", ZuseIcons.PenNewSquare) { onPick(null) } }
            if (chats.size > SEARCHABLE) SheetSearchField(search, { search = it }, "Search chats")
            val shown = chats.filter { it.matches(search) }.take(LISTED)
            if (shown.isNotEmpty())
                GroupedSection(if (search.isBlank()) "Recent chats" else null) {
                    shown.forEach { chat ->
                        GroupedRow(
                            chat.title.ifBlank { "New chat" },
                            if (chat.placeKey == WorkspaceViewModel.CLOUD_PLACE) ZuseIcons.Cloud else ZuseIcons.Monitor,
                            subtitle =
                                listOfNotNull(
                                        chat.projectName,
                                        chat.placeLabel,
                                        ChatList.relativeTime(chat.activityAt).takeIf { it.isNotEmpty() },
                                    )
                                    .joinToString(" · "),
                        ) {
                            onPick(chat)
                        }
                    }
                }
            else if (search.isNotBlank())
                Text(
                    "Nothing matches “${search.trim()}”.",
                    Modifier.padding(horizontal = 16.dp),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
        }
        GroupedRows {
            GroupedRow("Discard", ZuseIcons.TrashBinMinimalistic, destructive = true) { workspace.sharing.discard(share) }
        }
    }
}

private fun ChatRow.matches(search: String): Boolean =
    search.isBlank() || listOf(title, projectName, placeLabel).any { it?.contains(search.trim(), ignoreCase = true) == true }

/** More recent chats than this get a search field; the list itself stops at [LISTED]. */
private const val SEARCHABLE = 6
private const val LISTED = 30

/** What was shared: the start of the text, and each file with its size or why it isn't here. */
@Composable
private fun SharePreview(share: Share, file: (SharedFile) -> File) {
    GroupedRows {
        if (share.text.isNotBlank())
            Text(
                share.text,
                Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                style = MaterialTheme.typography.bodyMedium,
                maxLines = 4,
                overflow = TextOverflow.Ellipsis,
            )
        share.files.take(PREVIEWED).forEach { SharedFileRow(it, file(it)) }
        if (share.files.size > PREVIEWED)
            Text(
                "And ${share.files.size - PREVIEWED} more",
                Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
    }
}

private const val PREVIEWED = 4

@Composable
private fun SharedFileRow(shared: SharedFile, file: File) {
    val context = LocalContext.current
    val picture by
        produceState<ImageBitmap?>(null, file) {
            if (shared.ready && shared.mime.startsWith("image/")) value = withContext(Dispatchers.IO) { thumbnail(file) }
        }
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp).semantics(mergeDescendants = true) {},
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(
            Modifier.size(40.dp).clip(RoundedCornerShape(8.dp)).background(groupFill),
            contentAlignment = Alignment.Center,
        ) {
            val shown = picture
            if (shown != null) Image(shown, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
            else
                Icon(
                    if (shared.mime.startsWith("image/")) ZuseIcons.Gallery else ZuseIcons.Document,
                    null,
                    Modifier.size(18.dp),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
        }
        Column(Modifier.weight(1f)) {
            Text(shared.name, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
            Text(
                shared.problem ?: Formatter.formatShortFileSize(context, shared.bytes ?: 0),
                style = MaterialTheme.typography.bodySmall,
                color = if (shared.problem == null) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.error,
            )
        }
    }
}

/** A picture small enough to show, read without holding the whole of it. */
private fun thumbnail(file: File): ImageBitmap? {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeFile(file.path, bounds)
    val sample = maxOf(1, minOf(bounds.outWidth, bounds.outHeight) / 160)
    return BitmapFactory.decodeFile(file.path, BitmapFactory.Options().apply { inSampleSize = sample })?.asImageBitmap()
}

/** On the home list: shares that were put off, or wait for their chat to open. */
@Composable
fun ShareBanner(workspace: WorkspaceViewModel) {
    val waiting = workspace.sharing.waiting
    if (waiting.isEmpty()) return
    QuietBanner(
        if (waiting.size == 1) "Something you shared is waiting for a chat" else "${waiting.size} things you shared are waiting for a chat",
        icon = ZuseIcons.Upload,
        action = "Choose",
        onAction = workspace.sharing::askAgain,
    )
}

/** Shared files the open chat's message waits for, above its text. */
@Composable
fun WaitingFiles(workspace: WorkspaceViewModel) {
    val waiting = workspace.sharing.here
    if (waiting.isEmpty()) return
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Column(Modifier.padding(start = 12.dp, end = 12.dp, top = 12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        waiting.forEach { item ->
            val sent = workspace.sharing.sending?.takeIf { it.first == item.file.id }?.second
            val problem = item.file.problem
            Row(
                Modifier.fillMaxWidth()
                    .clip(RoundedCornerShape(12.dp))
                    .background(MaterialTheme.colorScheme.secondaryContainer)
                    .padding(start = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                when {
                    problem != null -> Icon(ZuseIcons.DangerTriangle, null, Modifier.size(14.dp), tint = MaterialTheme.colorScheme.error)
                    sent != null -> CircularProgressIndicator({ sent }, Modifier.size(14.dp), strokeWidth = 2.dp)
                    else -> Icon(ZuseIcons.ClockCircle, null, Modifier.size(14.dp), tint = muted)
                }
                Column(Modifier.weight(1f).padding(vertical = 6.dp).semantics(mergeDescendants = true) {}) {
                    Text(item.file.name, style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
                    Text(
                        problem
                            ?: when {
                                sent != null -> "Adding · ${(sent * 100).toInt()}%"
                                workspace.synced -> "Next"
                                else -> "Waiting for ${workspace.sourceLabel}"
                            },
                        style = MaterialTheme.typography.labelSmall,
                        color = if (problem == null) muted else MaterialTheme.colorScheme.error,
                    )
                }
                if (problem != null && item.file.ready)
                    TextButton({ workspace.sharing.retry(item) }) { Text("Retry", style = MaterialTheme.typography.labelMedium) }
                SmallIcon(ZuseIcons.Close, "Remove ${item.file.name}", { workspace.sharing.remove(item) }, enabled = sent == null)
            }
        }
    }
}
