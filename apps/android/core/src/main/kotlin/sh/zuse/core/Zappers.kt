package sh.zuse.core

import kotlinx.serialization.json.*

// Zapper contracts mirrored from `crates/protocol/src/zappers.rs`. Field names match the Rust serde
// output (camelCase). Fields Rust always writes are required: a Zapper missing one is skipped by
// `Zapper.snapshot` instead of hiding every other one. Optionals Rust omits are omitted here too.

private fun JsonElement.str(key: String): String? =
    (field(key) as? JsonPrimitive)?.takeIf { it.isString }?.content

private fun JsonElement.int(key: String): Int? =
    (field(key) as? JsonPrimitive)?.takeIf { !it.isString }?.let { it.intOrNull ?: it.doubleOrNull?.toInt() }

private fun JsonElement.int64(key: String): Long? =
    (field(key) as? JsonPrimitive)?.takeIf { !it.isString }?.let { it.longOrNull ?: it.doubleOrNull?.toLong() }

private fun JsonElement.bool(key: String): Boolean? =
    (field(key) as? JsonPrimitive)?.takeIf { !it.isString }?.booleanOrNull

private fun JsonElement.strings(key: String): List<String>? =
    (field(key) as? JsonArray)?.map { (it as? JsonPrimitive)?.takeIf { p -> p.isString }?.content ?: return null }

/** Decodes every element or fails the whole list, like a Swift `[T]` field. */
private fun <T> JsonElement.all(key: String, read: (JsonElement) -> T?): List<T>? =
    (field(key) as? JsonArray)?.map { read(it) ?: return null }

object ZapperProtocol {
    /** Advertised in `ControlInfo.capabilities` when the engine hosts Zappers. */
    const val CAPABILITY = "zappers.v1"

    /** Coordinator chats are `zapper-<zapper>-<n>`; `zot-` ids predate the rename. */
    val coordinatorPrefixes = listOf("zapper-", "zot-")

    /** Delegated threads are `zapper-worker-<commandId>`; `zot-worker-` predates the rename. */
    val workerPrefixes = listOf("zapper-worker-", "zot-worker-")
}

enum class ZapperStatus(val wire: String) {
    Active("active"),
    Paused("paused"),
    Stopped("stopped"),
    Archived("archived");

    val label: String
        get() = name

    companion object {
        fun wire(value: String?): ZapperStatus? = entries.firstOrNull { it.wire == value }
    }
}

data class ZapperRepository(val deviceId: String, val spaceId: String) {
    val json: JsonObject
        get() = obj("deviceId" to deviceId.json(), "spaceId" to spaceId.json())

    companion object {
        fun from(value: JsonElement): ZapperRepository? {
            return ZapperRepository(value.str("deviceId") ?: return null, value.str("spaceId") ?: return null)
        }
    }
}

data class ZapperModel(val harness: String, val model: String? = null) {
    val json: JsonObject
        get() = obj("harness" to harness.json(), "model" to model?.json())

    companion object {
        fun from(value: JsonElement): ZapperModel? {
            return ZapperModel(value.str("harness") ?: return null, value.str("model"))
        }
    }
}

data class ZapperAvatar(val mascot: String, val color: String) {
    val json: JsonObject
        get() = obj("mascot" to mascot.json(), "color" to color.json())

    companion object {
        fun from(value: JsonElement): ZapperAvatar? {
            return ZapperAvatar(value.str("mascot") ?: return null, value.str("color") ?: return null)
        }
    }
}

data class ZapperConfig(
    val name: String,
    val purpose: String,
    val homeDeviceId: String,
    val repositories: List<ZapperRepository>,
    val coordinatorModel: ZapperModel,
    val workerDeviceId: String,
    val maxConcurrentWorkers: Int,
    val maxFollowups: Int,
    val avatar: ZapperAvatar? = null,
    /** A small square `data:` URL picture shown instead of the mascot. */
    val avatarImage: String? = null,
) {
    val json: JsonObject
        get() =
            obj(
                "name" to name.json(),
                "purpose" to purpose.json(),
                "homeDeviceId" to homeDeviceId.json(),
                "repositories" to JsonArray(repositories.map { it.json }),
                "coordinatorModel" to coordinatorModel.json,
                "workerDeviceId" to workerDeviceId.json(),
                "maxConcurrentWorkers" to maxConcurrentWorkers.json(),
                "maxFollowups" to maxFollowups.json(),
                "avatar" to avatar?.json,
                "avatarImage" to avatarImage?.json(),
            )

    companion object {
        fun from(value: JsonElement): ZapperConfig? {
            if (value !is JsonObject) return null
            return ZapperConfig(
                name = value.str("name") ?: return null,
                purpose = value.str("purpose") ?: return null,
                homeDeviceId = value.str("homeDeviceId") ?: return null,
                repositories = value.all("repositories", ZapperRepository::from) ?: return null,
                coordinatorModel = ZapperModel.from(value.field("coordinatorModel")) ?: return null,
                workerDeviceId = value.str("workerDeviceId") ?: return null,
                maxConcurrentWorkers = value.int("maxConcurrentWorkers") ?: return null,
                maxFollowups = value.int("maxFollowups") ?: return null,
                avatar = (value.field("avatar") as? JsonObject)?.let(ZapperAvatar::from),
                avatarImage = value.str("avatarImage"),
            )
        }
    }
}

data class ZapperWorker(
    val chatId: String,
    val deviceId: String,
    val spaceId: String,
    val objective: String,
    val followups: Int = 0,
    /** One-based place in the start queue; absent once the thread started. */
    val queuePosition: Int? = null,
) {
    val queued: Boolean
        get() = queuePosition != null

    val json: JsonObject
        get() =
            obj(
                "chatId" to chatId.json(),
                "deviceId" to deviceId.json(),
                "spaceId" to spaceId.json(),
                "objective" to objective.json(),
                "followups" to followups.json(),
                "queuePosition" to queuePosition?.json(),
            )

    companion object {
        fun from(value: JsonElement): ZapperWorker? {
            return ZapperWorker(
                chatId = value.str("chatId") ?: return null,
                deviceId = value.str("deviceId") ?: return null,
                spaceId = value.str("spaceId") ?: return null,
                objective = value.str("objective") ?: return null,
                followups = value.int("followups") ?: return null,
                queuePosition = value.int("queuePosition"),
            )
        }
    }
}

data class ZapperDecision(
    val id: String,
    val workerChatId: String? = null,
    val question: String,
    val answer: String? = null,
) {
    val json: JsonObject
        get() =
            obj(
                "id" to id.json(),
                "workerChatId" to workerChatId?.json(),
                "question" to question.json(),
                "answer" to answer?.json(),
            )

    companion object {
        fun from(value: JsonElement): ZapperDecision? {
            return ZapperDecision(
                id = value.str("id") ?: return null,
                workerChatId = value.str("workerChatId"),
                question = value.str("question") ?: return null,
                answer = value.str("answer"),
            )
        }
    }
}

/** Unknown values read as the Rust default, so a newer engine can't blank the list. */
enum class ZapperIssueStatus(val wire: String, val label: String) {
    Backlog("backlog", "Backlog"),
    Todo("todo", "Todo"),
    InProgress("inProgress", "In progress"),
    NeedsYou("needsYou", "Needs you"),
    Blocked("blocked", "Blocked"),
    InReview("inReview", "In review"),
    Done("done", "Done"),
    Canceled("canceled", "Canceled");

    val terminal: Boolean
        get() = this == Done || this == Canceled

    companion object {
        /** Board order: what needs the user first, then live work, then queued, then finished. */
        val board = listOf(NeedsYou, InProgress, InReview, Blocked, Todo, Backlog, Done, Canceled)

        fun wire(value: String?): ZapperIssueStatus = entries.firstOrNull { it.wire == value } ?: Backlog
    }
}

enum class ZapperIssuePriority(val wire: String, val label: String) {
    Urgent("urgent", "Urgent"),
    High("high", "High"),
    Normal("normal", "Normal"),
    Low("low", "Low");

    companion object {
        fun wire(value: String?): ZapperIssuePriority = entries.firstOrNull { it.wire == value } ?: Normal
    }
}

/** Internally tagged: `{"type":"zapper"}`, `{"type":"user"}`, `{"type":"thread","chatId":…}`. */
sealed interface ZapperIssueOwner {
    data object Zapper : ZapperIssueOwner

    data object User : ZapperIssueOwner

    data class Thread(val chatId: String) : ZapperIssueOwner

    val label: String
        get() =
            when (this) {
                Zapper -> "Zapper"
                User -> "You"
                is Thread -> "Thread"
            }

    val json: JsonObject
        get() =
            when (this) {
                Zapper -> obj("type" to "zapper".json())
                User -> obj("type" to "user".json())
                is Thread -> obj("type" to "thread".json(), "chatId" to chatId.json())
            }

    companion object {
        fun from(value: JsonElement): ZapperIssueOwner? =
            when (value.str("type")) {
                "zapper" -> Zapper
                "user" -> User
                "thread" -> value.str("chatId")?.let(::Thread)
                else -> null
            }
    }
}

enum class ZapperIssueOutcome(val wire: String) {
    Merged("merged"),
    Dropped("dropped"),
}

data class ZapperIssueDetails(
    val title: String,
    val description: String = "",
    val status: ZapperIssueStatus = ZapperIssueStatus.Backlog,
    val priority: ZapperIssuePriority = ZapperIssuePriority.Normal,
    val assigned: Boolean = false,
    /** ISO calendar date (`YYYY-MM-DD`). */
    val dueDate: String? = null,
    val labels: List<String> = emptyList(),
    val relations: List<String> = emptyList(),
    val owner: ZapperIssueOwner? = null,
    val doneCriteria: String = "",
    val outOfScope: String = "",
    val parent: String? = null,
) {
    /** The owner, reading issues saved before owners existed (`assigned` meant the Zapper). */
    val currentOwner: ZapperIssueOwner?
        get() = owner ?: if (assigned) ZapperIssueOwner.Zapper else null

    val json: JsonObject
        get() =
            obj(
                "title" to title.json(),
                "description" to description.json(),
                "status" to status.wire.json(),
                "priority" to priority.wire.json(),
                "assigned" to assigned.json(),
                "dueDate" to dueDate?.json(),
                "labels" to JsonArray(labels.map { it.json() }),
                "relations" to JsonArray(relations.map { it.json() }),
                "owner" to owner?.json,
                "doneCriteria" to doneCriteria.json(),
                "outOfScope" to outOfScope.json(),
                "parent" to parent?.json(),
            )

    companion object {
        fun from(value: JsonElement): ZapperIssueDetails? {
            if (value !is JsonObject) return null
            return ZapperIssueDetails(
                title = value.str("title") ?: return null,
                description = value.str("description") ?: return null,
                status = ZapperIssueStatus.wire(value.str("status")),
                priority = ZapperIssuePriority.wire(value.str("priority")),
                assigned = value.bool("assigned") ?: false,
                dueDate = value.str("dueDate"),
                labels = value.strings("labels") ?: emptyList(),
                relations = value.strings("relations") ?: emptyList(),
                owner = (value.field("owner") as? JsonObject)?.let { ZapperIssueOwner.from(it) ?: return null },
                doneCriteria = value.str("doneCriteria") ?: "",
                outOfScope = value.str("outOfScope") ?: "",
                parent = value.str("parent"),
            )
        }
    }
}

data class ZapperIssuePullRequest(val url: String, val title: String) {
    companion object {
        fun from(value: JsonElement): ZapperIssuePullRequest? {
            return ZapperIssuePullRequest(value.str("url") ?: return null, value.str("title") ?: return null)
        }
    }
}

data class ZapperIssueActivity(
    val id: String,
    val actor: String? = null,
    /** Unix milliseconds. */
    val createdAt: Long,
    val kind: String,
    val text: String,
    val replyTo: String? = null,
) {
    companion object {
        fun from(value: JsonElement): ZapperIssueActivity? {
            return ZapperIssueActivity(
                id = value.str("id") ?: return null,
                actor = value.str("actor"),
                createdAt = value.int64("createdAt") ?: return null,
                kind = value.str("kind") ?: return null,
                text = value.str("text") ?: return null,
                replyTo = value.str("replyTo"),
            )
        }
    }
}

data class ZapperIssue(
    val id: String,
    val number: Int,
    val details: ZapperIssueDetails,
    /** Unix milliseconds. */
    val createdAt: Long,
    val updatedAt: Long,
    val threads: List<String> = emptyList(),
    val pullRequests: List<ZapperIssuePullRequest> = emptyList(),
    val activity: List<ZapperIssueActivity> = emptyList(),
) {
    val code: String
        get() = "ZAP-$number"

    companion object {
        fun from(value: JsonElement): ZapperIssue? {
            return ZapperIssue(
                id = value.str("id") ?: return null,
                number = value.int("number") ?: return null,
                details = ZapperIssueDetails.from(value.field("details")) ?: return null,
                createdAt = value.int64("createdAt") ?: return null,
                updatedAt = value.int64("updatedAt") ?: return null,
                threads = value.strings("threads") ?: return null,
                pullRequests = value.all("pullRequests", ZapperIssuePullRequest::from) ?: return null,
                activity = value.all("activity", ZapperIssueActivity::from) ?: return null,
            )
        }
    }
}

data class Zapper(
    val id: String,
    val revision: Int,
    val activityRevision: Int = 0,
    val config: ZapperConfig,
    val status: ZapperStatus,
    val coordinatorChatId: String,
    val previousCoordinatorChats: List<String> = emptyList(),
    val workers: List<ZapperWorker> = emptyList(),
    val decisions: List<ZapperDecision> = emptyList(),
    val issues: List<ZapperIssue> = emptyList(),
) {
    companion object {
        fun from(value: JsonElement): Zapper? {
            if (value !is JsonObject) return null
            return Zapper(
                id = value.str("id") ?: return null,
                revision = value.int("revision") ?: return null,
                activityRevision = value.int("activityRevision") ?: 0,
                config = ZapperConfig.from(value.field("config")) ?: return null,
                status = ZapperStatus.wire(value.str("status")) ?: return null,
                coordinatorChatId = value.str("coordinatorChatId") ?: return null,
                previousCoordinatorChats = value.strings("previousCoordinatorChats") ?: return null,
                workers = value.all("workers", ZapperWorker::from) ?: return null,
                decisions = value.all("decisions", ZapperDecision::from) ?: return null,
                issues =
                    if (value["issues"] == null || value["issues"] is JsonNull) emptyList()
                    else value.all("issues", ZapperIssue::from) ?: return null,
            )
        }

        /**
         * Decodes a `WatchZappers` snapshot. A Zapper this client can't read is skipped instead of
         * hiding every other one.
         */
        fun snapshot(value: JsonElement): List<Zapper> = (value as? JsonArray)?.mapNotNull(::from) ?: emptyList()
    }
}

data class ZapperFile(val path: String, val version: Int, val content: String) {
    val id: String
        get() = "$path@$version"

    companion object {
        fun from(value: JsonElement): ZapperFile? {
            return ZapperFile(
                value.str("path") ?: return null,
                value.int("version") ?: return null,
                value.str("content") ?: return null,
            )
        }

        fun list(value: JsonElement): List<ZapperFile> = (value as? JsonArray)?.mapNotNull(::from) ?: emptyList()
    }
}

data class ZapperEvent(
    val id: String,
    val zapperId: String,
    val workerChatId: String,
    /** `settled`, `needsInput`, `failed`, `interrupted`, `deliveryPending`, … */
    val kind: String,
    val summary: String,
    val acknowledged: Boolean,
) {
    companion object {
        fun from(value: JsonElement): ZapperEvent? {
            return ZapperEvent(
                id = value.str("id") ?: return null,
                // Engines from before the rename send `zotId`.
                zapperId = value.str("zapperId") ?: value.str("zotId") ?: return null,
                workerChatId = value.str("workerChatId") ?: return null,
                kind = value.str("kind") ?: return null,
                summary = value.str("summary") ?: return null,
                acknowledged = value.bool("acknowledged") ?: return null,
            )
        }

        fun list(value: JsonElement): List<ZapperEvent> = (value as? JsonArray)?.mapNotNull(::from) ?: emptyList()
    }
}

/** `ZapperAction`: internally tagged by `type`, fields camelCase, no content wrapper. */
sealed interface ZapperAction {
    data class Create(val config: ZapperConfig) : ZapperAction

    data class Configure(val config: ZapperConfig) : ZapperAction

    data class SetStatus(val status: ZapperStatus) : ZapperAction

    data class AdoptWorker(val worker: ZapperWorker) : ZapperAction

    data class Delegate(val issueId: String?, val worker: ZapperWorker, val model: ZapperModel, val base: String) :
        ZapperAction

    data class MessageWorker(val chatId: String, val text: String, val automatic: Boolean) : ZapperAction

    data class StopWorker(val chatId: String) : ZapperAction

    data class ArchiveWorker(val chatId: String) : ZapperAction

    data class ReleaseWorker(val chatId: String) : ZapperAction

    data class Decide(val decision: ZapperDecision) : ZapperAction

    data class WriteFile(val path: String, val content: String, val expectedVersion: Int) : ZapperAction

    data class RestoreFile(val path: String, val version: Int, val expectedVersion: Int) : ZapperAction

    data class CreateIssue(val issueId: String, val details: ZapperIssueDetails) : ZapperAction

    data class EditIssue(val issueId: String, val details: ZapperIssueDetails) : ZapperAction

    data class LinkIssueThread(val issueId: String, val chatId: String) : ZapperAction

    data class UnlinkIssueThread(val issueId: String, val chatId: String) : ZapperAction

    data class LinkIssuePullRequest(val issueId: String, val url: String, val title: String) : ZapperAction

    data class UnlinkIssuePullRequest(val issueId: String, val url: String) : ZapperAction

    data class CommentIssue(val issueId: String, val text: String, val replyTo: String?) : ZapperAction

    data class AskUser(val issueId: String, val question: String, val recommendation: String?) : ZapperAction

    data class CloseIssue(val issueId: String, val outcome: ZapperIssueOutcome, val note: String) : ZapperAction

    data object FreshConversation : ZapperAction

    data object Delete : ZapperAction

    /** The wire `type`. */
    val type: String
        get() =
            when (this) {
                is Create -> "create"
                is Configure -> "configure"
                is SetStatus -> "setStatus"
                is AdoptWorker -> "adoptWorker"
                is Delegate -> "delegate"
                is MessageWorker -> "messageWorker"
                is StopWorker -> "stopWorker"
                is ArchiveWorker -> "archiveWorker"
                is ReleaseWorker -> "releaseWorker"
                is Decide -> "decide"
                is WriteFile -> "writeFile"
                is RestoreFile -> "restoreFile"
                is CreateIssue -> "createIssue"
                is EditIssue -> "editIssue"
                is LinkIssueThread -> "linkIssueThread"
                is UnlinkIssueThread -> "unlinkIssueThread"
                is LinkIssuePullRequest -> "linkIssuePullRequest"
                is UnlinkIssuePullRequest -> "unlinkIssuePullRequest"
                is CommentIssue -> "commentIssue"
                is AskUser -> "askUser"
                is CloseIssue -> "closeIssue"
                FreshConversation -> "freshConversation"
                Delete -> "delete"
            }

    /**
     * Whether the action hands the user's words to the Zapper's model: anything that writes what the
     * model reads, or wakes it up.
     */
    val sharesWithAI: Boolean
        get() =
            when (this) {
                is Create,
                is Configure,
                is Delegate,
                is MessageWorker,
                is Decide,
                is WriteFile,
                is RestoreFile,
                is CreateIssue,
                is EditIssue,
                is CommentIssue,
                is AskUser,
                is CloseIssue -> true
                is SetStatus -> status == ZapperStatus.Active
                else -> false
            }

    val json: JsonObject
        get() {
            val fields: List<Pair<String, JsonElement?>> =
                when (this) {
                    is Create -> listOf("config" to config.json)
                    is Configure -> listOf("config" to config.json)
                    is SetStatus -> listOf("status" to status.wire.json())
                    is AdoptWorker -> listOf("worker" to worker.json)
                    is Delegate ->
                        listOf(
                            "issueId" to issueId?.json(),
                            "worker" to worker.json,
                            "model" to model.json,
                            "base" to base.json(),
                        )
                    is MessageWorker ->
                        listOf("chatId" to chatId.json(), "text" to text.json(), "automatic" to automatic.json())
                    is StopWorker -> listOf("chatId" to chatId.json())
                    is ArchiveWorker -> listOf("chatId" to chatId.json())
                    is ReleaseWorker -> listOf("chatId" to chatId.json())
                    is Decide -> listOf("decision" to decision.json)
                    is WriteFile ->
                        listOf(
                            "path" to path.json(),
                            "content" to content.json(),
                            "expectedVersion" to expectedVersion.json(),
                        )
                    is RestoreFile ->
                        listOf(
                            "path" to path.json(),
                            "version" to version.json(),
                            "expectedVersion" to expectedVersion.json(),
                        )
                    is CreateIssue -> listOf("issueId" to issueId.json(), "details" to details.json)
                    is EditIssue -> listOf("issueId" to issueId.json(), "details" to details.json)
                    is LinkIssueThread -> listOf("issueId" to issueId.json(), "chatId" to chatId.json())
                    is UnlinkIssueThread -> listOf("issueId" to issueId.json(), "chatId" to chatId.json())
                    is LinkIssuePullRequest ->
                        listOf("issueId" to issueId.json(), "url" to url.json(), "title" to title.json())
                    is UnlinkIssuePullRequest -> listOf("issueId" to issueId.json(), "url" to url.json())
                    is CommentIssue ->
                        listOf("issueId" to issueId.json(), "text" to text.json(), "replyTo" to replyTo?.json())
                    is AskUser ->
                        listOf(
                            "issueId" to issueId.json(),
                            "question" to question.json(),
                            "recommendation" to recommendation?.json(),
                        )
                    is CloseIssue ->
                        listOf("issueId" to issueId.json(), "outcome" to outcome.wire.json(), "note" to note.json())
                    FreshConversation,
                    Delete -> emptyList()
                }
            return obj(*(fields + ("type" to type.json())).toTypedArray())
        }
}
