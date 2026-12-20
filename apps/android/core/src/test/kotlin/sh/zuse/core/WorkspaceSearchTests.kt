package sh.zuse.core

import java.time.Instant
import kotlin.test.*

class WorkspaceSearchTests {
    private fun intern(id: String, name: String, purpose: String = "", status: InternStatus = InternStatus.Active, workers: List<InternWorker> = emptyList(), issues: List<InternIssue> = emptyList()) =
        Intern(
            id,
            1,
            config = InternConfig(name, purpose, "home", emptyList(), InternModel("claude-code"), "home", 2, 2),
            status = status,
            coordinatorChatId = "c-$id",
            workers = workers,
            issues = issues,
        )

    private fun chat(id: String, title: String, project: String? = null, archived: Boolean = false, at: Long? = null) =
        ChatRow("p|$id", id, "p", "Computer", "proj", project, title, activityAt = at, archived = archived)

    @Test
    fun `search spans interns chats issues and pull requests`() {
        val issue = InternIssue("i1", 7, InternIssueDetails("Fix the release build"), 0, 0)
        val interns =
            listOf(
                intern("a", "Release lead", issues = listOf(issue)),
                intern("b", "Docs", "Keep the release notes current"),
                intern("c", "Old release", status = InternStatus.Archived),
            )
        val chats = listOf(chat("1", "Release checklist"), chat("2", "Other", "release-tools"), chat("3", "Release old", archived = true))
        val pulls =
            listOf(
                PullRequestListItem(repository = "zuse/app", number = 12, title = "Bump release", url = "u12", updatedAt = Instant.ofEpochSecond(1)),
                PullRequestListItem(repository = "zuse/release", number = 4, title = "Docs", url = "u4", updatedAt = Instant.ofEpochSecond(9)),
            )
        val results = SearchResults.find(" release ", interns, chats, pulls)
        assertEquals("release", results.needle)
        assertEquals(listOf("a", "b"), results.interns.map { it.id })
        assertEquals(listOf("1", "2"), results.chats.map { it.chatId })
        assertEquals(listOf(7), results.issues.map { it.issue.number })
        assertEquals(listOf("u4", "u12"), results.pullRequests.map { it.url })
        assertFalse(results.isEmpty)
        assertTrue(SearchResults.find("", interns, chats, pulls).isEmpty)
        assertTrue(results.shows(SearchScope.Chats, null))
        assertFalse(results.shows(SearchScope.Chats, SearchScope.Issues))
        assertEquals(listOf("2", "1"), SearchResults.recentChats(listOf(chat("1", "a", at = 1), chat("2", "b", at = 5), chat("3", "c", archived = true))).map { it.chatId })
    }

    @Test
    fun `threads fold under their intern and list by rank`() {
        val workers =
            listOf(
                InternWorker("t1", "home", "s", "Old work"),
                InternWorker("t2", "home", "s", "Busy work"),
                InternWorker("t3", "home", "s", "Later", queuePosition = 2),
            )
        val interns = listOf(intern("a", "Lead", workers = workers), intern("b", "Quiet"))
        val rank = { worker: InternWorker -> if (worker.chatId == "t2") InternThreadRank.Working else InternThreadRank.Idle }
        assertEquals(listOf("intern:a", "intern:b"), InternOutline.rows(interns, emptySet(), rank).map { it.key })
        val open = InternOutline.rows(interns, setOf("a", "b"), rank)
        assertEquals(listOf("intern:a", "thread:a:t2", "thread:a:t3", "thread:a:t1", "intern:b"), open.map { it.key })
        val head = open[0] as InternOutlineRow.Head
        assertTrue(head.expanded)
        assertEquals(3, head.threads)
        assertFalse((open.last() as InternOutlineRow.Head).expanded)
        val queued = open[2] as InternOutlineRow.Thread
        assertEquals(InternThreadRank.Queued, queued.rank)
        assertEquals("Queued · #2 in line", InternOutline.status(queued.worker, queued.rank))
        assertEquals("Working", InternOutline.status(workers[1], InternThreadRank.Working))
    }
}
