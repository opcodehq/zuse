package sh.zuse.core

import java.util.Base64
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** What a running chat is doing, as the server says it (`zuse_protocol::phone_progress`). */
@Serializable
enum class ProgressState(val live: Boolean, val text: String) {
    // The same words as Zuse's notifications.
    @SerialName("waiting") Waiting(true, "Waiting on your input"),
    @SerialName("failed") Failed(false, "Run failed"),
    @SerialName("working") Working(true, "Working"),
    @SerialName("done") Done(false, "Run finished"),
}

@Serializable
data class ProgressChat(
    val id: String,
    val state: ProgressState,
    /** Milliseconds since 1970. */
    val since: Long,
    /** Plain for a cloud chat. */
    val title: String? = null,
    /** For a chat on your own computer, closed with this phone's [ProgressKey]. */
    val sealed: String? = null,
) {
    val name: String
        get() = title?.ifBlank { null } ?: "Chat"
}

/** The chats a phone shows: the first few, those that need you first, and how many there are. */
@Serializable
data class ProgressPicture(
    val chats: List<ProgressChat> = emptyList(),
    val working: Int = 0,
    val waiting: Int = 0,
) {
    val running: Int
        get() = working + waiting

    val live: Boolean
        get() = running > 0

    /** Running chats that have no row of their own. */
    val more: Int
        get() = (running - chats.count { it.state.live }).coerceAtLeast(0)

    fun withoutNames() = copy(chats = chats.map { it.copy(title = null, sealed = null) })

    /** "1 needs you, 2 working" */
    val summary: String
        get() =
            when {
                !live -> chats.firstOrNull()?.state?.text ?: "Nothing running"
                waiting == 0 -> if (working == 1) "1 chat working" else "$working chats working"
                working == 0 -> if (waiting == 1) "1 chat needs you" else "$waiting chats need you"
                else -> "$waiting ${if (waiting == 1) "needs" else "need"} you, $working working"
            }
}

/** A picture and when it was true. */
@Serializable
data class ProgressUpdate(
    val picture: ProgressPicture,
    val at: Long,
    /** The chat to get the person's attention for. */
    val buzz: String? = null,
) {
    sealed interface Shown {
        data object Nothing : Shown

        /** [asOf] is set once the news is too old to call anything running now. */
        data class Chats(val picture: ProgressPicture, val asOf: Long?) : Shown

        /** Work was running when Zuse last heard of it, too long ago to say more. */
        data object Outdated : Shown
    }

    fun shown(now: Long): Shown {
        val age = now - at
        if (picture.live && age >= FORGOTTEN_MS) return Shown.Outdated
        val left = picture.copy(chats = picture.chats.filter { it.state.live || now - it.since < RESULT_MS })
        return when {
            left.live -> Shown.Chats(left, at.takeIf { age >= STALE_MS })
            left.chats.isEmpty() -> Shown.Nothing
            else -> Shown.Chats(left, null)
        }
    }

    /** When what is shown next changes without another update. */
    fun nextChange(now: Long): Long? {
        val results = picture.chats.filter { !it.state.live }.map { it.since + RESULT_MS }
        val ages = if (picture.live) listOf(at + STALE_MS, at + FORGOTTEN_MS) else emptyList()
        return (results + ages).filter { it > now }.minOrNull()
    }

    companion object {
        /**
         * Without news for this long, a phone no longer says work is running now. The server
         * repeats itself sooner.
         */
        const val STALE_MS = 10 * 60_000L
        private const val RESULT_MS = 10 * 60_000L
        /** Older than this, nothing in it is worth showing. */
        private const val FORGOTTEN_MS = 60 * 60_000L
    }
}

/**
 * Opens the titles your computers close for this phone. Zuse's server passes them on without being
 * able to read them.
 */
class ProgressKey private constructor(private val bytes: ByteArray) {
    /** As a computer takes it. */
    val encoded: String
        get() = Base64.getEncoder().encodeToString(bytes)

    /** The picture with the titles this key opens; the others stay without one. */
    fun open(picture: ProgressPicture): ProgressPicture =
        picture.copy(chats = picture.chats.map { it.copy(title = it.title ?: title(it), sealed = null) })

    private fun title(chat: ProgressChat): String? {
        return try {
            val sealed = Base64.getDecoder().decode(chat.sealed ?: return null)
            if (sealed.size < NONCE) return null
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, SecretKeySpec(bytes, "AES"), GCMParameterSpec(128, sealed, 0, NONCE))
            cipher.updateAAD(chat.id.toByteArray())
            String(cipher.doFinal(sealed, NONCE, sealed.size - NONCE))
        } catch (_: AEADBadTagException) {
            null
        } catch (_: IllegalArgumentException) {
            null
        }
    }

    companion object {
        private const val NONCE = 12

        fun create() = ProgressKey(ByteArray(32).also(java.security.SecureRandom()::nextBytes))

        fun parse(encoded: String): ProgressKey? =
            runCatching { Base64.getDecoder().decode(encoded) }.getOrNull()?.takeIf { it.size == 32 }?.let(::ProgressKey)
    }
}
