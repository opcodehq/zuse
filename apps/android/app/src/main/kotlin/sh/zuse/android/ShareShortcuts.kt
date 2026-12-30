package sh.zuse.android

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.core.graphics.drawable.IconCompat
import sh.zuse.core.ChatRow

/** The link that opens a chat, from a shortcut or a share. */
/** [waits]: it is opened to answer it, which may be done from a card of the lead's. */
fun chatLink(chatId: String, waits: Boolean = false): Uri =
    Uri.Builder().scheme("zuse").authority("chat").appendPath(chatId).apply { if (waits) encodedQuery("waits") }.build()

/** Recent chats offered by Android itself: in the share sheet and under the app's icon. */
object ShareShortcuts {
    /** Named in `res/xml/shortcuts.xml` too. */
    private const val CATEGORY = "sh.zuse.android.category.CHAT"
    const val COUNT = 4

    fun publish(context: Context, chats: List<ChatRow>) {
        val shortcuts =
            chats.take(COUNT).mapIndexed { rank, chat ->
                ShortcutInfoCompat.Builder(context, chat.chatId)
                    .setShortLabel(chat.title.ifBlank { "New chat" })
                    .setIcon(IconCompat.createWithResource(context, R.mipmap.ic_launcher))
                    .setIntent(Intent(Intent.ACTION_VIEW, chatLink(chat.chatId), context, MainActivity::class.java))
                    .setCategories(setOf(CATEGORY))
                    .setLongLived(true)
                    .setRank(rank)
                    .build()
            }
        // Refused while the launcher is locked or the app was asked too often; the next change tries again.
        runCatching { ShortcutManagerCompat.setDynamicShortcuts(context, shortcuts) }
    }
}
