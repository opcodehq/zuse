package sh.zuse.core

import kotlin.test.*
import kotlinx.serialization.json.*

class ChatPanesTests {
    private fun session(id: String, title: String = id) =
        Session(id, "p", title, "claude-code", "opus", threadId = "chat")

    @Test
    fun `lists open once and one-item panes once per target`() {
        var deck = ChatPaneDeck()
        val (withFiles, files) = deck.open(ChatPaneKind.Files, title = "Files")
        deck = withFiles
        assertEquals(files.id, deck.focus)
        val (again, same) = deck.focus(ChatPaneDeck.MAIN).open(ChatPaneKind.Files, title = "Files")
        assertEquals(files.id, same.id)
        assertEquals(1, again.panes.size)
        deck = again.open(ChatPaneKind.File, "a.kt", "a.kt").first
        deck = deck.open(ChatPaneKind.File, "a.kt", "a.kt").first
        deck = deck.open(ChatPaneKind.File, "b.kt", "b.kt").first
        assertEquals(listOf("Files", "a.kt", "b.kt"), deck.panes.map { it.title })
        // Terminals are always new.
        deck = deck.open(ChatPaneKind.Terminal, title = "Terminal").first
        deck = deck.open(ChatPaneKind.Terminal, title = "Terminal").first
        assertEquals(2, deck.panes.count { it.kind == ChatPaneKind.Terminal })
        assertEquals(ChatPaneDeck.MAIN, deck.pageIds.first())
        assertEquals(ChatPaneDeck.SELECTION, deck.pageIds.last())
    }

    @Test
    fun `closing the page in front brings the one before it forward`() {
        var deck = ChatPaneDeck()
        val (first, files) = deck.open(ChatPaneKind.Files, title = "Files")
        val (second, changes) = first.open(ChatPaneKind.Changes, title = "Changes")
        deck = second.close(changes.id)
        assertEquals(files.id, deck.focus)
        deck = deck.close(files.id)
        assertEquals(ChatPaneDeck.MAIN, deck.focus)
        assertTrue(deck.panes.isEmpty())
    }

    @Test
    fun `sessions lead the panes and stay closed once closed`() {
        var deck = ChatPaneDeck().open(ChatPaneKind.Files, title = "Files").first
        deck = deck.sync(listOf(session("a", "First")), complete = false)
        assertEquals(listOf(ChatPaneKind.Session, ChatPaneKind.Files), deck.panes.map { it.kind })
        deck = deck.sync(listOf(session("a", "Renamed"), session("b")), complete = false)
        assertEquals(listOf("Renamed", "b", "Files"), deck.panes.map { it.title })
        val pane = assertNotNull(deck.paneForSession("a"))
        deck = deck.close(pane.id).sync(listOf(session("a"), session("b")), complete = true)
        assertNull(deck.paneForSession("a"))
        // Opening it again from the picker brings it back.
        deck = deck.open(ChatPaneKind.Session, "a", "a").first
        assertNotNull(deck.paneForSession("a"))
        // A session the computer no longer has closes once the list is complete.
        deck = deck.sync(listOf(session("a")), complete = true)
        assertNull(deck.paneForSession("b"))
    }

    @Test
    fun `terminals learn their target once open`() {
        val (deck, pane) = ChatPaneDeck().open(ChatPaneKind.Terminal, title = "Terminal")
        val known = deck.setTarget("t1", "zsh", pane.id)
        assertEquals("t1", known.pane(pane.id)?.target)
        assertEquals("zsh", known.pane(pane.id)?.title)
    }

    @Test
    fun `the archive survives a round trip and forgets the oldest chats`() {
        var archive = ChatPaneArchive(limit = 2)
        archive = archive.update("one") { it.open(ChatPaneKind.Files, title = "Files").first }
        archive = archive.update("two") { it.open(ChatPaneKind.Changes, title = "Changes").first }
        archive = archive.update("three") { it.open(ChatPaneKind.Terminal, title = "Terminal").first }
        assertEquals(setOf("two", "three"), archive.decks.keys)
        val decoded = ChatPaneArchive.decode(archive.encode())
        assertEquals(archive, decoded)
        assertEquals(ChatPaneKind.Changes, decoded.deck("two").panes.single().kind)
        assertTrue(archive.encode().contains("\"changes\""))
        assertEquals(ChatPaneArchive(), ChatPaneArchive.decode("not json"))
        // Looking at a chat without changing anything doesn't save it.
        assertSame(archive, archive.update("four") { it })
    }

    @Test
    fun `added sessions show inside their chat rather than in the list`() {
        val rows =
            Json.parseToJsonElement(
                    """[
                    {"id":"chat","title":"Chat","createdAt":"2026-01-01T00:00:00Z","config":{}},
                    {"id":"s2","threadId":"chat","title":"Second","createdAt":"2026-01-03T00:00:00Z","config":{}},
                    {"id":"s1","threadId":"chat","title":"First","createdAt":"2026-01-02T00:00:00Z","config":{}},
                    {"id":"gone","threadId":"chat","archived":true,"config":{}},
                    {"id":"orphan","threadId":"elsewhere","config":{}},
                    {"id":"child","parentChatId":"chat","config":{}}
                ]"""
                )
                .jsonArray
        assertEquals(listOf("chat", "orphan"), CanonicalWorkspace.listed(rows).map { it.text("id") })
        val added = CanonicalWorkspace.addedSessions(rows)
        assertEquals(listOf("orphan", "s1", "s2"), added.map { it.id })
        assertEquals("chat", added[1].threadId)
    }
}
