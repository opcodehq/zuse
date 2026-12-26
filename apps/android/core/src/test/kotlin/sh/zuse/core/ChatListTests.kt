package sh.zuse.core

import java.time.ZoneId
import java.time.ZonedDateTime
import java.util.Locale
import kotlin.test.*
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.mockwebserver.*

class ChatListTests {
    private val zone = ZoneId.of("UTC")

    private fun at(text: String) = ZonedDateTime.parse(text).toInstant().toEpochMilli()

    private fun row(
        id: String,
        project: String?,
        activity: Long?,
        place: String = "device:laptop",
        status: ChatStatus = ChatStatus.Idle,
        preview: String? = null,
        branch: String? = null,
    ) =
        ChatRow(
            "$place|$id",
            id,
            place,
            if (place == "cloud") "Zuse Cloud" else "Laptop",
            project ?: CanonicalWorkspace.PROJECTLESS,
            project,
            "Chat $id",
            preview,
            status,
            branch,
            activity,
        )

    @Test
    fun `only a request that may have reached the host is uncertain`() {
        assertFalse(RequestOutcome.uncertain(RpcRequestFailure("Invalid", "Rejected by host")))
        assertFalse(RequestOutcome.uncertain(IllegalArgumentException("Choose a project.")))
        assertTrue(RequestOutcome.uncertain(ClientException("Connection lost. Reconnect to synchronize.")))
        assertTrue(RequestOutcome.uncertain(java.io.IOException("reset")))
    }

    @Test
    fun `chats list newest first and projects follow their newest chat`() {
        val groups =
            ChatList.groups(
                listOf(
                    row("a", "web", at("2026-12-01T10:00:00Z")),
                    row("b", "api", at("2026-12-03T10:00:00Z")),
                    row("c", "web", at("2026-12-04T10:00:00Z")),
                    row("d", "api", null),
                )
            )
        assertEquals(listOf("web", "api"), groups.map { it.title })
        assertEquals(listOf("c", "a"), groups[0].rows.map { it.chatId })
        assertEquals(listOf("b", "d"), groups[1].rows.map { it.chatId })
    }

    @Test
    fun `clones of one repository are one project and repeated names read owner and repo`() {
        fun repoRow(id: String, project: String, name: String, repository: String?) =
            row(id, name, at("2026-12-0${id.last()}T10:00:00Z"))
                .copy(projectKey = project, repositoryId = repository, repository = repository)
        val groups =
            ChatList.groups(
                listOf(
                    repoRow("a1", "space-1", "zuse", "github.com/opcodehq/zuse"),
                    repoRow("b2", "space-2", "zuse", "github.com/opcodehq/zuse"),
                    repoRow("c3", "space-3", "zuse", "github.com/swarajbachu/zuse"),
                    repoRow("d4", "space-4", "notes", null),
                )
            )
        assertEquals(listOf("notes", "swarajbachu/zuse", "opcodehq/zuse"), groups.map { it.title })
        assertEquals(listOf("b2", "a1"), groups[2].rows.map { it.chatId })
        // A cloud chat joins the computer project on the same repository.
        val cloud =
            row("e5", "opcodehq/zuse", at("2026-12-09T10:00:00Z"), place = "cloud")
                .copy(repository = "https://github.com/opcodehq/zuse.git")
        val joined = ChatList.groups(listOf(repoRow("a1", "space-1", "zuse", "github.com/opcodehq/zuse"), cloud))
        assertEquals(1, joined.size)
        assertEquals("zuse", joined[0].title)
        assertEquals(listOf("e5", "a1"), joined[0].rows.map { it.chatId })
        // A full and a shallow clone have different ids but the same remote.
        val full = repoRow("a1", "space-1", "zuse", "commit:abc").copy(repository = "github.com/opcodehq/zuse")
        assertEquals(1, ChatList.groups(listOf(full, repoRow("b2", "space-2", "zuse", "github.com/opcodehq/zuse"))).size)
        // Sharing only a name is not the same repository.
        val namesake = row("f6", "zuse", at("2026-12-09T11:00:00Z"), place = "cloud").copy(repository = "github.com/other/zuse")
        assertEquals(2, ChatList.groups(listOf(repoRow("a1", "space-1", "zuse", "github.com/opcodehq/zuse"), namesake)).size)
    }

    @Test
    fun `repository spellings agree however they are written`() {
        for (spelling in
            listOf(
                "https://github.com/Acme/Web.git",
                "git@github.com:acme/web",
                "ssh://git@github.com:22/acme/web/",
                "github.com/acme/web",
            ))
            assertEquals("github.com/acme/web", RepositorySpelling.key(spelling), spelling)
        assertNull(RepositorySpelling.key("commit:abc123"))
        assertNull(RepositorySpelling.key("local:deadbeef"))
        assertNull(RepositorySpelling.key("acme/web"))
        assertEquals("Acme/Web", RepositorySpelling.ownerAndName("https://github.com/Acme/Web.git"))
        assertEquals("web", RepositorySpelling.shortName("acme/web/"))
        assertEquals(
            listOf("web", "a/zuse", "b/zuse", "zuse"),
            ChatList.projectLabels(
                listOf(
                    ProjectLabelInput("web", "github.com/acme/web"),
                    ProjectLabelInput("zuse", "github.com/a/zuse"),
                    ProjectLabelInput("Zuse", "github.com/b/zuse"),
                    ProjectLabelInput("zuse", null),
                )
            ),
        )
    }

    @Test
    fun `a long project shows six chats and the rest behind show more`() {
        val rows = (1..9).map { row("c$it", "web", at("2026-12-01T10:00:00Z") - it * 60_000L) }
        val group = ChatList.groups(rows).single()
        val preview = group.page()
        assertEquals(6, preview.rows.size)
        assertEquals("Show 3 more", preview.toggleTitle)
        // The open chat stays visible, and so does everything above it.
        val kept = group.page(keeping = "device:laptop|c8")
        assertEquals(8, kept.rows.size)
        assertEquals("Show 1 more", kept.toggleTitle)
        val all = group.page(expanded = true)
        assertEquals(9, all.rows.size)
        assertEquals("Show less", all.toggleTitle)
        assertTrue(group.page(folded = true).rows.isEmpty())
        assertNull(ChatList.groups(rows.take(6)).single().page().toggleTitle)
    }
}
