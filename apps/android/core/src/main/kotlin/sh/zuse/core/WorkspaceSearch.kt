package sh.zuse.core

/** The kinds a search can narrow to. */
enum class SearchScope(val label: String) {
    Interns("Interns"),
    Chats("Chats"),
    Issues("Issues"),
    PullRequests("Pull requests"),
}

/** What a search finds across every computer and Zuse Cloud, grouped by kind. */
data class SearchResults(
    val needle: String,
    val interns: List<Intern>,
    val chats: List<ChatRow>,
    val issues: List<IssueEntry>,
    val pullRequests: List<PullRequestListItem>,
) {
    val isEmpty: Boolean
        get() = interns.isEmpty() && chats.isEmpty() && issues.isEmpty() && pullRequests.isEmpty()

    /** Whether a group shows under [scope]; no scope shows every kind. */
    fun shows(kind: SearchScope, scope: SearchScope?) = scope == null || scope == kind

    companion object {
        /** Most rows a group lists before you type. */
        const val RECENT_LIMIT = 8

        /**
         * Matches [query] against Intern names and purposes, chat titles and projects, issue titles
         * and codes, and pull request titles and `owner/repo#number`. Archived chats and Interns
         * stay out; pull requests are newest first.
         */
        fun find(
            query: String,
            interns: List<Intern>,
            chats: List<ChatRow>,
            pullRequests: Collection<PullRequestListItem>,
        ): SearchResults {
            val needle = query.trim()
            fun matches(text: String?) = needle.isNotEmpty() && text != null && text.contains(needle, true)
            return SearchResults(
                needle,
                interns.filter {
                    it.status != InternStatus.Archived && (matches(it.config.name) || matches(it.config.purpose))
                },
                chats
                    .filter { !it.archived && (matches(it.title) || matches(it.projectName)) }
                    .distinctBy { it.key },
                IssueBoard.entries(interns).filter {
                    matches(it.issue.details.title) || matches(it.issue.code)
                },
                pullRequests
                    .filter { matches(it.title) || matches("${it.repository}#${it.number}") }
                    .sortedByDescending { it.updatedAt },
            )
        }

        /** Your recent chats before you type: newest first, archived left out. */
        fun recentChats(chats: List<ChatRow>, limit: Int = RECENT_LIMIT): List<ChatRow> =
            chats
                .filter { !it.archived }
                .distinctBy { it.key }
                .sortedByDescending { it.activityAt ?: 0 }
                .take(limit)
    }
}

/** One row of the Interns outline: an Intern, or one of its threads folded under it. */
sealed interface InternOutlineRow {
    val key: String

    data class Head(val intern: Intern, val threads: Int, val expanded: Boolean) : InternOutlineRow {
        override val key: String
            get() = "intern:${intern.id}"
    }

    data class Thread(val intern: Intern, val worker: InternWorker, val rank: InternThreadRank) : InternOutlineRow {
        override val key: String
            get() = "thread:${intern.id}:${worker.chatId}"
    }
}

object InternOutline {
    /**
     * Every Intern with its threads listed under it while it is unfolded ([expanded] holds the
     * unfolded Interns' IDs). Threads go working, waiting, queued, then idle, newest first within
     * each.
     */
    fun rows(
        interns: List<Intern>,
        expanded: Set<String>,
        rank: (InternWorker) -> InternThreadRank,
    ): List<InternOutlineRow> =
        interns.flatMap { intern ->
            val open = intern.id in expanded && intern.workers.isNotEmpty()
            listOf(InternOutlineRow.Head(intern, intern.workers.size, open)) +
                if (!open) emptyList()
                else
                    intern.orderedThreads(rank).map {
                        InternOutlineRow.Thread(intern, it, if (it.queued) InternThreadRank.Queued else rank(it))
                    }
        }

    /** "Queued · starts next", "Queued · #3 in line", or how the thread is doing. */
    fun status(worker: InternWorker, rank: InternThreadRank): String {
        val position = worker.queuePosition ?: return rank.label
        return if (position == 1) "Queued · starts next" else "Queued · #$position in line"
    }
}
