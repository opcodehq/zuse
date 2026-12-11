package sh.zuse.core

import kotlinx.serialization.json.*

/** How a pull request's commits land on its base (`ChangeRequestMergeMethod`). */
enum class PullRequestMergeMethod(val wire: String, val title: String, val subtitle: String, val shortName: String) {
    Squash("squash", "Squash and merge", "Combine every commit into one", "squash"),
    Merge("merge", "Create a merge commit", "Keep all commits and their history", "merge commit"),
    Rebase("rebase", "Rebase and merge", "Replay each commit onto the base", "rebase");

    companion object {
        /** GitHub's `autoMergeRequest.mergeMethod` spelling. */
        fun github(value: String?): PullRequestMergeMethod? = entries.firstOrNull { it.wire == value?.lowercase() }
    }
}

/** A change the user asked for explicitly (`ChangeRequestUpdate`, tagged by `kind`). */
sealed interface PullRequestUpdate {
    data class Merge(val method: PullRequestMergeMethod) : PullRequestUpdate

    data class EnableAutoMerge(val method: PullRequestMergeMethod) : PullRequestUpdate

    data object DisableAutoMerge : PullRequestUpdate

    data object MarkReady : PullRequestUpdate

    val json: JsonObject
        get() =
            when (this) {
                is Merge -> obj("kind" to "merge".json(), "method" to method.wire.json())
                is EnableAutoMerge -> obj("kind" to "enableAutoMerge".json(), "method" to method.wire.json())
                DisableAutoMerge -> obj("kind" to "disableAutoMerge".json())
                MarkReady -> obj("kind" to "markReady".json())
            }

    /** Merges land on whatever the head becomes, so they're pinned to the head on screen. */
    val pinsHead: Boolean
        get() = this is Merge || this is EnableAutoMerge
}

/**
 * Request builders for the pull request methods. Writes are explicit user actions: they're sent once
 * and never retried, because a lost reply may still mean GitHub applied them.
 */
object PullRequestCommands {
    const val MAXIMUM_COMMENT_BYTES = 60_000

    data class Request(val method: String, val payload: JsonObject)

    fun validHead(oid: String): Boolean =
        oid.length == 40 && oid.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }

    // Reads

    fun repository(cwd: String) = Request("GetChangeRequestRepository", obj("cwd" to cwd.json()))

    /** `cached` serves the engine's stored first page at once; `refresh` always asks GitHub. */
    fun listPage(
        repository: String,
        filter: PullRequestFilter,
        after: String? = null,
        refresh: Boolean = false,
        cached: Boolean = false,
    ): Request {
        if (!PullRequestLink.validRepository(repository)) throw ClientException("Repository must be owner/name.")
        return Request(
            "ListChangeRequestPage",
            obj(
                "repository" to repository.json(),
                "filter" to filter.wire.json(),
                "refresh" to refresh.json(),
                "cached" to cached.json(),
                "after" to after?.json(),
            ),
        )
    }

    /** The full read, including review threads. */
    fun detail(link: PullRequestLink, refresh: Boolean = false) =
        Request("GetChangeRequest", obj("url" to link.url.json(), "refresh" to refresh.json()))

    fun watch(link: PullRequestLink) = Request("WatchChangeRequest", obj("url" to link.url.json()))

    /** The unified diff. With both revisions it's pinned to the commits on screen. */
    fun diff(link: PullRequestLink, head: String? = null, base: String? = null, refresh: Boolean = false): Request {
        val pinned = head != null && base != null && validHead(head) && validHead(base)
        return Request(
            "GetChangeRequestDiff",
            obj(
                "url" to link.url.json(),
                "refresh" to refresh.json(),
                "headRefOid" to head?.takeIf { pinned }?.json(),
                "baseRefOid" to base?.takeIf { pinned }?.json(),
            ),
        )
    }

    /** The pull request for a checkout and branch, resolved on the chat's computer. */
    fun checkout(cwd: String, branch: String?) =
        Request(
            "WatchCheckoutChangeRequest",
            obj("cwd" to cwd.json(), "branch" to branch?.takeIf { it.isNotEmpty() }?.json()),
        )

    // Writes

    fun comment(link: PullRequestLink, body: String): Request {
        if (body.isBlank()) throw ClientException("Write a comment first.")
        if (body.toByteArray().size > MAXIMUM_COMMENT_BYTES)
            throw ClientException("Comment is too long (maximum 60,000 bytes).")
        return Request("PostChangeRequestComment", obj("url" to link.url.json(), "body" to body.json()))
    }

    /**
     * Merges go through `UpdateChangeRequestAtHead` so GitHub refuses them if the branch moved after
     * the user looked.
     */
    fun update(link: PullRequestLink, update: PullRequestUpdate, head: String): Request {
        val payload =
            obj("url" to link.url.json(), "update" to update.json, "headRefOid" to head.takeIf(::validHead)?.json())
        if (update.pinsHead) {
            if (!validHead(head)) throw ClientException("Refresh the pull request before merging.")
            return Request("UpdateChangeRequestAtHead", payload)
        }
        return Request("UpdateChangeRequest", payload)
    }

    /** Sends one update. Returns GitHub's reason when it declined (`{refusal}`), `null` when done. */
    suspend fun send(request: Request, call: suspend (String, JsonObject) -> JsonElement): String? {
        val reply = call(request.method, request.payload)
        return (reply.field("refusal") as? JsonPrimitive)?.contentOrNull?.trim()?.takeIf { it.isNotEmpty() }
    }

    /** Posts one comment and returns the comment GitHub stored. */
    suspend fun post(request: Request, call: suspend (String, JsonObject) -> JsonElement): PullRequestComment =
        PullRequestComment.from(call(request.method, request.payload))
            ?: throw ClientException("GitHub's reply couldn't be read. Refresh to see your comment.")
}

/**
 * Whether a failed write may still have been applied. Mirrors `command_outcome_unknown` in the Rust
 * protocol, plus the client's own connection failures: anything other than a reply from the engine
 * (including its [RpcRequestFailure] error replies) counts as unknown.
 */
object CommandOutcome {
    fun unknown(error: Throwable): Boolean {
        // The engine's own error reply is definite, unless it says the outcome is unknown.
        if (error !is ClientException && error !is IllegalStateException && error !is RpcRequestFailure) return true
        val message = error.message.orEmpty().lowercase()
        return listOf(
                "transport",
                "connection closed",
                "host unavailable",
                "timed out",
                "timeout",
                "disconnected",
                "connection",
                "network",
                "offline",
                "outcome may be unknown",
            )
            .any { it in message }
    }
}
