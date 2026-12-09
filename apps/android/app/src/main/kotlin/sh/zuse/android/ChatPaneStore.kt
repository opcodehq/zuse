package sh.zuse.android

import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import sh.zuse.core.*

/**
 * Every chat's opened panes, saved between launches, plus the live pieces behind them (terminal
 * shells and file trees) for as long as the app runs.
 */
class ChatPaneStore(context: Context) {
    private val preferences = context.getSharedPreferences("zuse-chat-panes", Context.MODE_PRIVATE)

    var archive by mutableStateOf(ChatPaneArchive.decode(preferences.getString(KEY, null)))
        private set

    /** Chats a session is being added to. */
    val addingSession = mutableStateListOf<String>()

    /** Whether the one-time "swipe to see panes" hint has been shown. */
    var hintShown: Boolean
        get() = preferences.getBoolean(HINT, false)
        set(value) = preferences.edit().putBoolean(HINT, value).apply()

    fun deck(chat: String): ChatPaneDeck = archive.deck(chat)

    fun focus(chat: String, page: String) = update(chat) { it.focus(page) }

    fun open(
        chat: String,
        kind: ChatPaneKind,
        target: String? = null,
        title: String,
    ): ChatPane {
        var opened: ChatPane? = null
        update(chat) { deck -> deck.open(kind, target, title).also { opened = it.second }.first }
        return opened ?: ChatPane(kind = kind, target = target, title = title)
    }

    fun close(chat: String, pane: String) {
        fileTrees.remove(pane)
        update(chat) { it.close(pane) }
    }

    /** Follows the sessions a chat has. */
    fun sync(chat: String, sessions: List<Session>, complete: Boolean) =
        update(chat) { it.sync(sessions, complete) }

    fun setTarget(chat: String, pane: String, target: String?, title: String? = null) =
        update(chat) { it.setTarget(target, title, pane) }

    private fun update(chat: String, change: (ChatPaneDeck) -> ChatPaneDeck) {
        val next = archive.update(chat, change)
        if (next == archive) return
        archive = next
        preferences.edit().putString(KEY, next.encode()).apply()
    }

    private val fileTrees = HashMap<String, FileTreeModel>()

    /** The tree behind a Files pane, kept while you look at other pages and chats. */
    fun fileTree(pane: ChatPane, chat: String): FileTreeModel =
        fileTrees.getOrPut(pane.id) { FileTreeModel(chat) }

    private companion object {
        const val KEY = "chat-panes.v1"
        const val HINT = "chat-panes.hint-shown"
    }
}
