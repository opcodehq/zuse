package sh.zuse.core

import kotlinx.serialization.json.*

// Intern contracts mirrored from `crates/protocol/src/interns.rs`. Field names match the Rust serde
// output (camelCase). Fields Rust always writes are required: an Intern missing one is skipped by
// `Intern.snapshot` instead of hiding every other one. Optionals Rust omits are omitted here too.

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

object InternProtocol {
    /** Advertised in `ControlInfo.capabilities` when the engine hosts Interns. */
    const val CAPABILITY = "interns.v1"

    /** Every name an engine may advertise Interns under: pre-rename engines only send `zappers.v1`. */
    val capabilities = listOf(CAPABILITY, Legacy.CAPABILITY)

    /** Coordinator chats are `intern-<intern>-<n>`; `zapper-` and `zot-` ids predate the renames. */
    val coordinatorPrefixes = listOf("intern-", "zapper-", "zot-")

    /** Delegated threads are `intern-worker-<commandId>`; `zapper-worker-` and `zot-worker-` predate the renames. */
    val workerPrefixes = listOf("intern-worker-", "zapper-worker-", "zot-worker-")

    /**
     * Names from before Zappers were renamed Interns. This app can reach an engine that predates
     * the rename, and every engine accepts the old names, so calls and request fields go out under
     * them. Mirrors `zuse_protocol::interns::legacy`. Legacy, remove after one release.
     */
    object Legacy {
        const val CAPABILITY = "zappers.v1"
        const val ID_FIELD = "zapperId"
        const val WATCH = "WatchZappers"
        const val COMMAND = "ZapperCommand"
        const val FILES = "ZapperFiles"
        const val EVENTS = "ZapperEvents"
        const val ACK_EVENTS = "AckZapperEvents"

        /** Issue owner tag for the Intern itself. */
        const val OWNER_TYPE = "zapper"
    }
}

enum class InternStatus(val wire: String) {
    Active("active"),
    Paused("paused"),
    Stopped("stopped"),
    Archived("archived");

    val label: String
        get() = name

    companion object {
        fun wire(value: String?): InternStatus? = entries.firstOrNull { it.wire == value }
    }
}

data class InternRepository(val deviceId: String, val spaceId: String) {
    val json: JsonObject
        get() = obj("deviceId" to deviceId.json(), "spaceId" to spaceId.json())

    companion object {
        fun from(value: JsonElement): InternRepository? {
            return InternRepository(value.str("deviceId") ?: return null, value.str("spaceId") ?: return null)
        }
    }
}

data class InternModel(val harness: String, val model: String? = null) {
    val json: JsonObject
        get() = obj("harness" to harness.json(), "model" to model?.json())

    companion object {
        fun from(value: JsonElement): InternModel? {
            return InternModel(value.str("harness") ?: return null, value.str("model"))
        }
    }
}

data class InternAvatar(val mascot: String, val color: String) {
    val json: JsonObject
        get() = obj("mascot" to mascot.json(), "color" to color.json())

    companion object {
        fun from(value: JsonElement): InternAvatar? {
            return InternAvatar(value.str("mascot") ?: return null, value.str("color") ?: return null)
        }
    }
}

data class InternConfig(
    val name: String,
    val purpose: String,
    val homeDeviceId: String,
    val repositories: List<InternRepository>,
    val coordinatorModel: InternModel,
    val workerDeviceId: String,
    val maxConcurrentWorkers: Int,
    val maxFollowups: Int,
    val avatar: InternAvatar? = null,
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
        fun from(value: JsonElement): InternConfig? {
            if (value !is JsonObject) return null
            return InternConfig(
                name = value.str("name") ?: return null,
                purpose = value.str("purpose") ?: return null,
                homeDeviceId = value.str("homeDeviceId") ?: return null,
                repositories = value.all("repositories", InternRepository::from) ?: return null,
                coordinatorModel = InternModel.from(value.field("coordinatorModel")) ?: return null,
                workerDeviceId = value.str("workerDeviceId") ?: return null,
                maxConcurrentWorkers = value.int("maxConcurrentWorkers") ?: return null,
                maxFollowups = value.int("maxFollowups") ?: return null,
                avatar = (value.field("avatar") as? JsonObject)?.let(InternAvatar::from),
                avatarImage = value.str("avatarImage"),
            )
        }
    }
}

data class InternWorker(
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
        fun from(value: JsonElement): InternWorker? {
            return InternWorker(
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

data class InternDecision(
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
        fun from(value: JsonElement): InternDecision? {
            return InternDecision(
                id = value.str("id") ?: return null,
                workerChatId = value.str("workerChatId"),
                question = value.str("question") ?: return null,
                answer = value.str("answer"),
            )
        }
    }
}

/** Unknown values read as the Rust default, so a newer engine can't blank the list. */
enum class InternIssueStatus(val wire: String, val label: String) {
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

        fun wire(value: String?): InternIssueStatus = entries.firstOrNull { it.wire == value } ?: Backlog
    }
}

enum class InternIssuePriority(val wire: String, val label: String) {
    Urgent("urgent", "Urgent"),
    High("high", "High"),
    Normal("normal", "Normal"),
    Low("low", "Low");

    companion object {
        fun wire(value: String?): InternIssuePriority = entries.firstOrNull { it.wire == value } ?: Normal
    }
}

/** Internally tagged: `{"type":"intern"}`, `{"type":"user"}`, `{"type":"thread","chatId":…}`. */
sealed interface InternIssueOwner {
    data object Intern : InternIssueOwner

    data object User : InternIssueOwner

    data class Thread(val chatId: String) : InternIssueOwner

    val label: String
        get() =
            when (this) {
                Intern -> "Intern"
                User -> "You"
                is Thread -> "Thread"
            }

    val json: JsonObject
        get() =
            when (this) {
                // Engines from before the rename only read the old tag; newer ones read both.
                Intern -> obj("type" to InternProtocol.Legacy.OWNER_TYPE.json())
                User -> obj("type" to "user".json())
                is Thread -> obj("type" to "thread".json(), "chatId" to chatId.json())
            }

    companion object {
        fun from(value: JsonElement): InternIssueOwner? =
            when (value.str("type")) {
                "intern", InternProtocol.Legacy.OWNER_TYPE -> Intern
                "user" -> User
                "thread" -> value.str("chatId")?.let(::Thread)
                else -> null
            }
    }
}

enum class InternIssueOutcome(val wire: String) {
    Merged("merged"),
    Dropped("dropped"),
}

data class InternIssueDetails(
    val title: String,
    val description: String = "",
    val status: InternIssueStatus = InternIssueStatus.Backlog,
    val priority: InternIssuePriority = InternIssuePriority.Normal,
    val assigned: Boolean = false,
    /** ISO calendar date (`YYYY-MM-DD`). */
    val dueDate: String? = null,
    val labels: List<String> = emptyList(),
    val relations: List<String> = emptyList(),
    val owner: InternIssueOwner? = null,
    val doneCriteria: String = "",
    val outOfScope: String = "",
    val parent: String? = null,
) {
    /** The owner, reading issues saved before owners existed (`assigned` meant the Intern). */
    val currentOwner: InternIssueOwner?
        get() = owner ?: if (assigned) InternIssueOwner.Intern else null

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
        fun from(value: JsonElement): InternIssueDetails? {
            if (value !is JsonObject) return null
            return InternIssueDetails(
                title = value.str("title") ?: return null,
                description = value.str("description") ?: return null,
                status = InternIssueStatus.wire(value.str("status")),
                priority = InternIssuePriority.wire(value.str("priority")),
                assigned = value.bool("assigned") ?: false,
                dueDate = value.str("dueDate"),
                labels = value.strings("labels") ?: emptyList(),
                relations = value.strings("relations") ?: emptyList(),
                owner = (value.field("owner") as? JsonObject)?.let { InternIssueOwner.from(it) ?: return null },
                doneCriteria = value.str("doneCriteria") ?: "",
                outOfScope = value.str("outOfScope") ?: "",
                parent = value.str("parent"),
            )
        }
    }
}

data class InternIssuePullRequest(val url: String, val title: String) {
    companion object {
        fun from(value: JsonElement): InternIssuePullRequest? {
            return InternIssuePullRequest(value.str("url") ?: return null, value.str("title") ?: return null)
        }
    }
}

data class InternIssueActivity(
    val id: String,
    val actor: String? = null,
    /** Unix milliseconds. */
    val createdAt: Long,
    val kind: String,
    val text: String,
    val replyTo: String? = null,
) {
    companion object {
        fun from(value: JsonElement): InternIssueActivity? {
            return InternIssueActivity(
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

data class InternIssue(
    val id: String,
    val number: Int,
    val details: InternIssueDetails,
    /** Unix milliseconds. */
    val createdAt: Long,
    val updatedAt: Long,
    val threads: List<String> = emptyList(),
    val pullRequests: List<InternIssuePullRequest> = emptyList(),
    val activity: List<InternIssueActivity> = emptyList(),
) {
    val code: String
        get() = "ZAP-$number"

    companion object {
        fun from(value: JsonElement): InternIssue? {
            return InternIssue(
                id = value.str("id") ?: return null,
                number = value.int("number") ?: return null,
                details = InternIssueDetails.from(value.field("details")) ?: return null,
                createdAt = value.int64("createdAt") ?: return null,
                updatedAt = value.int64("updatedAt") ?: return null,
                threads = value.strings("threads") ?: return null,
                pullRequests = value.all("pullRequests", InternIssuePullRequest::from) ?: return null,
                activity = value.all("activity", InternIssueActivity::from) ?: return null,
            )
        }
    }
}

data class Intern(
    val id: String,
    val revision: Int,
    val activityRevision: Int = 0,
    val config: InternConfig,
    val status: InternStatus,
    val coordinatorChatId: String,
    val previousCoordinatorChats: List<String> = emptyList(),
    val workers: List<InternWorker> = emptyList(),
    val decisions: List<InternDecision> = emptyList(),
    val issues: List<InternIssue> = emptyList(),
    /** Set on the lead, which has its own place instead of a row among the Interns. */
    val lead: Lead? = null,
) {
    /**
     * A new Intern speaks first: until its hello is on its way its empty chat shows it at work, as
     * on the desktop, and doesn't ask for a message. A conversation started fresh waits for its owner.
     */
    val speaksFirst: Boolean
        get() = lead == null && status == InternStatus.Active && previousCoordinatorChats.isEmpty()

    companion object {
        fun from(value: JsonElement): Intern? {
            if (value !is JsonObject) return null
            return Intern(
                id = value.str("id") ?: return null,
                revision = value.int("revision") ?: return null,
                activityRevision = value.int("activityRevision") ?: 0,
                config = InternConfig.from(value.field("config")) ?: return null,
                status = InternStatus.wire(value.str("status")) ?: return null,
                coordinatorChatId = value.str("coordinatorChatId") ?: return null,
                previousCoordinatorChats = value.strings("previousCoordinatorChats") ?: return null,
                workers = value.all("workers", InternWorker::from) ?: return null,
                decisions = value.all("decisions", InternDecision::from) ?: return null,
                issues =
                    if (value["issues"] == null || value["issues"] is JsonNull) emptyList()
                    else value.all("issues", InternIssue::from) ?: return null,
                lead =
                    if (value["lead"] == null || value["lead"] is JsonNull) null
                    else Lead.from(value.field("lead")) ?: return null,
            )
        }

        /**
         * Decodes a `WatchInterns` snapshot. An Intern this client can't read is skipped instead of
         * hiding every other one.
         */
        fun snapshot(value: JsonElement): List<Intern> = (value as? JsonArray)?.mapNotNull(::from) ?: emptyList()
    }
}

data class InternFile(val path: String, val version: Int, val content: String) {
    val id: String
        get() = "$path@$version"

    companion object {
        fun from(value: JsonElement): InternFile? {
            return InternFile(
                value.str("path") ?: return null,
                value.int("version") ?: return null,
                value.str("content") ?: return null,
            )
        }

        fun list(value: JsonElement): List<InternFile> = (value as? JsonArray)?.mapNotNull(::from) ?: emptyList()
    }
}

data class InternEvent(
    val id: String,
    val internId: String,
    val workerChatId: String,
    /** `settled`, `needsInput`, `failed`, `interrupted`, `deliveryPending`, … */
    val kind: String,
    val summary: String,
    val acknowledged: Boolean,
) {
    companion object {
        fun from(value: JsonElement): InternEvent? {
            return InternEvent(
                id = value.str("id") ?: return null,
                // Engines from before the rename send `zotId`.
                // Engines answer the old method names with `zapperId`; older ones send `zotId`.
                internId = value.str("internId") ?: value.str(InternProtocol.Legacy.ID_FIELD) ?: value.str("zotId") ?: return null,
                workerChatId = value.str("workerChatId") ?: return null,
                kind = value.str("kind") ?: return null,
                summary = value.str("summary") ?: return null,
                acknowledged = value.bool("acknowledged") ?: return null,
            )
        }

        fun list(value: JsonElement): List<InternEvent> = (value as? JsonArray)?.mapNotNull(::from) ?: emptyList()
    }
}

/** `InternAction`: internally tagged by `type`, fields camelCase, no content wrapper. */
sealed interface InternAction {
    data class Create(val config: InternConfig) : InternAction

    data class Configure(val config: InternConfig) : InternAction

    data class SetStatus(val status: InternStatus) : InternAction

    data class AdoptWorker(val worker: InternWorker) : InternAction

    data class Delegate(val issueId: String?, val worker: InternWorker, val model: InternModel, val base: String) :
        InternAction

    data class MessageWorker(val chatId: String, val text: String, val automatic: Boolean) : InternAction

    data class StopWorker(val chatId: String) : InternAction

    data class ArchiveWorker(val chatId: String) : InternAction

    data class ReleaseWorker(val chatId: String) : InternAction

    data class Decide(val decision: InternDecision) : InternAction

    data class WriteFile(val path: String, val content: String, val expectedVersion: Int) : InternAction

    data class RestoreFile(val path: String, val version: Int, val expectedVersion: Int) : InternAction

    data class CreateIssue(val issueId: String, val details: InternIssueDetails) : InternAction

    data class EditIssue(val issueId: String, val details: InternIssueDetails) : InternAction

    data class LinkIssueThread(val issueId: String, val chatId: String) : InternAction

    data class UnlinkIssueThread(val issueId: String, val chatId: String) : InternAction

    data class LinkIssuePullRequest(val issueId: String, val url: String, val title: String) : InternAction

    data class UnlinkIssuePullRequest(val issueId: String, val url: String) : InternAction

    data class CommentIssue(val issueId: String, val text: String, val replyTo: String?) : InternAction

    data class AskUser(val issueId: String, val question: String, val recommendation: String?) : InternAction

    data class CloseIssue(val issueId: String, val outcome: InternIssueOutcome, val note: String) : InternAction

    data class ToLead(val command: LeadCommand) : InternAction

    data object FreshConversation : InternAction

    data object Delete : InternAction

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
                is ToLead -> "lead"
                FreshConversation -> "freshConversation"
                Delete -> "delete"
            }

    /**
     * Whether the action hands the user's words to the Intern's model: anything that writes what the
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
                is SetStatus -> status == InternStatus.Active
                is ToLead -> command !is LeadCommand.Skip && command != LeadCommand.SetMode(LeadMode.Off)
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
                    is ToLead -> listOf("lead" to command.json)
                    is CloseIssue ->
                        listOf("issueId" to issueId.json(), "outcome" to outcome.wire.json(), "note" to note.json())
                    FreshConversation,
                    Delete -> emptyList()
                }
            return obj(*(fields + ("type" to type.json())).toTypedArray())
        }
}
