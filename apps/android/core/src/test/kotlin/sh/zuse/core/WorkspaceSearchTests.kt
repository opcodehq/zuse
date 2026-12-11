package sh.zuse.core

import java.time.Instant
import kotlin.test.*

class WorkspaceSearchTests {
    private fun zapper(id: String, name: String, purpose: String = "", status: ZapperStatus = ZapperStatus.Active, workers: List<ZapperWorker> = emptyList(), issues: List<ZapperIssue> = emptyList()) =
        Zapper(
            id,
            1,
            config = ZapperConfig(name, purpose, "home", emptyList(), ZapperModel("claude-code"), "home", 2, 2),
            status = status,
            coordinatorChatId = "c-$id",
            workers = workers,
            issues = issues,
        )

    private fun chat(id: String, title: String, project: String? = null, archived: Boolean = false, at: Long? = null) =
        ChatRow("p|$id", id, "p", "Computer", "proj", project, title, activityAt = at, archived = archived)

    @Test
    fun `search spans zappers chats issues and pull requests`() {
        val issue = ZapperIssue("i1", 7, ZapperIssueDetails("Fix the release build"), 0, 0)
        val zappers =
            listOf(
                zapper("a", "Release lead", issues = listOf(issue)),
                zapper("b", "Docs", "Keep the release notes current"),
                zapper("c", "Old release", status = ZapperStatus.Archived),
            )
        val chats = listOf(chat("1", "Release checklist"), chat("2", "Other", "release-tools"), chat("3", "Release old", archived = true))
        val pulls =
            listOf(
                PullRequestListItem(repository = "zuse/app", number = 12, title = "Bump release", url = "u12", updatedAt = Instant.ofEpochSecond(1)),
                PullRequestListItem(repository = "zuse/release", number = 4, title = "Docs", url = "u4", updatedAt = Instant.ofEpochSecond(9)),
            )
        val results = SearchResults.find(" release ", zappers, chats, pulls)
        assertEquals("release", results.needle)
        assertEquals(listOf("a", "b"), results.zappers.map { it.id })
        assertEquals(listOf("1", "2"), results.chats.map { it.chatId })
        assertEquals(listOf(7), results.issues.map { it.issue.number })
        assertEquals(listOf("u4", "u12"), results.pullRequests.map { it.url })
        assertFalse(results.isEmpty)
        assertTrue(SearchResults.find("", zappers, chats, pulls).isEmpty)
        assertTrue(results.shows(SearchScope.Chats, null))
        assertFalse(results.shows(SearchScope.Chats, SearchScope.Issues))
        assertEquals(listOf("2", "1"), SearchResults.recentChats(listOf(chat("1", "a", at = 1), chat("2", "b", at = 5), chat("3", "c", archived = true))).map { it.chatId })
    }

    @Test
    fun `threads fold under their zapper and list by rank`() {
        val workers =
            listOf(
                ZapperWorker("t1", "home", "s", "Old work"),
                ZapperWorker("t2", "home", "s", "Busy work"),
                ZapperWorker("t3", "home", "s", "Later", queuePosition = 2),
            )
        val zappers = listOf(zapper("a", "Lead", workers = workers), zapper("b", "Quiet"))
        val rank = { worker: ZapperWorker -> if (worker.chatId == "t2") ZapperThreadRank.Working else ZapperThreadRank.Idle }
        assertEquals(listOf("zapper:a", "zapper:b"), ZapperOutline.rows(zappers, emptySet(), rank).map { it.key })
        val open = ZapperOutline.rows(zappers, setOf("a", "b"), rank)
        assertEquals(listOf("zapper:a", "thread:a:t2", "thread:a:t3", "thread:a:t1", "zapper:b"), open.map { it.key })
        val head = open[0] as ZapperOutlineRow.Head
        assertTrue(head.expanded)
        assertEquals(3, head.threads)
        assertFalse((open.last() as ZapperOutlineRow.Head).expanded)
        val queued = open[2] as ZapperOutlineRow.Thread
        assertEquals(ZapperThreadRank.Queued, queued.rank)
        assertEquals("Queued · #2 in line", ZapperOutline.status(queued.worker, queued.rank))
        assertEquals("Working", ZapperOutline.status(workers[1], ZapperThreadRank.Working))
    }
}
