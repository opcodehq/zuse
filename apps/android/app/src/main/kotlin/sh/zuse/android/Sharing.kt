package sh.zuse.android

import android.net.Uri
import androidx.compose.runtime.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.debounce
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import sh.zuse.core.ChatRow
import sh.zuse.core.Share
import sh.zuse.core.ShareInbox
import sh.zuse.core.SharedFile
import sh.zuse.core.SharedText
import sh.zuse.core.isViewOnly

/**
 * Brings what other apps shared into message boxes. A share waits here until someone picks its chat,
 * then until that chat is open and can take it: the text at once, the files when its computer
 * answers. Nothing is sent from here.
 */
class Sharing(
    private val workspace: WorkspaceViewModel,
    private val inbox: ShareInbox,
    private val scope: CoroutineScope,
) {
    /** A file on its way into the open chat's message. */
    data class Waiting(val share: String, val file: SharedFile)

    private var shares by mutableStateOf(emptyList<Share>())

    /** Put off this time; they stay on the home list. */
    private val later = mutableStateListOf<String>()

    /** In the new chat's message, kept until that is sent or emptied. */
    private val inNewChat = HashSet<String>()

    /** The file being sent to the chat's computer, and how much of it is there. */
    var sending by mutableStateOf<Pair<String, Float>?>(null)
        private set

    /** The share to ask about now. */
    val asking: Share?
        get() = shares.firstOrNull { it.target == null && !it.arriving && it.id !in later }

    /** Shares put off, or picked for a chat that hasn't been open long enough to take them. */
    val waiting: List<Share>
        get() = shares.filter { !it.arriving && it.target != Share.NEW_CHAT && it != asking && it.target != workspace.openChatId }

    /** The open chat's message waits for these. */
    val here: List<Waiting>
        get() = shares.filter { it.target != null && it.target == workspace.openChatId }.flatMap { share -> share.files.map { Waiting(share.id, it) } }

    /** Chats that can take something, latest first. */
    val chats: List<ChatRow>
        get() =
            workspace
                .chatRows()
                .filter { !it.archived && workspace.cloudChat(it)?.isViewOnly != true }
                .sortedByDescending { it.activityAt ?: 0 }

    fun file(share: Share, file: SharedFile) = inbox.file(share.id, file.id)

    fun askLater(share: Share) {
        later += share.id
    }

    fun askAgain() {
        val next = waiting.firstOrNull() ?: return
        later -= next.id
        change { inbox.aim(next.id, null) }
    }

    fun discard(share: Share) = change { inbox.remove(share.id) }

    /** Puts a share into [chat]'s message, or into a new chat's when null. */
    fun choose(share: Share, chat: ChatRow?) {
        val lost = share.files.filterNot { it.ready }
        val target = chat?.chatId ?: Share.NEW_CHAT
        // At once, so a second tap finds nothing to choose for.
        shares = shares.map { if (it.id == share.id) it.copy(target = target) else it }
        change {
            inbox.aim(share.id, target)
            // The question just said they didn't arrive.
            lost.forEach { inbox.fileTaken(share.id, it.id) }
        }
        if (chat != null) return workspace.openChat(chat)
        inNewChat += share.id
        workspace.newChatPrompt = SharedText.append(workspace.newChatPrompt, share.text)
        workspace.newChatFiles +=
            (share.files - lost.toSet()).map {
                WorkspaceViewModel.NewChatFile(it.id, Uri.fromFile(file(share, it)), it.name, it.mime)
            }
    }

    fun retry(waiting: Waiting) = change { inbox.fileFailed(waiting.share, waiting.file.id, null) }

    fun remove(waiting: Waiting) = change { inbox.fileTaken(waiting.share, waiting.file.id) }

    /** The new chat's message no longer has this file. */
    fun leftNewChat(file: String) = change {
        shares.firstOrNull { share -> share.files.any { it.id == file } }?.let { inbox.fileTaken(it.id, file) }
    }

    /** The new chat's message was sent or emptied. */
    fun newChatDone() {
        val done = inNewChat.toList()
        inNewChat.clear()
        change { done.forEach { inbox.remove(it) } }
    }

    /** What was aimed at the account's chats leaves with it. What has no chat yet still waits. */
    fun signedOut() = change { shares.filter { it.target != null }.forEach { inbox.remove(it.id) } }

    /** The chat a share was aimed at from the share sheet isn't on this phone: ask for another. */
    fun chatMissing(chatId: String) = change {
        shares.filter { it.target == chatId }.forEach { inbox.aim(it.id, null) }
    }

    fun start() {
        scope.launch {
            inbox.load()
            // The new chat they were in ended with the app.
            inbox.shares.value.filter { it.target == Share.NEW_CHAT }.forEach { inbox.aim(it.id, null) }
            launch { inbox.shares.collect { shares = it } }
            launch { keepShortcuts() }
            try {
                while (true) {
                    snapshotFlow { next() }.filterNotNull().first().invoke()
                    // Before looking for the next one, so none is delivered twice.
                    shares = inbox.shares.value
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                // The phone's storage is full: what was delivered can't be noted, so nothing more is.
                workspace.error = failure.message
            }
        }
    }

    /** What the open chat can take now. */
    private fun next(): (suspend () -> Unit)? {
        val aimed = shares.filter { it.target != null && it.target == workspace.openChatId }
        if (aimed.isEmpty() || !workspace.inputsReady || !workspace.canType) return null
        aimed.firstOrNull { it.text.isNotEmpty() }?.let { share ->
            return {
                workspace.addToDraft(share.text)
                inbox.textTaken(share.id)
            }
        }
        if (!workspace.synced || !workspace.connected || workspace.uploading) return null
        val share = aimed.firstOrNull { row -> row.files.any { it.ready && it.problem == null } } ?: return null
        val file = share.files.first { it.ready && it.problem == null }
        return { deliver(share, file) }
    }

    private suspend fun deliver(share: Share, file: SharedFile) {
        sending = file.id to 0f
        try {
            if (workspace.attach(file(share, file), file.name, file.mime) { sending = file.id to it })
                inbox.fileTaken(share.id, file.id)
            else delay(500)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            // A dropped connection takes a moment to show, and is no fault of the file: it goes on later.
            delay(1_000)
            if (workspace.synced && workspace.connected)
                inbox.fileFailed(share.id, file.id, failure.message ?: "It couldn’t be added.")
        } finally {
            sending = null
        }
    }

    @OptIn(FlowPreview::class)
    private suspend fun keepShortcuts() =
        snapshotFlow { chats.take(ShareShortcuts.COUNT).map { it.copy(activityAt = null, status = sh.zuse.core.ChatStatus.Idle) } }
            .debounce(1_000)
            // Lists still loading would take every shortcut away for a moment.
            .collect { if (it.isNotEmpty() || workspace.unconfigured) ShareShortcuts.publish(workspace.getApplication(), it) }

    private fun change(edit: suspend () -> Unit) {
        scope.launch {
            try {
                edit()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                workspace.error = failure.message
            }
        }
    }
}
