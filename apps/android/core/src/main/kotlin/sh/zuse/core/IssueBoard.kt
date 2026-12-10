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

    fun includes(issue: ZapperIssue): Boolean =
        when (this) {
            ForYou ->
                issue.details.status == ZapperIssueStatus.NeedsYou || issue.details.currentOwner == ZapperIssueOwner.User
            AssignedToMe -> issue.details.currentOwner == ZapperIssueOwner.User
            All -> true
        }
}

/** Narrowing on top of a scope. An empty set means any value. */
data class IssueFilter(
    val statuses: Set<ZapperIssueStatus> = emptySet(),
    val priorities: Set<ZapperIssuePriority> = emptySet(),
    val zappers: Set<String> = emptySet(),
) {
    /** How many kinds of filter are on. */
    val activeCount: Int
        get() = listOf(statuses.isNotEmpty(), priorities.isNotEmpty(), zappers.isNotEmpty()).count { it }

    val isEmpty: Boolean
        get() = activeCount == 0

    fun includes(entry: IssueEntry): Boolean =
        (statuses.isEmpty() || entry.issue.details.status in statuses) &&
            (priorities.isEmpty() || entry.issue.details.priority in priorities) &&
            (zappers.isEmpty() || entry.zapperID in zappers)
}

/** One issue and the Zapper it belongs to. */
data class IssueEntry(val zapperID: String, val issue: ZapperIssue) {
    val id: String
        get() = zapperID + "/" + issue.id
}

/** Issues sharing a status, in board order. */
data class IssueSection(val status: ZapperIssueStatus, val entries: List<IssueEntry>) {
    val id: String
        get() = status.wire

    /** Finished work starts folded away. */
    val collapsedByDefault: Boolean
        get() = status.terminal
}

object IssueBoard {
    /** Every issue across [zappers], keeping each Zapper's own order. */
    fun entries(zappers: List<Zapper>): List<IssueEntry> =
        zappers.flatMap { zapper -> zapper.issues.map { IssueEntry(zapper.id, it) } }

    /**
     * Issues in [scope] that pass [filter], grouped in board order. Within a status: higher priority
     * first, then the most recently updated. Empty statuses are left out.
     */
    fun sections(entries: List<IssueEntry>, scope: IssueScope = IssueScope.All, filter: IssueFilter = IssueFilter()):
        List<IssueSection> {
        val visible = entries.filter { scope.includes(it.issue) && filter.includes(it) }
        return ZapperIssueStatus.board.mapNotNull { status ->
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
     * the Zapper sets (waiting on you, blocked).
     */
    fun choosableStatuses(current: ZapperIssueStatus): List<ZapperIssueStatus> {
        val manual =
            listOf(
                ZapperIssueStatus.Backlog,
                ZapperIssueStatus.Todo,
                ZapperIssueStatus.InProgress,
                ZapperIssueStatus.InReview,
                ZapperIssueStatus.Done,
                ZapperIssueStatus.Canceled,
            )
        return if (current in manual) manual else listOf(current) + manual
    }

    /** Details after moving an issue to [status]. Moving on from a question hands it back to the Zapper. */
    fun movingTo(details: ZapperIssueDetails, status: ZapperIssueStatus): ZapperIssueDetails {
        var next = details.copy(status = status)
        if (
            details.status == ZapperIssueStatus.NeedsYou &&
                status != ZapperIssueStatus.NeedsYou &&
                details.currentOwner == ZapperIssueOwner.User
        ) {
            next = next.copy(owner = ZapperIssueOwner.Zapper)
        }
        return next
    }

    /** Details after handing an issue to [owner]; `null` clears it. */
    fun owner(details: ZapperIssueDetails, owner: ZapperIssueOwner?): ZapperIssueDetails =
        // `assigned` predates owners and meant the Zapper; keep it in step for older readers.
        details.copy(owner = owner, assigned = owner == ZapperIssueOwner.Zapper)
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
