package sh.zuse.core

/** The kinds a search can narrow to. */
enum class SearchScope(val label: String) {
    Zappers("Zappers"),
    Chats("Chats"),
    Issues("Issues"),
    PullRequests("Pull requests"),
}

/** What a search finds across every computer and Zuse Cloud, grouped by kind. */
data class SearchResults(
    val needle: String,
    val zappers: List<Zapper>,
    val chats: List<ChatRow>,
    val issues: List<IssueEntry>,
    val pullRequests: List<PullRequestListItem>,
) {
    val isEmpty: Boolean
        get() = zappers.isEmpty() && chats.isEmpty() && issues.isEmpty() && pullRequests.isEmpty()

    /** Whether a group shows under [scope]; no scope shows every kind. */
    fun shows(kind: SearchScope, scope: SearchScope?) = scope == null || scope == kind

    companion object {
        /** Most rows a group lists before you type. */
        const val RECENT_LIMIT = 8

        /**
         * Matches [query] against Zapper names and purposes, chat titles and projects, issue titles
         * and codes, and pull request titles and `owner/repo#number`. Archived chats and Zappers
         * stay out; pull requests are newest first.
         */
        fun find(
            query: String,
            zappers: List<Zapper>,
            chats: List<ChatRow>,
            pullRequests: Collection<PullRequestListItem>,
        ): SearchResults {
            val needle = query.trim()
            fun matches(text: String?) = needle.isNotEmpty() && text != null && text.contains(needle, true)
            return SearchResults(
                needle,
                zappers.filter {
                    it.status != ZapperStatus.Archived && (matches(it.config.name) || matches(it.config.purpose))
                },
                chats
                    .filter { !it.archived && (matches(it.title) || matches(it.projectName)) }
                    .distinctBy { it.key },
                IssueBoard.entries(zappers).filter {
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

/** One row of the Zappers outline: a Zapper, or one of its threads folded under it. */
sealed interface ZapperOutlineRow {
    val key: String

    data class Head(val zapper: Zapper, val threads: Int, val expanded: Boolean) : ZapperOutlineRow {
        override val key: String
            get() = "zapper:${zapper.id}"
    }

    data class Thread(val zapper: Zapper, val worker: ZapperWorker, val rank: ZapperThreadRank) : ZapperOutlineRow {
        override val key: String
            get() = "thread:${zapper.id}:${worker.chatId}"
    }
}

object ZapperOutline {
    /**
     * Every Zapper with its threads listed under it while it is unfolded ([expanded] holds the
     * unfolded Zappers' IDs). Threads go working, waiting, queued, then idle, newest first within
     * each.
     */
    fun rows(
        zappers: List<Zapper>,
        expanded: Set<String>,
        rank: (ZapperWorker) -> ZapperThreadRank,
    ): List<ZapperOutlineRow> =
        zappers.flatMap { zapper ->
            val open = zapper.id in expanded && zapper.workers.isNotEmpty()
            listOf(ZapperOutlineRow.Head(zapper, zapper.workers.size, open)) +
                if (!open) emptyList()
                else
                    zapper.orderedThreads(rank).map {
                        ZapperOutlineRow.Thread(zapper, it, if (it.queued) ZapperThreadRank.Queued else rank(it))
                    }
        }

    /** "Queued · starts next", "Queued · #3 in line", or how the thread is doing. */
    fun status(worker: ZapperWorker, rank: ZapperThreadRank): String {
        val position = worker.queuePosition ?: return rank.label
        return if (position == 1) "Queued · starts next" else "Queued · #$position in line"
    }
}
