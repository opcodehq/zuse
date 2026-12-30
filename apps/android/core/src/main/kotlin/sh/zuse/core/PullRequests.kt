package sh.zuse.core

import java.net.URI
import java.time.Instant
import java.time.OffsetDateTime
import kotlinx.serialization.json.*

// Wire models for the engine's pull request methods, mirroring the serde contracts in
// `crates/protocol/src/entities.rs`: camelCase keys, every field optional on the way in, because
// older engines omit newer fields and GitHub reports some values as empty strings. A missing,
// null or mistyped field reads as absent instead of failing the whole payload.

private fun JsonElement.string(key: String): String? =
    (field(key) as? JsonPrimitive)?.takeIf { it.isString }?.content

private fun JsonElement.int(key: String): Int? =
    (field(key) as? JsonPrimitive)?.takeIf { !it.isString }?.intOrNull

private fun JsonElement.bool(key: String): Boolean? =
    (field(key) as? JsonPrimitive)?.takeIf { !it.isString }?.booleanOrNull

private fun JsonElement.list(key: String): List<JsonElement>? = field(key) as? JsonArray

/** Lifecycle state. Listing items send `open`; detail sends GitHub's `OPEN`. */
enum class PullRequestState {
    Open,
    Closed,
    Merged;

    companion object {
        fun wire(value: String?): PullRequestState =
            when (value?.lowercase()) {
                "closed" -> Closed
                "merged" -> Merged
                else -> Open
            }
    }
}

/** Whether the branch merges cleanly. Detail sends `MERGEABLE`, listing sends `mergeable`. */
enum class PullRequestMergeability {
    Mergeable,
    Conflicting,
    Unknown;

    companion object {
        fun wire(value: String?): PullRequestMergeability =
            when (value?.lowercase()) {
                "mergeable" -> Mergeable
                "conflicting" -> Conflicting
                else -> Unknown
            }
    }
}

/** The aggregate review decision. Detail sends `CHANGES_REQUESTED`, listing `changesRequested`. */
enum class PullRequestReviewDecision {
    Approved,
    ChangesRequested,
    ReviewRequired,
    Unknown;

    companion object {
        fun wire(value: String?): PullRequestReviewDecision =
            when (value?.replace("_", "")?.lowercase()) {
                "approved" -> Approved
                "changesrequested" -> ChangesRequested
                "reviewrequired" -> ReviewRequired
                else -> Unknown
            }
    }
}

/** `CiState` in `change_request_assessment.rs`; unknown values read as [Unknown]. */
enum class PullRequestCIState(val wire: String) {
    NoChecks("noChecks"),
    Pending("pending"),
    Passed("passed"),
    Skipped("skipped"),
    Failed("failed"),
    Unknown("unknown");

    companion object {
        fun wire(value: String?): PullRequestCIState = entries.firstOrNull { it.wire == value } ?: Unknown
    }
}

data class PullRequestCI(val state: PullRequestCIState = PullRequestCIState.Unknown, val totalCount: Int = 0) {
    companion object {
        fun from(value: JsonElement): PullRequestCI? =
            (value as? JsonObject)?.let {
                PullRequestCI(PullRequestCIState.wire(it.string("state")), it.int("totalCount") ?: 0)
            }
    }
}

data class PullRequestActor(val login: String, val avatarUrl: String? = null) {
    /** Apps post as `name[bot]` (REST) or `app/name` (GraphQL), with an app avatar (`/in/<id>`). */
    val isBot: Boolean
        get() =
            login.endsWith("[bot]") ||
                login.startsWith("app/") ||
                (avatarUrl?.let { runCatching { URI(it).path }.getOrNull() }?.startsWith("/in/") == true)

    /** The login as people read it: no `app/` prefix. */
    val displayName: String
        get() =
            when {
                login.isEmpty() -> "Unknown author"
                login.startsWith("app/") -> login.drop(4) + "[bot]"
                else -> login
            }

    companion object {
        fun from(value: JsonElement): PullRequestActor? =
            (value as? JsonObject)?.let {
                PullRequestActor(it.string("login").orEmpty(), it.string("avatarUrl")?.let(::safeUrl))
            }

        /** HTTPS only, with a host and never with credentials. */
        fun safeUrl(raw: String): String? {
            val uri = runCatching { URI(raw) }.getOrNull() ?: return null
            if (uri.scheme != "https" || uri.host.isNullOrEmpty() || uri.rawUserInfo != null) return null
            return raw
        }
    }
}

private fun JsonElement.actor(key: String): PullRequestActor =
    PullRequestActor.from(field(key)) ?: PullRequestActor("")

/** One row of `ListChangeRequestPage`. */
data class PullRequestListItem(
    val provider: String = "github",
    val author: PullRequestActor = PullRequestActor(""),
    val repository: String = "",
    val headRefOid: String = "",
    val ci: PullRequestCI = PullRequestCI(),
    val viewerDidAuthor: Boolean? = null,
    val viewerReviewRequested: Boolean? = null,
    val number: Int = 0,
    val title: String = "",
    val url: String = "",
    val state: PullRequestState = PullRequestState.Open,
    val isDraft: Boolean = false,
    val reviewDecision: PullRequestReviewDecision = PullRequestReviewDecision.Unknown,
    val additions: Int = 0,
    val deletions: Int = 0,
    val mergeability: PullRequestMergeability = PullRequestMergeability.Unknown,
    val createdAt: Instant? = null,
    val updatedAt: Instant? = null,
) {
    val id: String
        get() = url

    companion object {
        fun from(value: JsonElement): PullRequestListItem? {
            if (value !is JsonObject) return null
            return PullRequestListItem(
                provider = value.string("provider") ?: "github",
                author = value.actor("author"),
                repository = value.string("repository").orEmpty(),
                headRefOid = value.string("headRefOid").orEmpty(),
                ci = PullRequestCI.from(value.field("ci")) ?: PullRequestCI(),
                viewerDidAuthor = value.bool("viewerDidAuthor"),
                viewerReviewRequested = value.bool("viewerReviewRequested"),
                number = value.int("number") ?: 0,
                title = value.string("title").orEmpty(),
                url = value.string("url").orEmpty(),
                state = PullRequestState.wire(value.string("state")),
                isDraft = value.bool("isDraft") ?: false,
                reviewDecision = PullRequestReviewDecision.wire(value.string("reviewDecision")),
                additions = value.int("additions") ?: 0,
                deletions = value.int("deletions") ?: 0,
                mergeability = PullRequestMergeability.wire(value.string("mergeability")),
                createdAt = PullRequestDate.parse(value.string("createdAt")),
                updatedAt = PullRequestDate.parse(value.string("updatedAt")),
            )
        }
    }
}

/** `ChangeRequestPage`: one page of a repository's listing, newest updates first. */
data class PullRequestPage(
    val items: List<PullRequestListItem>,
    val nextCursor: String? = null,
    val totalCount: Int? = null,
    val fetchedAt: Instant? = null,
) {
    companion object {
        fun from(value: JsonElement): PullRequestPage =
            PullRequestPage(
                value.list("items").orEmpty().mapNotNull(PullRequestListItem::from),
                value.string("nextCursor")?.takeIf { it.isNotEmpty() },
                value.int("totalCount"),
                PullRequestDate.parse(value.string("fetchedAt")),
            )
    }
}

/** `ChangeRequestFilter`. [All] means every open pull request. */
enum class PullRequestFilter(val wire: String, val label: String) {
    All("all", "Open"),
    Authored("authored", "Created by you"),
    Reviewing("reviewing", "Review requested"),
    Merged("merged", "Merged"),
    AllStates("allStates", "All");

    companion object {
        fun wire(value: String?): PullRequestFilter = entries.firstOrNull { it.wire == value } ?: All
    }
}

data class PullRequestComment(
    val id: String,
    val url: String = "",
    val replyTo: String? = null,
    val viewerDidAuthor: Boolean = false,
    val author: PullRequestActor,
    val body: String,
    /** Review state (`APPROVED`, `CHANGES_REQUESTED`, `COMMENTED`, …); empty for comments. */
    val state: String = "",
    val createdAt: String = "",
    val submittedAt: String = "",
    /** The diff an inline review comment is anchored to, ending at its line. */
    val diffHunk: String = "",
) {
    /** When it was written: `createdAt`, else a review's `submittedAt`. */
    val date: Instant?
        get() = PullRequestDate.parse(createdAt) ?: PullRequestDate.parse(submittedAt)

    companion object {
        fun from(value: JsonElement): PullRequestComment? {
            if (value !is JsonObject) return null
            return PullRequestComment(
                id = value.string("id").orEmpty(),
                url = value.string("url").orEmpty(),
                replyTo = value.field("replyTo").string("id"),
                viewerDidAuthor = value.bool("viewerDidAuthor") ?: false,
                author = value.actor("author"),
                body = value.string("body").orEmpty(),
                state = value.string("state").orEmpty(),
                createdAt = value.string("createdAt").orEmpty(),
                submittedAt = value.string("submittedAt").orEmpty(),
                diffHunk = value.string("diffHunk").orEmpty(),
            )
        }
    }
}

data class PullRequestReviewThread(
    val id: String,
    val isResolved: Boolean = false,
    val isOutdated: Boolean = false,
    val path: String = "",
    val line: Int? = null,
    val startLine: Int? = null,
    val originalLine: Int? = null,
    val originalStartLine: Int? = null,
    val diffSide: String = "",
    val comments: List<PullRequestComment> = emptyList(),
) {
    /** Unresolved, and about code that is still there (`ReviewThreadState` in crates/protocol). */
    val isOpen: Boolean
        get() = !isResolved && !isOutdated

    /** The line people see: the current one, else where it was when written. */
    val displayLine: Int?
        get() = line ?: originalLine

    val displayStartLine: Int?
        get() = startLine ?: originalStartLine

    companion object {
        fun from(value: JsonElement): PullRequestReviewThread? {
            if (value !is JsonObject) return null
            return PullRequestReviewThread(
                id = value.string("id").orEmpty(),
                isResolved = value.bool("isResolved") ?: false,
                isOutdated = value.bool("isOutdated") ?: false,
                path = value.string("path").orEmpty(),
                line = value.int("line"),
                startLine = value.int("startLine"),
                originalLine = value.int("originalLine"),
                originalStartLine = value.int("originalStartLine"),
                diffSide = value.string("diffSide").orEmpty(),
                comments = value.list("comments").orEmpty().mapNotNull(PullRequestComment::from),
            )
        }
    }
}

data class PullRequestFile(val path: String, val additions: Int, val deletions: Int)

enum class PullRequestCheckOutcome {
    Passed,
    Failed,
    Pending,
    Skipped;

    companion object {
        fun of(status: String): PullRequestCheckOutcome =
            when (status) {
                "FAILURE",
                "ERROR",
                "TIMED_OUT",
                "ACTION_REQUIRED",
                "CANCELLED",
                "STARTUP_FAILURE" -> Failed
                "SUCCESS" -> Passed
                "NEUTRAL",
                "SKIPPED" -> Skipped
                else -> Pending
            }
    }
}

/**
 * One entry of `statusCheckRollup`: a check run (`name`, `status`, `conclusion`) or a commit status
 * (`context`, `state`).
 */
data class PullRequestCheck(
    val databaseId: Long? = null,
    val startedAt: String = "",
    val completedAt: String = "",
    val name: String = "",
    val context: String = "",
    val status: String = "",
    val conclusion: String = "",
    val state: String = "",
    val detailsUrl: String = "",
    val targetUrl: String = "",
) {
    val id: String
        get() = databaseId?.toString() ?: (title + startedAt)

    val title: String
        get() = name.ifEmpty { context.ifEmpty { "Check" } }

    /** `check_status`: conclusion, then state, then status, upper-cased. */
    val rawStatus: String
        get() = listOf(conclusion, state, status).firstOrNull { it.isNotEmpty() }?.uppercase().orEmpty()

    val outcome: PullRequestCheckOutcome
        get() = PullRequestCheckOutcome.of(rawStatus)

    /** `detailsUrl`, else `targetUrl`; HTTPS only, never with credentials. */
    val link: String?
        get() = listOf(detailsUrl, targetUrl).firstNotNullOfOrNull(PullRequestActor::safeUrl)

    companion object {
        fun from(value: JsonElement): PullRequestCheck? {
            if (value !is JsonObject) return null
            return PullRequestCheck(
                databaseId = (value.field("databaseId") as? JsonPrimitive)?.takeIf { !it.isString }?.longOrNull,
                startedAt = value.string("startedAt").orEmpty(),
                completedAt = value.string("completedAt").orEmpty(),
                name = value.string("name").orEmpty(),
                context = value.string("context").orEmpty(),
                status = value.string("status").orEmpty(),
                conclusion = value.string("conclusion").orEmpty(),
                state = value.string("state").orEmpty(),
                detailsUrl = value.string("detailsUrl").orEmpty(),
                targetUrl = value.string("targetUrl").orEmpty(),
            )
        }
    }
}

data class PullRequestCommit(
    val oid: String,
    val messageHeadline: String = "",
    val authoredDate: String = "",
    val committedDate: String = "",
    val authors: List<Pair<String?, String?>> = emptyList(),
    val additions: Int? = null,
    val deletions: Int? = null,
) {
    val shortOid: String
        get() = oid.take(7)

    val date: Instant?
        get() = PullRequestDate.parse(committedDate) ?: PullRequestDate.parse(authoredDate)

    /** The first author's login, else their name. */
    val authorName: String
        get() = authors.firstOrNull()?.let { it.first ?: it.second } ?: "Someone"

    companion object {
        fun from(value: JsonElement): PullRequestCommit? {
            if (value !is JsonObject) return null
            return PullRequestCommit(
                oid = value.string("oid").orEmpty(),
                messageHeadline = value.string("messageHeadline").orEmpty(),
                authoredDate = value.string("authoredDate").orEmpty(),
                committedDate = value.string("committedDate").orEmpty(),
                authors = value.list("authors").orEmpty().map { it.string("login") to it.string("name") },
                additions = value.int("additions"),
                deletions = value.int("deletions"),
            )
        }
    }
}

/** `ChangeRequestDetail`, from `GetChangeRequest` or a `WatchChangeRequest` snapshot. */
data class PullRequestDetail(
    val title: String = "",
    val body: String = "",
    val url: String = "",
    val number: Int = 0,
    val author: PullRequestActor = PullRequestActor(""),
    val baseRefName: String = "",
    val baseRefOid: String = "",
    val headRefName: String = "",
    val headRefOid: String = "",
    val headRepository: String? = null,
    val ci: PullRequestCI = PullRequestCI(),
    val viewerDidAuthor: Boolean? = null,
    val viewerReviewRequested: Boolean? = null,
    val state: PullRequestState = PullRequestState.Open,
    val isDraft: Boolean = false,
    val reviewDecision: PullRequestReviewDecision = PullRequestReviewDecision.Unknown,
    val mergeability: PullRequestMergeability = PullRequestMergeability.Unknown,
    val additions: Int = 0,
    val deletions: Int = 0,
    val comments: List<PullRequestComment> = emptyList(),
    val reviews: List<PullRequestComment> = emptyList(),
    /** `null` means unavailable (a summary read or an older engine), not "no feedback". */
    val reviewThreads: List<PullRequestReviewThread>? = null,
    val files: List<PullRequestFile> = emptyList(),
    val checks: List<PullRequestCheck> = emptyList(),
    val commits: List<PullRequestCommit>? = null,
    /** The armed auto-merge method (`SQUASH`, `MERGE`, `REBASE`), if any. */
    val autoMergeMethod: String? = null,
    val viewerLogin: String? = null,
) {
    /** `owner/repo`, from the canonical URL. */
    val repository: String
        get() = PullRequestLink.parse(url)?.repository.orEmpty()

    val isOpen: Boolean
        get() = state == PullRequestState.Open

    /** CI as the engine reported it, derived from the checks when it could not say. */
    val effectiveCI: PullRequestCI
        get() =
            if (ci.state == PullRequestCIState.Unknown && checks.isNotEmpty()) PullRequestChecks.rollup(checks)
            else ci

    companion object {
        fun from(value: JsonElement): PullRequestDetail? {
            if (value !is JsonObject) return null
            val autoMerge = value.field("autoMergeRequest")
            return PullRequestDetail(
                title = value.string("title").orEmpty(),
                body = value.string("body").orEmpty(),
                url = value.string("url").orEmpty(),
                number = value.int("number") ?: 0,
                author = value.actor("author"),
                baseRefName = value.string("baseRefName").orEmpty(),
                baseRefOid = value.string("baseRefOid").orEmpty(),
                headRefName = value.string("headRefName").orEmpty(),
                headRefOid = value.string("headRefOid").orEmpty(),
                headRepository = value.field("headRepository").string("nameWithOwner")?.takeIf { it.isNotEmpty() },
                ci = PullRequestCI.from(value.field("ci")) ?: PullRequestCI(),
                viewerDidAuthor = value.bool("viewerDidAuthor"),
                viewerReviewRequested = value.bool("viewerReviewRequested"),
                state = PullRequestState.wire(value.string("state")),
                isDraft = value.bool("isDraft") ?: false,
                reviewDecision = PullRequestReviewDecision.wire(value.string("reviewDecision")),
                mergeability = PullRequestMergeability.wire(value.string("mergeable")),
                additions = value.int("additions") ?: 0,
                deletions = value.int("deletions") ?: 0,
                comments = value.list("comments").orEmpty().mapNotNull(PullRequestComment::from),
                reviews = value.list("reviews").orEmpty().mapNotNull(PullRequestComment::from),
                reviewThreads = value.list("reviewThreads")?.mapNotNull(PullRequestReviewThread::from),
                files =
                    value.list("files").orEmpty().map {
                        PullRequestFile(it.string("path").orEmpty(), it.int("additions") ?: 0, it.int("deletions") ?: 0)
                    },
                checks = value.list("statusCheckRollup").orEmpty().mapNotNull(PullRequestCheck::from),
                commits = value.list("commits")?.mapNotNull(PullRequestCommit::from),
                autoMergeMethod = if (autoMerge is JsonObject) autoMerge.string("mergeMethod").orEmpty() else null,
                viewerLogin = value.string("viewerLogin"),
            )
        }
    }
}

/**
 * `CheckoutChangeRequestStatus.changeRequest` from `WatchCheckoutChangeRequest`: the pull request for
 * a chat's checkout and branch, if there is one.
 */
data class PullRequestCheckoutSummary(
    val number: Int,
    val title: String,
    val url: String,
    val state: PullRequestState,
    val isDraft: Boolean,
    val baseRef: String,
    val headRef: String,
) {
    companion object {
        /** The summary inside one status frame; `null` for "no pull request" and failed lookups. */
        fun from(status: JsonElement): PullRequestCheckoutSummary? {
            val value = status.field("changeRequest") as? JsonObject ?: return null
            val summary =
                PullRequestCheckoutSummary(
                    value.int("number") ?: 0,
                    value.string("title").orEmpty(),
                    value.string("url").orEmpty(),
                    PullRequestState.wire(value.string("state")),
                    value.bool("isDraft") ?: false,
                    value.string("baseRef").orEmpty(),
                    value.string("headRef").orEmpty(),
                )
            return summary.takeIf { PullRequestLink.parse(it.url) != null }
        }
    }
}

/** One `SourceControlFrame` from `WatchChangeRequest`. */
data class PullRequestFrame(
    val reset: Boolean,
    val refreshing: Boolean,
    val error: String?,
    val snapshot: PullRequestDetail?,
) {
    companion object {
        fun from(value: JsonElement): PullRequestFrame =
            PullRequestFrame(
                value.flag("reset"),
                value.flag("refreshing"),
                value.string("error"),
                PullRequestDetail.from(value.field("snapshot")),
            )
    }
}

/**
 * A canonical `https://github.com/<owner>/<repo>/pull/<n>` link, the only form the engine accepts.
 * Links to a pull request's tabs (`/files`, `/commits`, anchors) resolve to it too.
 */
data class PullRequestLink(val owner: String, val name: String, val number: Int) {
    val repository: String
        get() = "$owner/$name"

    val url: String
        get() = "https://github.com/$owner/$name/pull/$number"

    /** `name#123`, as titles show it. */
    val shortLabel: String
        get() = "$name#$number"

    companion object {
        fun parse(raw: String?): PullRequestLink? {
            val uri = runCatching { URI(raw?.trim() ?: return null) }.getOrNull() ?: return null
            if (uri.scheme?.lowercase() != "https" || uri.host?.lowercase() != "github.com") return null
            if (uri.rawUserInfo != null || uri.port != -1) return null
            val parts = (uri.path ?: return null).split('/').filter { it.isNotEmpty() }
            if (parts.size < 4 || parts[2] != "pull") return null
            val number = parts[3].toIntOrNull()?.takeIf { it > 0 } ?: return null
            if (!validSegment(parts[0]) || !validSegment(parts[1])) return null
            return PullRequestLink(parts[0], parts[1], number)
        }

        fun validSegment(part: String): Boolean =
            part.isNotEmpty() &&
                part != "." &&
                part != ".." &&
                part.all { (it.code < 128 && it.isLetterOrDigit()) || it in "-_." }

        /** `owner/repo`, validated like the engine's `valid_pr_repository`. */
        fun validRepository(value: String): Boolean {
            val parts = value.split('/')
            return parts.size == 2 && parts.all(::validSegment)
        }
    }
}

/** RFC 3339 timestamps from chrono and GitHub, with or without fractional seconds. */
object PullRequestDate {
    fun parse(raw: String?): Instant? {
        if (raw.isNullOrEmpty()) return null
        return runCatching { OffsetDateTime.parse(raw).toInstant() }.getOrNull()
    }
}
