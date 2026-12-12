package sh.zuse.core

import kotlin.test.*
import kotlinx.serialization.json.*

class CloudLifecycleTests {
    private fun row(state: String, desired: String? = null, project: String = "p1", name: String? = null) =
        obj(
            "workspaceId" to "w-$state-${desired.orEmpty()}".json(),
            "projectId" to project.json(),
            "chatId" to "c".json(),
            "initialSessionId" to "s".json(),
            "state" to state.json(),
            "desiredState" to desired?.json(),
            "repositoryDisplayName" to name?.json(),
            "lastActivityAt" to 1_700_000_000_000L.json(),
        )

    @Test
    fun `chats are listed by scope and named from the projects list`() {
        val rows = listOf(row("ready"), row("archived"), row("paused", "archived"), row("deleting"))
        val projects = listOf(CloudProject("p1", "web", "main", "github.com/acme/web"))
        val active = CloudClient.chats(rows, projects)
        assertEquals(1, active.size)
        assertEquals("web", active[0].repositoryName)
        assertEquals("github.com/acme/web", active[0].repositoryIdentity)
        assertEquals(1_700_000_000_000L, active[0].lastActivityAt)
        assertEquals(2, CloudClient.chats(rows, projects, CloudChatScope.Archived).size)
        assertEquals(3, CloudClient.chats(rows, projects, CloudChatScope.All).size)
        // Without the projects list a chat is never named by its raw project id.
        assertEquals(CloudChat.UNKNOWN_REPOSITORY, CloudClient.chats(rows, null)[0].repositoryName)
    }

    @Test
    fun `workspace actions follow its state`() {
        val chats = CloudClient.chats(listOf(row("ready"), row("paused"), row("paused", "ready"), row("archived")), null, CloudChatScope.All)
        assertEquals(listOf(CloudWorkspaceAction.Pause, CloudWorkspaceAction.Archive), chats[0].availableActions)
        assertEquals(listOf(CloudWorkspaceAction.Resume, CloudWorkspaceAction.Archive), chats[1].availableActions)
        assertEquals("Waking", chats[2].statusLabel)
        assertTrue(chats[2].availableActions.isEmpty())
        assertEquals(listOf(CloudWorkspaceAction.Unarchive), chats[3].availableActions)
    }

    @Test
    fun `saved history is brought up to date from the latest messages`() {
        fun message(id: String) = Message(id, "s", "user", obj("_entryId" to id.json()))
        val cached = listOf(message("a"), message("b"), message("c"))
        assertEquals(listOf("a", "b", "c2"), CloudHistory.merge(cached, listOf(message("b"), message("c2"))).map { it.id })
        assertEquals(listOf("x"), CloudHistory.merge(cached, listOf(message("x"))).map { it.id })
        assertEquals(cached, CloudHistory.merge(cached, emptyList()))
        assertTrue(CloudHistory.messages(obj("source" to "cache".json()), "s").isEmpty())
    }
}
