package sh.zuse.core

/**
 * Where an Intern thread sits in its lists: working, then waiting on the user, then queued, then idle.
 * Mirrors `ThreadRank` in `crates/protocol/src/presentation/intern_panel.rs`.
 */
enum class InternThreadRank(val label: String) {
    Working("Working"),
    NeedsYou("Needs you"),
    Queued("Queued"),
    Idle("Idle"),
}

/** A chat's live run state from `WatchSessions`. */
enum class InternRunStatus(val wire: String) {
    Idle("idle"),
    Working("working"),
    AwaitingInput("awaitingInput"),
    Errored("errored");

    companion object {
        /** Rows older than this are left behind by a crashed host and mean nothing. */
        const val STALE_AFTER_MILLIS = 45_000L

        fun wire(value: String?): InternRunStatus? = entries.firstOrNull { it.wire == value }
    }
}

/** Something that really waits on the user. Reports are the Intern's inbox, not this. */
sealed interface InternNeedsYouItem {
    data class Decision(val decision: InternDecision) : InternNeedsYouItem

    data class Issue(val issueId: String, val code: String, val title: String, val question: String?) :
        InternNeedsYouItem

    val id: String
        get() =
            when (this) {
                is Decision -> "decision:" + decision.id
                is Issue -> "issue:$issueId"
            }

    val label: String
        get() =
            when (this) {
                is Decision -> decision.question
                is Issue -> code + " · " + (question ?: title)
            }
}

/** Chats this Intern owns now: its coordinator, earlier coordinators and its workers. */
val Intern.memberChatIDs: Set<String>
    get() = (listOf(coordinatorChatId) + previousCoordinatorChats + workers.map { it.chatId }).toSet()

/** Open decisions plus issues handed to the user. */
val Intern.needsYouCount: Int
    get() = decisions.count { it.answer == null } + issues.count { it.details.status == InternIssueStatus.NeedsYou }

/** Issues owned by the user (with their latest question) first, then unanswered decisions. */
val Intern.needsYouItems: List<InternNeedsYouItem>
    get() {
        val asked =
            issues
                .filter {
                    it.details.status == InternIssueStatus.NeedsYou && it.details.currentOwner == InternIssueOwner.User
                }
                .map { issue ->
                    val question = issue.activity.lastOrNull { it.kind == "question" && it.text.isNotBlank() }
                    InternNeedsYouItem.Issue(issue.id, issue.code, issue.details.title, question?.text?.trim())
                }
        return asked + decisions.filter { it.answer == null }.map { InternNeedsYouItem.Decision(it) }
    }

/**
 * Threads by rank, newest first within a rank. The engine appends new workers, so newest first is
 * their reverse; a queued thread ranks as queued whatever its chat says.
 */
fun Intern.orderedThreads(rank: (InternWorker) -> InternThreadRank): List<InternWorker> =
    workers.reversed().sortedBy { if (it.queued) InternThreadRank.Queued else rank(it) }

/**
 * Threads this Intern started that left `workers` but are still linked to an issue: newest issue
 * first, latest thread first within an issue.
 */
val Intern.finishedThreads: List<String>
    get() {
        val finished = mutableListOf<String>()
        for (issue in issues.reversed()) {
            for (id in issue.threads.reversed()) {
                if (InternMembership.isThreadID(id) && workers.none { it.chatId == id } && id !in finished) {
                    finished += id
                }
            }
        }
        return finished
    }

/**
 * The issue a thread is working on: one it owns or is linked to, open issues before closed ones, then
 * the most recently updated.
 */
fun Intern.issue(forThread: String): InternIssue? =
    issues
        .filter { (it.details.owner as? InternIssueOwner.Thread)?.chatId == forThread || forThread in it.threads }
        .maxWithOrNull(compareBy<InternIssue>({ !it.details.status.terminal }, { it.updatedAt }))

/** The queued worker that owns [issue], if any; that issue reads as Queued. */
fun Intern.queuedWorker(issue: InternIssue): InternWorker? {
    val chatId = (issue.details.owner as? InternIssueOwner.Thread)?.chatId ?: return null
    return workers.firstOrNull { it.chatId == chatId && it.queued }
}

fun Intern.issueStatusLabel(issue: InternIssue): String =
    if (queuedWorker(issue) != null) "Queued" else issue.details.status.label

/** Issues grouped in board order, each group by priority then number. */
fun Intern.issueBoard(includeClosed: Boolean = true): List<Pair<InternIssueStatus, List<InternIssue>>> =
    InternIssueStatus.board.mapNotNull { status ->
        if (!includeClosed && status.terminal) return@mapNotNull null
        val group =
            issues
                .filter { it.details.status == status }
                .sortedWith(compareBy<InternIssue> { it.details.priority.ordinal }.thenByDescending { it.number })
        if (group.isEmpty()) null else status to group
    }

val Intern.defaultAvatar: InternAvatar
    get() = InternMascots.defaultAvatar(id)

val Intern.avatar: InternAvatar
    get() = config.avatar ?: defaultAvatar

object InternMembership {
    fun isThreadID(id: String): Boolean = InternProtocol.workerPrefixes.any { id.startsWith(it) }

    /**
     * Whether a chat stays out of project lists: owned by an Intern now (as coordinator, earlier
     * coordinator or worker, or a side chat of one), or a thread an Intern started. Threads an Intern
     * adopted keep their own id and rejoin their project on release.
     */
    fun keepsChat(id: String, parentChatId: String? = null, members: Set<String>): Boolean =
        listOfNotNull(id, parentChatId).any { it in members || isThreadID(it) }

    fun members(interns: List<Intern>): Set<String> = interns.flatMapTo(mutableSetOf()) { it.memberChatIDs }

    /** The rank of a chat from its live session status (`null` when stale or absent). */
    fun rank(status: InternRunStatus?): InternThreadRank =
        when (status) {
            InternRunStatus.Working -> InternThreadRank.Working
            InternRunStatus.AwaitingInput,
            InternRunStatus.Errored -> InternThreadRank.NeedsYou
            InternRunStatus.Idle,
            null -> InternThreadRank.Idle
        }
}

object InternDrive {
    /** Documents worth listing: non-empty, and instructions only once someone edited them. */
    fun isDocument(file: InternFile): Boolean =
        (file.path != "INSTRUCTIONS.md" || file.version > 1) && file.content.isNotBlank()

    /** The newest version of each path, in a stable reading order. */
    fun latest(files: List<InternFile>): List<InternFile> {
        val newest = mutableMapOf<String, InternFile>()
        for (file in files) if ((newest[file.path]?.version ?: 0) < file.version) newest[file.path] = file
        val order = listOf("INSTRUCTIONS.md", "DIGEST.md", "NOTES.md", "WORKERS.md")
        fun rank(path: String) = order.indexOf(path).let { if (it < 0) order.size else it }
        return newest.values.sortedWith(compareBy<InternFile>({ rank(it.path) }, { it.path }))
    }

    fun title(path: String): String =
        when (path) {
            "INSTRUCTIONS.md" -> "Instructions"
            "WORKERS.md" -> "Thread rules"
            "NOTES.md" -> "Notes"
            "DIGEST.md" -> "Digest"
            else -> {
                val name = path.substringAfterLast('/')
                val stem = if (name.lastIndexOf('.') > 0) path.dropLast(name.length - name.lastIndexOf('.')) else path
                stem.replace("_", " ")
            }
        }

    /** The first line of body text, without Markdown marks; a heading only when there is no body. */
    fun preview(content: String): String {
        val lines =
            content.lines().map { it.trim() }.filter { it.isNotEmpty() && !it.startsWith("|") && !it.startsWith("```") }
        val line = lines.firstOrNull { !it.startsWith("#") } ?: lines.firstOrNull() ?: ""
        return line.trim('#', '>', '-', '*', ' ').replace("**", "").replace("`", "")
    }
}

/** How the Overview names a report. */
val InternEvent.title: String
    get() =
        when (kind) {
            "settled" -> "Thread finished a turn"
            "needsInput" -> "Thread needs input"
            "failed" -> "Thread failed"
            "interrupted" -> "Thread was interrupted"
            "deliveryPending" -> "Message waiting to deliver"
            "bindingPending" -> "Waiting for the thread’s computer"
            "pullRequest" -> "Pull request linked"
            "issueChanged" -> "Issue updated"
            else -> if (workerChatId.isEmpty()) "Update" else "Thread update"
        }

/** The issue an issue event is about (`ZAP-3: …` summaries), when it names one. */
val InternEvent.issueCode: String?
    get() {
        val code = summary.substringBefore(":")
        if (!code.startsWith("ZAP-") || code.drop(4).toIntOrNull() == null) return null
        return code
    }
