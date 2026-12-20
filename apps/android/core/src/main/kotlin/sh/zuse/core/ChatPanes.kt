package sh.zuse.core

import java.util.UUID
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** What an opened pane beside a chat shows. */
@Serializable
enum class ChatPaneKind {
    /** A further session of the chat, by its ID. */
    @SerialName("session") Session,
    /** An Intern's worker threads. */
    @SerialName("threads") Threads,
    /** Pull requests linked from an Intern's issues. */
    @SerialName("pullRequests") PullRequests,
    /** An Intern's issues. */
    @SerialName("issues") Issues,
    /** One live shell on the chat's computer, in the chat's folder. */
    @SerialName("terminal") Terminal,
    /** The chat checkout's file tree. */
    @SerialName("files") Files,
    /** An Intern's Drive documents. */
    @SerialName("docs") Docs,
    /** An Intern's overview page. */
    @SerialName("overview") Overview,
    /** The chat checkout's uncommitted changes. */
    @SerialName("changes") Changes,
    /** One pull request, by URL. */
    @SerialName("pullRequest") PullRequest,
    /** One file from the checkout, read-only, by path. */
    @SerialName("file") File,
    /** One Drive document, by path. */
    @SerialName("document") Document,
    /** One agent the chat's agent started, by its conversation's ID. */
    @SerialName("subagent") Subagent;

    /**
     * Lists and whole-chat views open once; asking again focuses the open one. Terminals are always
     * new, and one-item panes are unique per target.
     */
    val isSingleton: Boolean
        get() =
            when (this) {
                Session, Terminal, PullRequest, File, Document, Subagent -> false
                else -> true
            }
}

/**
 * One opened pane. [target] names the item a one-item pane shows (a path, a URL or a terminal ID);
 * terminals learn theirs once the computer opens the shell.
 */
@Serializable
data class ChatPane(
    val id: String = UUID.randomUUID().toString(),
    val kind: ChatPaneKind,
    val target: String? = null,
    val title: String,
)

/** One page of a chat's pager: the chat itself first, opened panes after it, the picker last. */
sealed interface ChatPanePage {
    val id: String

    data object Main : ChatPanePage {
        override val id = ChatPaneDeck.MAIN
    }

    data class Pane(val pane: ChatPane) : ChatPanePage {
        override val id: String
            get() = pane.id
    }

    data object Selection : ChatPanePage {
        override val id = ChatPaneDeck.SELECTION
    }
}

/** The panes opened beside one chat and which page is in front. Every change returns a new deck. */
@Serializable
data class ChatPaneDeck(
    val panes: List<ChatPane> = emptyList(),
    val focus: String = MAIN,
    /** Sessions whose panes were closed. They stay in the chat and open again from the picker. */
    val closedSessions: Set<String> = emptySet(),
) {
    val pages: List<ChatPanePage>
        get() = listOf(ChatPanePage.Main) + panes.map { ChatPanePage.Pane(it) } + ChatPanePage.Selection

    val pageIds: List<String>
        get() = listOf(MAIN) + panes.map { it.id } + SELECTION

    val focusIndex: Int
        get() = pageIds.indexOf(focus).takeIf { it >= 0 } ?: 0

    val focusedPane: ChatPane?
        get() = panes.firstOrNull { it.id == focus }

    fun pane(id: String): ChatPane? = panes.firstOrNull { it.id == id }

    fun paneForSession(id: String): ChatPane? =
        panes.firstOrNull { it.kind == ChatPaneKind.Session && it.target == id }

    /** The deck with an unknown focus brought back to the chat. */
    fun settled(): ChatPaneDeck = if (focus in pageIds) this else copy(focus = MAIN)

    /** Brings a page to the front. Unknown pages are ignored. */
    fun focus(id: String): ChatPaneDeck = if (id in pageIds && id != focus) copy(focus = id) else this

    /**
     * Opens a pane after the others and brings it to the front. A list that is already open, or the
     * same file, document or pull request, comes to the front instead of opening twice.
     */
    fun open(
        kind: ChatPaneKind,
        target: String? = null,
        title: String,
        id: String = UUID.randomUUID().toString(),
    ): Pair<ChatPaneDeck, ChatPane> {
        val existing =
            panes.firstOrNull { pane ->
                pane.kind == kind && (kind.isSingleton || (target != null && pane.target == target))
            }
        if (existing != null) return copy(focus = existing.id) to existing
        val pane = ChatPane(id, kind, target, title)
        return add(pane).copy(focus = pane.id) to pane
    }

    /** Sessions follow the chat, ahead of everything else. */
    private fun add(pane: ChatPane): ChatPaneDeck {
        if (pane.kind != ChatPaneKind.Session) return copy(panes = panes + pane)
        val at = panes.indexOfFirst { it.kind != ChatPaneKind.Session }.takeIf { it >= 0 } ?: panes.size
        return copy(
            panes = panes.toMutableList().apply { add(at, pane) },
            closedSessions = pane.target?.let { closedSessions - it } ?: closedSessions,
        )
    }

    /**
     * Gives each of the chat's sessions a pane, unless it was closed, and keeps their names current.
     * [complete] says the chat has no others, so panes of sessions that are gone close.
     */
    fun sync(sessions: List<Session>, complete: Boolean): ChatPaneDeck {
        var deck = this
        for (session in sessions) {
            val index =
                deck.panes.indexOfFirst { it.kind == ChatPaneKind.Session && it.target == session.id }
            deck =
                if (index >= 0) {
                    if (deck.panes[index].title == session.title) deck
                    else
                        deck.copy(
                            panes =
                                deck.panes.toMutableList().apply {
                                    set(index, get(index).copy(title = session.title))
                                }
                        )
                } else if (session.id !in deck.closedSessions)
                    deck.add(ChatPane(kind = ChatPaneKind.Session, target = session.id, title = session.title))
                else deck
        }
        if (!complete) return deck
        val known = sessions.map { it.id }.toSet()
        deck = deck.retain { it.kind != ChatPaneKind.Session || it.target in known }
        return deck.copy(closedSessions = deck.closedSessions.intersect(known))
    }

    /**
     * Closes a pane. The chat and the picker stay. Closing the page in front brings the one before
     * it forward, so the view doesn't jump past what you were looking at.
     */
    fun close(id: String): ChatPaneDeck {
        val index = panes.indexOfFirst { it.id == id }
        if (index < 0) return this
        val closed = panes[index]
        val left = panes.toMutableList().apply { removeAt(index) }
        val focus = if (focus == id) (if (index == 0) MAIN else left[index - 1].id) else focus
        val sessions =
            if (closed.kind == ChatPaneKind.Session && closed.target != null)
                closedSessions + closed.target
            else closedSessions
        return copy(panes = left, focus = focus, closedSessions = sessions)
    }

    /** Records what a pane shows once it is known, like the ID of a terminal the computer opened. */
    fun setTarget(target: String?, title: String? = null, id: String): ChatPaneDeck {
        val index = panes.indexOfFirst { it.id == id }
        if (index < 0) return this
        val pane = panes[index].copy(target = target, title = title ?: panes[index].title)
        if (pane == panes[index]) return this
        return copy(panes = panes.toMutableList().apply { set(index, pane) })
    }

    /** Closes every pane that no longer passes [keep]. */
    fun retain(keep: (ChatPane) -> Boolean): ChatPaneDeck =
        panes.filterNot(keep).fold(this) { deck, pane -> deck.close(pane.id) }

    companion object {
        const val MAIN = "main"
        const val SELECTION = "selection"
    }
}

/**
 * Every chat's panes, saved between launches. Chats untouched the longest are forgotten past
 * [limit].
 */
@Serializable
data class ChatPaneArchive(
    val decks: Map<String, ChatPaneDeck> = emptyMap(),
    /** Chat IDs, least recently changed first. */
    val order: List<String> = emptyList(),
    val limit: Int = 40,
) {
    fun deck(chat: String): ChatPaneDeck = decks[chat]?.settled() ?: ChatPaneDeck()

    fun update(chat: String, change: (ChatPaneDeck) -> ChatPaneDeck): ChatPaneArchive {
        val deck = change(deck(chat))
        if (deck == decks[chat] || (decks[chat] == null && deck == ChatPaneDeck())) return this
        val order = (order - chat + chat).toMutableList()
        val decks = decks + (chat to deck)
        val dropped = mutableListOf<String>()
        while (order.size > limit) dropped += order.removeAt(0)
        return copy(decks = decks - dropped.toSet(), order = order)
    }

    fun encode(): String = WireJson.encodeToString(serializer(), this)

    companion object {
        fun decode(text: String?): ChatPaneArchive =
            text?.let { runCatching { WireJson.decodeFromString(serializer(), it) }.getOrNull() }
                ?: ChatPaneArchive()
    }
}
