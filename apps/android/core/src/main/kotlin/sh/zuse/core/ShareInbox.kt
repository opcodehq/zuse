package sh.zuse.core

import java.io.File
import java.io.InputStream
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString

/** One file of a [Share]. It is on this phone once [bytes] is known. */
@Serializable
data class SharedFile(
    val id: String,
    val name: String,
    val mime: String,
    val bytes: Long? = null,
    /** Why the file isn't here, when it never will be. */
    val problem: String? = null,
) {
    val ready: Boolean
        get() = bytes != null
}

/** Text, links and files another app shared, kept until a message box has all of it. */
@Serializable
data class Share(
    val id: String,
    val createdAt: Long,
    val text: String = "",
    val files: List<SharedFile> = emptyList(),
    /** The chat it goes to, or [NEW_CHAT]; null until someone picks one. */
    val target: String? = null,
) {
    val arriving: Boolean
        get() = files.any { !it.ready && it.problem == null }

    companion object {
        const val NEW_CHAT = "new"
    }
}

/**
 * Shares on their way into a chat. Each is a folder: what was shared is written down before any file
 * is copied, so a share cut short keeps everything that arrived and says what didn't. Nothing leaves
 * the folder until the caller says a message box has it.
 */
class ShareInbox(private val directory: File, private val now: () -> Long = System::currentTimeMillis) {
    /** A file another app offers. [open] is called once, off the main thread. */
    class Offer(val name: String, val mime: String, val open: () -> InputStream?)

    private val lock = Mutex()
    private var loaded = false
    private val state = MutableStateFlow<List<Share>>(emptyList())

    /** Oldest first. */
    val shares: StateFlow<List<Share>> = state.asStateFlow()

    /** Reads what earlier runs left behind. */
    suspend fun load() = change { it }

    /** Keeps a share, first its text and the names of its files, then each file's bytes. */
    suspend fun receive(text: String, offers: List<Offer>, target: String? = null): Share {
        val share =
            Share(
                UUID.randomUUID().toString(),
                now(),
                text,
                offers.map { SharedFile(UUID.randomUUID().toString(), it.name, it.mime) },
                target,
            )
        change { it + share }
        try {
            share.files.zip(offers).forEach { (file, offer) ->
                val arrived =
                    try {
                        file.copy(bytes = copy(offer, file(share.id, file.id)))
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (_: Exception) {
                        file.copy(problem = LOST)
                    }
                update(share.id) { row -> row.copy(files = row.files.map { if (it.id == file.id) arrived else it }) }
            }
        } catch (cancelled: CancellationException) {
            withContext(NonCancellable) { update(share.id, ::cutShort) }
            throw cancelled
        }
        return state.value.firstOrNull { it.id == share.id } ?: share
    }

    suspend fun aim(id: String, target: String?) = update(id) { it.copy(target = target) }

    /** The message box has the text. */
    suspend fun textTaken(id: String) = update(id) { it.copy(text = "") }

    /** The message has the file, or nobody wants it any more. */
    suspend fun fileTaken(id: String, file: String) =
        update(id) { row -> row.copy(files = row.files.filterNot { it.id == file }) }

    /** Why a file could not go on; null to try it again. */
    suspend fun fileFailed(id: String, file: String, problem: String?) =
        update(id) { row -> row.copy(files = row.files.map { if (it.id == file) it.copy(problem = problem) else it }) }

    suspend fun remove(id: String) = change { rows -> rows.filterNot { it.id == id } }

    /** Where a file of a share is kept. */
    fun file(share: String, file: String): File = directory.resolve(share).resolve(file)

    /** A share with nothing left in it is done. */
    private suspend fun update(id: String, edit: (Share) -> Share) = change { rows ->
        rows.map { if (it.id == id) edit(it) else it }.filterNot { it.text.isEmpty() && it.files.isEmpty() }
    }

    private suspend fun change(edit: (List<Share>) -> List<Share>) =
        withContext(Dispatchers.IO) {
            lock.withLock {
                val before = if (loaded) state.value else restore()
                val after = edit(before)
                after.filterNot { it in before }.forEach(::save)
                (before.map { it.id } - after.map { it.id }.toSet()).forEach { directory.resolve(it).deleteRecursively() }
                after.forEach { share ->
                    val kept = share.files.mapTo(HashSet()) { it.id } + MANIFEST
                    directory.resolve(share.id).listFiles()?.filterNot { it.name in kept }?.forEach { it.delete() }
                }
                loaded = true
                state.value = after
            }
        }

    /** A file still arriving when the app last ended never got here. */
    private fun restore(): List<Share> =
        directory
            .listFiles()
            .orEmpty()
            .mapNotNull { folder ->
                runCatching { WireJson.decodeFromString<Share>(folder.resolve(MANIFEST).readText()) }
                    .getOrElse {
                        folder.deleteRecursively()
                        null
                    }
            }
            .sortedBy { it.createdAt }
            .map { if (it.arriving) cutShort(it).also(::save) else it }

    private fun cutShort(share: Share) =
        share.copy(files = share.files.map { if (it.ready || it.problem != null) it else it.copy(problem = LOST) })

    /** Written whole beside the old one, so a crash leaves one or the other. */
    private fun save(share: Share) {
        val folder = directory.resolve(share.id).apply { mkdirs() }
        val fresh = folder.resolve("$MANIFEST.new")
        fresh.writeText(WireJson.encodeToString(share))
        check(fresh.renameTo(folder.resolve(MANIFEST))) { "What you shared couldn’t be saved. Free up some space and share it again." }
    }

    private suspend fun copy(offer: Offer, target: File): Long =
        withContext(Dispatchers.IO) {
            val input = offer.open() ?: throw java.io.FileNotFoundException(offer.name)
            try {
                input.use { from ->
                    target.outputStream().use { to ->
                        val buffer = ByteArray(256 * 1024)
                        while (true) {
                            currentCoroutineContext().ensureActive()
                            val count = from.read(buffer)
                            if (count < 0) break
                            to.write(buffer, 0, count)
                        }
                    }
                }
            } catch (failure: Throwable) {
                target.delete()
                throw failure
            }
            target.length()
        }

    companion object {
        private const val MANIFEST = "share.json"
        const val LOST = "It didn’t get here. Share it again."
    }
}

/** How shared text becomes part of a message. */
object SharedText {
    /** What another app sent as a title and a text. A page's title goes on the line above its link. */
    fun compose(subject: String?, text: String?): String {
        val title = subject.orEmpty().trim()
        val body = text.orEmpty().trim()
        return when {
            body.isEmpty() -> title
            title.isEmpty() || title in body -> body
            body.isLink() -> "$title\n$body"
            else -> "$title\n\n$body"
        }
    }

    /** [draft] with [shared] after what is already written. */
    fun append(draft: String, shared: String): String =
        when {
            shared.isBlank() -> draft
            draft.isBlank() -> shared
            else -> draft.trimEnd() + "\n\n" + shared
        }

    private fun String.isLink() =
        (startsWith("https://") || startsWith("http://")) && none { it.isWhitespace() }
}
