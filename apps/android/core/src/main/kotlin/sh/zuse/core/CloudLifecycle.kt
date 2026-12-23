package sh.zuse.core

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

/** Which of the account's cloud chats to list. */
enum class CloudChatScope { Active, Archived, All }

/** What can be done to a cloud chat's workspace from its row. */
@Serializable
enum class CloudWorkspaceAction(val raw: String, val title: String) {
    Pause("pause", "Pause"),
    Resume("resume", "Wake"),
    Archive("archive", "Archive"),
    Unarchive("unarchive", "Restore");

    /** Pausing or archiving ends the work under way. */
    val stopsWork: Boolean
        get() = this == Pause || this == Archive

    companion object {
        fun of(raw: String?): CloudWorkspaceAction? = entries.firstOrNull { it.raw == raw }
    }
}

val CloudChat.isArchived: Boolean
    get() = state == "archived" || desiredState == "archived"

val CloudChat.isTransitioning: Boolean
    get() =
        state in listOf("queued", "provisioning", "setup", "pausing", "resuming", "archiving", "deleting") ||
            (state == "paused" && desiredState == "ready") ||
            (state == "ready" && desiredState in listOf("paused", "archived")) ||
            (state == "paused" && desiredState == "archived") ||
            (state == "archived" && desiredState in listOf("paused", "ready"))

val CloudChat.statusLabel: String
    get() {
        if (state == "paused" && desiredState == "ready") return "Waking"
        if (state == "ready" && desiredState == "paused") return "Pausing"
        if (state == "ready" && desiredState == "archived") return "Archiving"
        if (state == "paused" && desiredState == "archived") return "Archiving"
        if (state == "archived" && desiredState in listOf("paused", "ready")) return "Restoring"
        return when (state) {
            "queued", "provisioning" -> "Starting"
            "setup" -> "Setting up"
            "resuming" -> "Waking"
            "failed" -> "Failed to start"
            else ->
                state.replace('_', ' ').split(' ').joinToString(" ") { word ->
                    word.lowercase().replaceFirstChar(Char::uppercaseChar)
                }
        }
    }

val CloudChat.availableActions: List<CloudWorkspaceAction>
    get() {
        if (isTransitioning) return emptyList()
        if (isArchived) return if (canArchive) listOf(CloudWorkspaceAction.Unarchive) else emptyList()
        return when (state) {
            "paused", "failed" -> listOf(CloudWorkspaceAction.Resume, CloudWorkspaceAction.Archive)
            "ready" -> listOf(CloudWorkspaceAction.Pause, CloudWorkspaceAction.Archive)
            else -> emptyList()
        }.filter { if (it == CloudWorkspaceAction.Archive) canArchive else !isViewOnly }
    }

/** Pauses, wakes, archives or restores a cloud workspace. Repeating [commandId] is harmless. */
suspend fun CloudClient.control(workspaceId: String, action: CloudWorkspaceAction, commandId: String): JsonElement {
    val response =
        request(
            "/v1/cloud/workspaces/${CloudClient.encodeSegment(workspaceId)}/${action.raw}",
            "POST",
            obj("workspaceId" to workspaceId.json(), "commandId" to commandId.json()),
        )
    if (response.text("workspaceId") != workspaceId)
        throw ClientException(
            "The cloud action response did not identify the selected workspace. Retry the saved action to confirm its outcome."
        )
    return response
}

/** A cloud chat's latest messages as the cloud keeps them, readable while its computer sleeps. */
object CloudHistory {
    /** The messages in a `task-history` reply; empty when it has none. */
    fun messages(reply: JsonElement, sessionId: String): List<Message> {
        val transcript = reply.field("head").field("transcript")
        val reset = transcript.array("reset")
        if (reply.text("source") != "runtime" || reset.isEmpty()) return emptyList()
        val canonical = CanonicalTranscript()
        return try {
            canonical.apply(obj("reset" to JsonArray(reset)))
            canonical.messages(sessionId)
        } catch (_: Exception) {
            emptyList()
        }
    }

    /** [cached] brought up to date with [latest]: what is older than it, then all of it. */
    fun merge(cached: List<Message>, latest: List<Message>): List<Message> {
        val first = latest.firstOrNull() ?: return cached
        val start = cached.indexOfFirst { entry(it) == entry(first) }
        if (start < 0) return latest
        return cached.subList(0, start) + latest
    }

    private fun entry(message: Message): String = message.content.text("_entryId") ?: message.id
}

/** One read of a cloud chat: its latest messages, and what became of those sent. */
class CloudRead(
    val messages: List<Message>,
    val state: CloudConversation,
    /** Where the transcript stood, so that an unchanged one isn't sent again. */
    internal val cursor: String?,
)

/**
 * A cloud chat as the server keeps it. Reading it never wakes its computer. [known] is this chat's
 * last read.
 */
suspend fun CloudClient.conversation(workspaceId: String, sessionId: String, known: CloudRead? = null): CloudRead {
    val path =
        "/v1/cloud/workspaces/${CloudClient.encodeSegment(workspaceId)}/sessions/${CloudClient.encodeSegment(sessionId)}/task-history"
    val page = request(path + known?.cursor?.let { "?$it" }.orEmpty())
    // An unchanged transcript says nothing of the messages still on their way.
    if (page.text("source") == "not-modified") {
        if (known?.cursor == null) throw ClientException("The cloud sent no transcript.")
        return CloudRead(known.messages, CloudConversation.parse(page), known.cursor)
    }
    val head = page.field("head")
    val cursor = page.field("cursor").takeIf { it is JsonObject } ?: head.field("cursor")
    val generation = page.long("runtimeGeneration") ?: head.long("runtimeGeneration")
    val epoch = cursor.text("epoch")?.takeIf { it.isNotEmpty() }
    val version = cursor.long("version")
    return CloudRead(
        CloudHistory.messages(page, sessionId),
        CloudConversation.parse(page),
        if (page.text("source") == "runtime" && generation != null && epoch != null && version != null)
            "knownGeneration=$generation&knownEpoch=${CloudClient.encodeSegment(epoch)}&knownVersion=$version"
        else null,
    )
}
