package sh.zuse.core

import java.time.Duration
import java.time.Instant

// Presentation rules shared by the pull request screens. They follow the desktop app and
// `change_request_assessment.rs`: missing metadata never reads as ready or passing.

/** Why an open pull request can't merge as it stands, in the order people should fix them. */
enum class PullRequestBlocker(val label: String) {
    Conflicts("Merge conflicts"),
    FailingChecks("CI failing"),
    ChangesRequested("Changes requested"),
    PendingChecks("Waiting on checks"),
    UnknownStatus("Merge status unknown");

    fun explanation(base: String): String {
        val target = base.ifEmpty { "the base branch" }
        return when (this) {
            Conflicts -> "This branch has conflicts with $target. Resolve them, then merge."
            FailingChecks -> "Some checks are failing. Fix them before merging."
            ChangesRequested -> "A reviewer requested changes. Address them before merging."
            PendingChecks -> "Checks are still running. You can merge once they pass."
            UnknownStatus -> "GitHub hasn’t worked out whether this can merge yet. Pull to refresh in a moment."
        }
    }
}

/** What the Merge button can do right now. */
sealed interface PullRequestMergeGate {
    data object Ready : PullRequestMergeGate

    data class Blocked(val blocker: PullRequestBlocker) : PullRequestMergeGate

    data object Draft : PullRequestMergeGate

    data object Merged : PullRequestMergeGate

    data object Closed : PullRequestMergeGate

    val canMerge: Boolean
        get() = this == Ready

    companion object {
        fun of(detail: PullRequestDetail): PullRequestMergeGate {
            when (detail.state) {
                PullRequestState.Merged -> return Merged
                PullRequestState.Closed -> return Closed
                PullRequestState.Open -> {}
            }
            if (detail.isDraft) return Draft
            if (detail.mergeability == PullRequestMergeability.Conflicting) return Blocked(PullRequestBlocker.Conflicts)
            val ci = detail.effectiveCI.state
            if (ci == PullRequestCIState.Failed) return Blocked(PullRequestBlocker.FailingChecks)
            if (detail.reviewDecision == PullRequestReviewDecision.ChangesRequested)
                return Blocked(PullRequestBlocker.ChangesRequested)
            if (ci == PullRequestCIState.Pending) return Blocked(PullRequestBlocker.PendingChecks)
            if (
                detail.mergeability != PullRequestMergeability.Mergeable ||
                    ci == PullRequestCIState.Unknown ||
                    !PullRequestCommands.validHead(detail.headRefOid)
            )
                return Blocked(PullRequestBlocker.UnknownStatus)
            return Ready
        }

        /** Arming auto-merge only makes sense while GitHub is waiting on something it can resolve. */
        fun offersAutoMerge(detail: PullRequestDetail): Boolean {
            if (
                !detail.isOpen ||
                    detail.isDraft ||
                    detail.autoMergeMethod != null ||
                    !PullRequestCommands.validHead(detail.headRefOid) ||
                    detail.mergeability == PullRequestMergeability.Conflicting
            )
                return false
            val gate = of(detail) as? Blocked ?: return false
            return gate.blocker in
                setOf(PullRequestBlocker.PendingChecks, PullRequestBlocker.FailingChecks, PullRequestBlocker.ChangesRequested)
        }
    }
}

/**
 * Board sections, in display order (`PullRequestGroup` on desktop), plus "Ready to merge" for open
 * pull requests with nothing left to do.
 */
enum class PullRequestSection(val label: String) {
    Attention("Needs attention"),
    Ready("Ready to merge"),
    Review("Awaiting review"),
    Approved("Approved"),
    Drafts("Drafts"),
    Merged("Merged"),
    Closed("Closed");

    companion object {
        fun of(item: PullRequestListItem): PullRequestSection {
            when (item.state) {
                PullRequestState.Merged -> return Merged
                PullRequestState.Closed -> return Closed
                PullRequestState.Open -> {}
            }
            if (item.isDraft) return Drafts
            val blocked =
                item.ci.state == PullRequestCIState.Failed ||
                    item.reviewDecision == PullRequestReviewDecision.ChangesRequested ||
                    item.mergeability == PullRequestMergeability.Conflicting
            if (blocked || item.viewerReviewRequested == true) return Attention
            val checksClear =
                item.ci.state in setOf(PullRequestCIState.Passed, PullRequestCIState.NoChecks, PullRequestCIState.Skipped)
            if (
                item.mergeability == PullRequestMergeability.Mergeable &&
                    checksClear &&
                    item.reviewDecision != PullRequestReviewDecision.ReviewRequired
            )
                return Ready
            return if (item.reviewDecision == PullRequestReviewDecision.Approved) Approved else Review
        }

        /** Non-empty sections in display order; rows keep the listing's order. */
        fun group(items: List<PullRequestListItem>): List<Pair<PullRequestSection, List<PullRequestListItem>>> {
            val grouped = items.groupBy(::of)
            return entries.mapNotNull { section -> grouped[section]?.let { section to it } }
        }
    }
}

/** A one-line reason a row sits where it does, shown under "Needs attention". */
object PullRequestRowStatus {
    fun attention(item: PullRequestListItem): String? {
        if (item.state != PullRequestState.Open || item.isDraft) return null
        return when {
            item.mergeability == PullRequestMergeability.Conflicting -> "Conflicts"
            item.ci.state == PullRequestCIState.Failed -> "CI failing"
            item.reviewDecision == PullRequestReviewDecision.ChangesRequested -> "Changes requested"
            item.viewerReviewRequested == true -> "Review requested"
            else -> null
        }
    }
}

/** Check counts and the summary line ("All 8 passed", "1 failing, 2 running, 5 passed"). */
data class PullRequestChecks(val failed: Int, val pending: Int, val passed: Int, val skipped: Int) {
    val total: Int
        get() = failed + pending + passed + skipped

    companion object {
        fun of(checks: List<PullRequestCheck>): PullRequestChecks {
            val outcomes = checks.groupingBy { it.outcome }.eachCount()
            return PullRequestChecks(
                outcomes[PullRequestCheckOutcome.Failed] ?: 0,
                outcomes[PullRequestCheckOutcome.Pending] ?: 0,
                outcomes[PullRequestCheckOutcome.Passed] ?: 0,
                outcomes[PullRequestCheckOutcome.Skipped] ?: 0,
            )
        }

        /** `ChangeRequestCi::from_checks`. */
        fun rollup(checks: List<PullRequestCheck>): PullRequestCI {
            val counts = of(checks)
            val state =
                when {
                    checks.isEmpty() -> PullRequestCIState.NoChecks
                    counts.failed > 0 -> PullRequestCIState.Failed
                    counts.pending > 0 -> PullRequestCIState.Pending
                    counts.passed == 0 -> PullRequestCIState.Skipped
                    else -> PullRequestCIState.Passed
                }
            return PullRequestCI(state, checks.size)
        }

        fun summary(detail: PullRequestDetail): String {
            val counts = of(detail.checks)
            if (counts.total == 0)
                return when (detail.effectiveCI.state) {
                    PullRequestCIState.NoChecks -> "No checks"
                    PullRequestCIState.Unknown -> "Unavailable"
                    PullRequestCIState.Passed -> "Passed"
                    PullRequestCIState.Pending -> "Running"
                    PullRequestCIState.Failed -> "Failing"
                    PullRequestCIState.Skipped -> "Skipped"
                }
            if (counts.failed == 0 && counts.pending == 0)
                return if (counts.passed == 0) "${counts.skipped} skipped" else "${counts.passed + counts.skipped} passed"
            return buildList {
                    if (counts.failed > 0) add("${counts.failed} failing")
                    if (counts.pending > 0) add("${counts.pending} running")
                    if (counts.passed > 0) add("${counts.passed} passed")
                }
                .joinToString(", ")
        }

        /** Failing first, then running, then the rest by name. */
        fun ordered(checks: List<PullRequestCheck>): List<PullRequestCheck> {
            fun rank(outcome: PullRequestCheckOutcome) =
                when (outcome) {
                    PullRequestCheckOutcome.Failed -> 0
                    PullRequestCheckOutcome.Pending -> 1
                    PullRequestCheckOutcome.Passed -> 2
                    PullRequestCheckOutcome.Skipped -> 3
                }
            return checks.sortedWith(
                compareBy<PullRequestCheck> { rank(it.outcome) }.thenBy(String.CASE_INSENSITIVE_ORDER) { it.title }
            )
        }

        fun label(outcome: PullRequestCheckOutcome, raw: String): String =
            when (outcome) {
                PullRequestCheckOutcome.Passed -> "Passed"
                PullRequestCheckOutcome.Failed ->
                    when (raw) {
                        "CANCELLED" -> "Cancelled"
                        "TIMED_OUT" -> "Timed out"
                        "ACTION_REQUIRED" -> "Action required"
                        else -> "Failed"
                    }
                PullRequestCheckOutcome.Skipped -> if (raw == "NEUTRAL") "Neutral" else "Skipped"
                PullRequestCheckOutcome.Pending ->
                    when (raw) {
                        "QUEUED",
                        "WAITING",
                        "REQUESTED" -> "Queued"
                        "EXPECTED" -> "Expected"
                        else -> "Running"
                    }
            }

        /** How long a check ran: `42s`, `3m`, `3m 12s`; `null` without both times. */
        fun duration(check: PullRequestCheck): String? {
            val start = PullRequestDate.parse(check.startedAt) ?: return null
            val end = PullRequestDate.parse(check.completedAt) ?: return null
            if (!end.isAfter(start)) return null
            val seconds = Duration.between(start, end).seconds
            return when {
                seconds < 60 -> "${seconds}s"
                seconds % 60 == 0L -> "${seconds / 60}m"
                else -> "${seconds / 60}m ${seconds % 60}s"
            }
        }
    }
}

/** A reviewer's latest standing on the pull request. */
data class PullRequestReviewer(val actor: PullRequestActor, val verdict: Verdict) {
    enum class Verdict {
        Approved,
        ChangesRequested,
        Commented,
    }

    companion object {
        /**
         * Review authors other than the pull request's own, first-seen order, latest verdict wins. A
         * later comment-only review doesn't erase an approval or a change request.
         */
        fun from(detail: PullRequestDetail): List<PullRequestReviewer> {
            val latest = LinkedHashMap<String, PullRequestReviewer>()
            for (review in detail.reviews) {
                val login = review.author.login
                if (login.isEmpty() || login == detail.author.login) continue
                val verdict =
                    when (review.state.uppercase()) {
                        "APPROVED" -> Verdict.Approved
                        "CHANGES_REQUESTED" -> Verdict.ChangesRequested
                        else -> latest[login]?.verdict ?: Verdict.Commented
                    }
                latest[login] = PullRequestReviewer(review.author, verdict)
            }
            return latest.values.toList()
        }

        /** One name, "2 of 3 approved" or "3 reviewers". */
        fun summary(reviewers: List<PullRequestReviewer>): String {
            if (reviewers.size == 1) return reviewers[0].actor.displayName
            val approved = reviewers.count { it.verdict == Verdict.Approved }
            return if (approved > 0) "$approved of ${reviewers.size} approved" else "${reviewers.size} reviewers"
        }
    }
}

/** Status chip on the detail card. */
object PullRequestStatusLabel {
    fun of(detail: PullRequestDetail): String {
        when (detail.state) {
            PullRequestState.Merged -> return "Merged"
            PullRequestState.Closed -> return "Closed"
            PullRequestState.Open -> {}
        }
        if (detail.isDraft) return "Draft"
        if (PullRequestMergeGate.of(detail) == PullRequestMergeGate.Ready) return "Ready to merge"
        return when (detail.reviewDecision) {
            PullRequestReviewDecision.Approved -> "Approved"
            PullRequestReviewDecision.ChangesRequested -> "Changes requested"
            else -> "Ready for review"
        }
    }
}

/** One entry in the Activity timeline. */
sealed interface PullRequestActivity {
    val id: String
    val date: Instant?

    data class Comment(val comment: PullRequestComment) : PullRequestActivity {
        override val id
            get() = "comment:" + comment.id

        override val date
            get() = comment.date
    }

    /** A review: its verdict, and its summary body if it has one. */
    data class Review(val review: PullRequestComment) : PullRequestActivity {
        override val id
            get() = "review:" + review.id

        override val date
            get() = review.date
    }

    /** An inline conversation anchored to a file and line. */
    data class Thread(val thread: PullRequestReviewThread) : PullRequestActivity {
        override val id
            get() = "thread:" + thread.id

        override val date
            get() = thread.comments.firstOrNull()?.date
    }

    data class Commit(val commit: PullRequestCommit) : PullRequestActivity {
        override val id
            get() = "commit:" + commit.oid

        override val date
            get() = commit.date
    }

    companion object {
        /**
         * Comments, reviews, inline threads and commits, oldest first. Threads sit at their first
         * comment; items without a date keep their place at the start.
         */
        fun timeline(detail: PullRequestDetail, commits: Boolean = true): List<PullRequestActivity> {
            val items = buildList {
                addAll(detail.comments.map(::Comment))
                addAll(detail.reviews.map(::Review))
                addAll(detail.reviewThreads.orEmpty().filter { it.comments.isNotEmpty() }.map(::Thread))
                if (commits) addAll(detail.commits.orEmpty().map(::Commit))
            }
            // A stable sort keeps the original order for ties and for undated items.
            return items.sortedWith(compareBy(nullsFirst()) { it.date })
        }

        /** What a review did, as a sentence fragment after the reviewer's name. */
        fun reviewVerb(state: String): String =
            when (state.uppercase()) {
                "APPROVED" -> "approved"
                "CHANGES_REQUESTED" -> "requested changes"
                "DISMISSED" -> "had a review dismissed"
                else -> "reviewed"
            }
    }
}

/** The few lines of diff a review thread points at, with their numbers. */
object PullRequestHunkSnippet {
    /** The last [limit] lines of a comment's `diffHunk`, ending at the commented line, unprefixed. */
    fun lines(hunk: String, limit: Int = 4): List<DiffLine> =
        DiffLine.parse(hunk)
            .filter { it.kind != DiffLine.Kind.HEADER }
            .map { it.copy(text = it.text.drop(1)) }
            .takeLast(limit)
}

/** Compact ages as the list shows them (`now`, `5m`, `3h`, `2d`, `8w`, `9mo`, `1y`). */
object PullRequestAge {
    fun short(date: Instant?, now: Instant = Instant.now()): String {
        date ?: return ""
        val seconds = Duration.between(date, now).seconds.coerceAtLeast(0)
        return when {
            seconds < 60 -> "now"
            seconds < 3600 -> "${seconds / 60}m"
            seconds < 86_400 -> "${seconds / 3600}h"
            seconds < 604_800 -> "${seconds / 86_400}d"
            seconds < 2_592_000 -> "${seconds / 604_800}w"
            seconds < 31_536_000 -> "${seconds / 2_592_000}mo"
            else -> "${seconds / 31_536_000}y"
        }
    }

    /** "26m ago", "just now". */
    fun ago(date: Instant?, now: Instant = Instant.now()): String {
        val value = short(date, now)
        return when (value) {
            "" -> ""
            "now" -> "just now"
            else -> "$value ago"
        }
    }
}

/** Readable sentences for the engine's capability errors (`pull_requests.*`). */
object PullRequestErrorText {
    private val codes =
        listOf(
            "pull_requests.cli_unavailable" to "Install GitHub CLI (gh) on your computer and sign in.",
            "pull_requests.cli_outdated" to "Update GitHub CLI (gh) on your computer, then try again.",
            "pull_requests.authentication" to "Run gh auth login on your computer, then refresh.",
            "pull_requests.rate_limited" to "GitHub’s rate limit was reached. Try again in 15 minutes.",
            "pull_requests.timeout" to "GitHub didn’t respond in time. Try again.",
            "pull_requests.decode" to "GitHub’s response was too large or unreadable. Open it on GitHub instead.",
            "pull_requests.command_failed" to "GitHub couldn’t complete the request. Try again.",
        )

    fun readable(error: Throwable): String = readable(error.message ?: "Something went wrong.")

    fun readable(message: String): String {
        codes.firstOrNull { message.contains(it.first) }?.let { return it.second }
        if (message.lowercase().contains("unknown method")) return "Update Zuse on your computer to see pull requests here."
        return message
    }
}
