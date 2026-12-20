package sh.zuse.core

import java.time.Duration
import java.time.Instant

/** Which issues the Issues list starts from, before any filter. */
enum class IssueScope(val label: String) {
    /** Waiting on you, or yours to do. */
    ForYou("For you"),
    /** Owned by you. */
    AssignedToMe("Assigned to me"),
    All("All issues");

    fun includes(issue: InternIssue): Boolean =
        when (this) {
            ForYou ->
                issue.details.status == InternIssueStatus.NeedsYou || issue.details.currentOwner == InternIssueOwner.User
            AssignedToMe -> issue.details.currentOwner == InternIssueOwner.User
            All -> true
        }
}

/** Narrowing on top of a scope. An empty set means any value. */
data class IssueFilter(
    val statuses: Set<InternIssueStatus> = emptySet(),
    val priorities: Set<InternIssuePriority> = emptySet(),
    val interns: Set<String> = emptySet(),
) {
    /** How many kinds of filter are on. */
    val activeCount: Int
        get() = listOf(statuses.isNotEmpty(), priorities.isNotEmpty(), interns.isNotEmpty()).count { it }

    val isEmpty: Boolean
        get() = activeCount == 0

    fun includes(entry: IssueEntry): Boolean =
        (statuses.isEmpty() || entry.issue.details.status in statuses) &&
            (priorities.isEmpty() || entry.issue.details.priority in priorities) &&
            (interns.isEmpty() || entry.internID in interns)
}

/** One issue and the Intern it belongs to. */
data class IssueEntry(val internID: String, val issue: InternIssue) {
    val id: String
        get() = internID + "/" + issue.id
}

/** Issues sharing a status, in board order. */
data class IssueSection(val status: InternIssueStatus, val entries: List<IssueEntry>) {
    val id: String
        get() = status.wire

    /** Finished work starts folded away. */
    val collapsedByDefault: Boolean
        get() = status.terminal
}

object IssueBoard {
    /** Every issue across [interns], keeping each Intern's own order. */
    fun entries(interns: List<Intern>): List<IssueEntry> =
        interns.flatMap { intern -> intern.issues.map { IssueEntry(intern.id, it) } }

    /**
     * Issues in [scope] that pass [filter], grouped in board order. Within a status: higher priority
     * first, then the most recently updated. Empty statuses are left out.
     */
    fun sections(entries: List<IssueEntry>, scope: IssueScope = IssueScope.All, filter: IssueFilter = IssueFilter()):
        List<IssueSection> {
        val visible = entries.filter { scope.includes(it.issue) && filter.includes(it) }
        return InternIssueStatus.board.mapNotNull { status ->
            val group =
                visible
                    .filter { it.issue.details.status == status }
                    .sortedWith(
                        compareBy<IssueEntry> { it.issue.details.priority.ordinal }
                            .thenByDescending { it.issue.updatedAt }
                            .thenByDescending { it.issue.number }
                    )
            if (group.isEmpty()) null else IssueSection(status, group)
        }
    }

    /** How many open issues each scope would show, for the scope picker. */
    fun counts(entries: List<IssueEntry>): Map<IssueScope, Int> =
        IssueScope.entries.associateWith { scope ->
            entries.count { scope.includes(it.issue) && !it.issue.details.status.terminal }
        }

    /**
     * The statuses someone can move an issue to by hand, plus its current one when that's a state only
     * the Intern sets (waiting on you, blocked).
     */
    fun choosableStatuses(current: InternIssueStatus): List<InternIssueStatus> {
        val manual =
            listOf(
                InternIssueStatus.Backlog,
                InternIssueStatus.Todo,
                InternIssueStatus.InProgress,
                InternIssueStatus.InReview,
                InternIssueStatus.Done,
                InternIssueStatus.Canceled,
            )
        return if (current in manual) manual else listOf(current) + manual
    }

    /** Details after moving an issue to [status]. Moving on from a question hands it back to the Intern. */
    fun movingTo(details: InternIssueDetails, status: InternIssueStatus): InternIssueDetails {
        var next = details.copy(status = status)
        if (
            details.status == InternIssueStatus.NeedsYou &&
                status != InternIssueStatus.NeedsYou &&
                details.currentOwner == InternIssueOwner.User
        ) {
            next = next.copy(owner = InternIssueOwner.Intern)
        }
        return next
    }

    /** Details after handing an issue to [owner]; `null` clears it. */
    fun owner(details: InternIssueDetails, owner: InternIssueOwner?): InternIssueDetails =
        // `assigned` predates owners and meant the Intern; keep it in step for older readers.
        details.copy(owner = owner, assigned = owner == InternIssueOwner.Intern)
}

/** Short times for lists, as in a message list: now, 9m, 3h, 2d, 1w, 4mo, 1y. */
object CompactTime {
    fun label(date: Instant, now: Instant = Instant.now()): String {
        val seconds = maxOf(0L, Duration.between(date, now).seconds)
        return when {
            seconds < 60 -> "now"
            seconds < 3600 -> "${seconds / 60}m"
            seconds < 86_400 -> "${seconds / 3600}h"
            seconds < 604_800 -> "${seconds / 86_400}d"
            seconds < 86_400L * 60 -> "${seconds / 604_800}w"
            seconds < 86_400L * 365 -> "${seconds / (86_400L * 30)}mo"
            else -> "${seconds / (86_400L * 365)}y"
        }
    }

    /** The same label from Unix milliseconds. */
    fun label(milliseconds: Long, now: Instant = Instant.now()): String = label(Instant.ofEpochMilli(milliseconds), now)
}
