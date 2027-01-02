package sh.zuse.core

import kotlinx.coroutines.async
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.*

/** Canonical engine projections. One-shot watches cancel immediately after their first value. */
class CanonicalWorkspace(private val rpc: RpcClient) {
    private suspend fun snapshot(method: String): List<JsonElement> =
        withTimeout(30_000) { rpc.stream(method).first().jsonArray.toList() }

    suspend fun projects(): List<Project> = projects(snapshot("WatchSpaces"))

    suspend fun sessions(projectId: String): List<Session> =
        listed(snapshot("WatchChats"))
            .filter { !it.flag("archived") && (it.text("spaceId") ?: PROJECTLESS) == projectId }
            .map(::session)

    suspend fun allSessions(): List<Session> =
        listed(snapshot("WatchChats")).filter { !it.flag("archived") }
            .map(::session)

    suspend fun session(id: String): Session =
        session(snapshot("WatchChats").first { it.text("id") == id })

    /** Whether a chat with this id exists on the host, archived or not. */
    suspend fun exists(id: String): Boolean = snapshot("WatchChats").any { it.text("id") == id }

    /** Live run status per chat id; hosts without the runtime stream report none. */
    suspend fun runtimeStatuses(nowMillis: Long = System.currentTimeMillis()): Map<String, String> {
        val rows =
            try {
                withTimeout(5_000) { rpc.stream("WatchSessions").first().jsonArray.toList() }
            } catch (_: kotlinx.coroutines.TimeoutCancellationException) {
                emptyList()
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                emptyList()
            }
        return rows
            .mapNotNull { row ->
                val id = row.text("chatId") ?: return@mapNotNull null
                CanonicalRuntime.status(row, id, nowMillis)?.let { id to it }
            }
            .toMap()
    }

    /** Active and archived top-level chats from one snapshot. */
    suspend fun sessionsWithArchived(): Pair<List<Session>, List<Session>> {
        val (archived, active) =
            listed(snapshot("WatchChats")).partition { it.flag("archived") }
        return active.map(::session) to archived.map(::session)
    }

    suspend fun archivedSessions(): List<Session> =
        listed(snapshot("WatchChats")).filter { it.flag("archived") }
            .map(::session)

    suspend fun rename(id: String, title: String) {
        require(title.isNotBlank() && title.length <= 500)
        rpc.call(
            "Mutate",
            obj("op" to "renameChat".json(), "chatId" to id.json(), "title" to title.trim().json()),
        )
    }

    suspend fun setArchived(id: String, archived: Boolean) {
        rpc.call(
            "Mutate",
            obj(
                "op" to "setChatArchived".json(),
                "chatId" to id.json(),
                "archived" to archived.json(),
            ),
        )
    }

    private fun session(chat: JsonElement): Session = Companion.session(chat)

    suspend fun catalog(): JsonElement {
        val providers = linkedMapOf<String, JsonElement>()
        val harnesses = rpc.call("ListHarnesses").jsonArray
        kotlinx.coroutines.coroutineScope {
            val requests =
                harnesses
                    .filter {
                        it.field("installed") != false.json() && it.field("enabled") != false.json()
                    }
                    .map { harness ->
                        val id = requireNotNull(harness.text("id"))
                        id to async { rpc.call("ListModels", obj("harness" to id.json())) }
                    }
            for ((id, request) in requests) {
                val models =
                    request.await().jsonArray.map { model ->
                        JsonObject(model.jsonObject + ("available" to true.json()))
                    }
                val name = harnesses.firstOrNull { it.text("id") == id }?.field("name")
                providers[id] = obj("displayName" to name, "models" to JsonArray(models))
            }
        }
        return obj("providers" to JsonObject(providers))
    }

    /** Adds a session to a chat: a fresh conversation in the same checkout, with the chat's agent. */
    suspend fun createSession(chatId: String): Session {
        val chat =
            snapshot("WatchChats").firstOrNull { it.text("id") == chatId }
                ?: throw ClientException("This chat is no longer available.")
        val id = java.util.UUID.randomUUID().toString().lowercase()
        val created =
            rpc.call(
                "CreateThreadSession",
                obj(
                    "chatId" to id.json(),
                    "threadId" to chatId.json(),
                    "targetDeviceId" to chat.field("deviceId"),
                ),
            )
        // Its first message needs the row the host resolved for it.
        val listed =
            kotlinx.coroutines.withTimeoutOrNull(10_000) {
                while (snapshot("WatchChats").none { it.text("id") == id }) kotlinx.coroutines.delay(250)
                true
            }
        if (listed == null) throw ClientException("The new session is not visible yet. Refresh before retrying.")
        val session = runCatching { session(created) }.getOrNull()
        if (session?.id != id) throw ClientException("The computer didn't confirm the new session.")
        return session.copy(threadId = session.threadId ?: chatId)
    }

    suspend fun diff(chatId: String, scope: String): JsonElement {
        require(scope in listOf("staged", "unstaged", "branch"))
        val chat = snapshot("WatchChats").first { it.text("id") == chatId }
        return rpc.call(
            "GetCheckoutDiff",
            obj("chatId" to chatId.json(), "cwd" to chat.field("cwd"), "mode" to scope.json()),
        )
    }

    suspend fun branches(projectId: String): List<Branch> {
        if (projectId == PROJECTLESS) return emptyList()
        val space = snapshot("WatchSpaces").first { it.text("id") == projectId }
        val refs = rpc.call("ListRefs", obj("repoPath" to space.field("path"))).jsonArray
        return refs.map { ref ->
            Branch(requireNotNull(ref.text("name")), ref.flag("current"), kind = "local")
        }
    }

    suspend fun create(request: JsonObject, branch: Branch?, fresh: Boolean): Session {
        val id = requireNotNull(request.text("operationId"))
        val projectId = requireNotNull(request.text("projectId"))
        snapshot("WatchChats")
            .firstOrNull { it.text("id") == id }
            ?.let {
                require((it.text("spaceId") ?: PROJECTLESS) == projectId) {
                    "The saved creation belongs to another project."
                }
                return session(it)
            }
        val space =
            if (projectId == PROJECTLESS) null
            else snapshot("WatchSpaces").first { it.text("id") == projectId }
        val host = space?.text("deviceId") ?: rpc.call("EngineInfo").text("deviceId")
        var cwd = space?.text("path")
        var selectedBranch = branch?.name
        if (fresh || (branch != null && !branch.current)) {
            require(space != null) { "Choose a project for an isolated checkout." }
            val outcome =
                if (branch != null)
                    rpc.call(
                            "ResolveCreationSource",
                            obj(
                                "repoPath" to space.field("path"),
                                "spaceId" to space.field("id"),
                                "requestId" to id.json(),
                                "source" to
                                    obj(
                                        "kind" to "branch".json(),
                                        "reference" to branch.name.json(),
                                    ),
                            ),
                        )
                        .field("outcome")
                else
                    rpc.call(
                        "CreateWorktree",
                        obj(
                            "repoPath" to space.field("path"),
                            "spaceId" to space.field("id"),
                            "branch" to "mobile-$id".json(),
                        ),
                    )
            cwd =
                outcome.field("worktree").text("path")
                    ?: throw ClientException("The host did not return a checkout path.")
            selectedBranch = outcome.field("worktree").text("branch")
        }
        rpc.call(
            "Mutate",
            obj(
                "op" to "createChat".json(),
                "chatId" to id.json(),
                "spaceId" to space?.field("id"),
                "deviceId" to host?.json(),
                "cwd" to cwd?.json(),
                "branch" to selectedBranch?.json(),
                "config" to
                    obj(
                        "harness" to request.field("providerId"),
                        "model" to request.field("model"),
                        "reasoning" to JsonNull,
                        "modelOptions" to (request.field("modelOptions") as? JsonObject ?: obj()),
                        "sandbox" to (request.text("sandbox") ?: AccessLevel.ASK).json(),
                        "plan" to (request.text("permissionMode") == "plan").json(),
                    ),
            ),
        )
        return session(id)
    }

    suspend fun answer(
        chatId: String,
        requestId: String,
        questions: List<JsonElement>,
        answers: JsonArray,
    ) {
        queue(chatId, answerCommand(requestId, questions, answers))
    }

    /**
     * Changes the model, and with it the agent, that a chat's next message runs on. The computer
     * gives a new agent the conversation so far. A cloud chat's is picked with [CloudChatChoices].
     */
    suspend fun changeModel(chatId: String, harness: String, model: String) {
        val chat = snapshot("WatchChats").first { it.text("id") == chatId }
        setConfig(chat, config(chat.field("config"), harness, model))
    }

    /** Changes the account a computer's chat runs on, from its next message. A cloud chat's is picked with [CloudChatChoices]. */
    suspend fun setAccount(chatId: String, account: String) {
        val chat =
            snapshot("WatchChats").firstOrNull { it.text("id") == chatId }
                ?: throw ClientException("This chat no longer exists.")
        setConfig(chat, chat.field("config").settingAccount(account))
    }

    /** The chat's live config (model, sandbox, plan…) from the host's chat list. */
    suspend fun chatConfig(chatId: String, addedTo: String? = null): JsonElement =
        row(chatId, addedTo)?.field("config") ?: throw ClientException("This chat no longer exists.")

    /** A chat's row, or for a session not listed yet, the row of the chat it was added to. */
    private suspend fun row(id: String, addedTo: String?): JsonElement? {
        val rows = snapshot("WatchChats")
        return rows.firstOrNull { it.text("id") == id } ?: addedTo?.let { chat -> rows.firstOrNull { it.text("id") == chat } }
    }

    /** Changes the access level of a computer's chat; the next message runs under it. */
    suspend fun setAccess(chatId: String, level: String) {
        val chat =
            snapshot("WatchChats").firstOrNull { it.text("id") == chatId }
                ?: throw ClientException("This chat no longer exists.")
        setConfig(chat, chat.field("config").setting("sandbox", AccessLevel.sandbox(level).json()))
    }

    private suspend fun setConfig(chat: JsonElement, config: JsonElement) {
        rpc.call(
            "Mutate",
            obj(
                "op" to "setChatConfig".json(),
                "chatId" to chat.field("id"),
                "expectedConfig" to
                    obj("deviceId" to chat.field("deviceId"), "config" to chat.field("config")),
                "config" to config,
            ),
        )
    }

    suspend fun download(path: String, output: java.io.OutputStream): JsonElement =
        kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
            var offset = 0L
            var metadata: JsonElement
            do {
                kotlinx.coroutines.currentCoroutineContext().ensureActive()
                metadata =
                    rpc.call(
                        "ReadAttachmentChunk",
                        obj("path" to path.json(), "offset" to offset.json()),
                    )
                val bytes =
                    java.util.Base64.getDecoder().decode(requireNotNull(metadata.text("data")))
                val next = requireNotNull(metadata.long("nextOffset"))
                require(
                    next == offset + bytes.size &&
                        (next > offset || metadata.flag("done"))
                ) {
                    "Invalid attachment chunk."
                }
                output.write(bytes)
                offset = next
            } while (!metadata.flag("done"))
            metadata
        }

    /** Sends a file of any size, a piece at a time. [progress] hears how much of it is there. */
    suspend fun upload(
        file: java.io.File,
        name: String,
        mime: String,
        progress: (Float) -> Unit = {},
    ): JsonElement =
        kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
            val id = java.util.UUID.randomUUID().toString()
            val total = file.length()
            try {
                file.inputStream().use { input ->
                    val buffer = ByteArray(UPLOAD_CHUNK_BYTES)
                    var sequence = 0L
                    var sent = 0L
                    do {
                        kotlinx.coroutines.currentCoroutineContext().ensureActive()
                        val size = input.readFully(buffer)
                        rpc.call(
                            "UploadChunk",
                            obj(
                                "uploadId" to id.json(),
                                "seq" to sequence.json(),
                                "data" to
                                    java.util.Base64.getEncoder().encodeToString(buffer.copyOf(size)).json(),
                            ),
                            timeoutMillis = 90_000,
                        )
                        sequence++
                        sent += size
                        if (total > 0) progress(sent.toFloat() / total)
                    } while (size == buffer.size)
                }
                val result =
                    rpc.call(
                        "UploadCommit",
                        obj("uploadId" to id.json(), "fileName" to name.json()),
                        // The computer puts a large file together before it answers.
                        timeoutMillis = 150_000,
                    )
                obj(
                    "id" to id.json(),
                    "path" to requireNotNull(result.text("path")).json(),
                    "originalName" to name.json(),
                    "mimeType" to mime.json(),
                )
            } catch (failure: RpcRequestFailure) {
                if (failure.message?.contains("Upload too large") != true) throw failure
                throw ClientException("Update Zuse on the computer to send it files over 32 MB.")
            }
        }

    /** Fills [buffer] unless the file ends first; how much it holds. */
    private fun java.io.InputStream.readFully(buffer: ByteArray): Int {
        var size = 0
        while (size < buffer.size) {
            val read = read(buffer, size, buffer.size - size)
            if (read < 0) break
            size += read
        }
        return size
    }

    suspend fun send(item: PendingMessage): JsonElement = queue(item.sessionId, runCommand(item))

    /** Sends one session command to the chat's computer. */
    suspend fun queue(chatId: String, command: JsonElement): JsonElement =
        rpc.call("QueueCommand", obj("chatId" to chatId.json(), "command" to command))

    /** Queues a follow-up, from the run it would have started. */
    suspend fun queueMessage(chatId: String, run: JsonElement) {
        val request = run.field("request")
        rpc.call(
            "QueueMessage",
            obj(
                "chatId" to chatId.json(),
                // The computer adds its own note about the files.
                "text" to MessageQueue.written(request.text("prompt").orEmpty()).json(),
                "attachments" to request.field("attachments"),
                "holdForTurnEnd" to true.json(),
            ),
        )
    }

    /** Sends a waiting message now, or removes it. False when it had already left the queue. */
    suspend fun act(action: QueueAction, row: MessageQueue.Row, chatId: String): Boolean =
        rpc.call(action.method, obj("chatId" to chatId.json(), "id" to row.id.json()))
            .flag(if (action == QueueAction.Remove) "removed" else "sent")

    /** The run a message starts, from the chat's resolved agent and folder. */
    suspend fun runCommand(item: PendingMessage): JsonObject {
        val paths = item.files()
        val prompt =
            if (paths.isEmpty()) item.text
            else
                (item.text.ifBlank { "Please review the attached files." } +
                    MessageQueue.ATTACHMENT_NOTE +
                    paths.joinToString("\n") { "- $it" })
        // Checks before QueueCommand fail as IllegalArgumentException: the message was never sent.
        val chat =
            requireNotNull(row(item.sessionId, null)) {
                "This chat is no longer on the host."
            }
        val config = chat.field("config")
        val harness = requireNotNull(config.text("harness")) { "Choose an agent for this chat." }
        val sandbox = AccessLevel.sandbox(config.text("sandbox") ?: AccessLevel.ASK)
        val request =
            obj(
                "prompt" to prompt.json(),
                "attachments" to JsonArray(paths.map { it.json() }),
                "harness" to harness.json(),
                "model" to config.field("model"),
                "reasoning" to config.field("reasoning"),
                "modelOptions" to (config.field("modelOptions") as? JsonObject ?: obj()),
                "cwd" to
                    requireNotNull(chat.text("cwd")) {
                            "The host has not resolved this chat's folder."
                        }
                        .json(),
                "sandbox" to sandbox.json(),
                "plan" to config.flag("plan").json(),
                // Full access runs with automatic approval; the cloud rejects the pair
                // (danger-full-access, autoApprove: false) as an invalid permission policy.
                "autoApprove" to (sandbox == AccessLevel.FULL).json(),
                // The computer resumes what belongs to the agent itself.
                "resume" to JsonNull,
            )
        return obj(
            "kind" to "run".json(),
            "messageId" to item.messageId.json(),
            "request" to request,
        )
    }

    suspend fun stop(chatId: String): JsonElement = queue(chatId, interruptCommand)

    companion object {
        const val PROJECTLESS = "__projectless__"

        /**
         * A multiple of three, so every piece but the last encodes without padding. With its
         * envelope it stays inside a relay's 1 MiB frame, as the desktop's do.
         */
        private const val UPLOAD_CHUNK_BYTES = 510_000

        val interruptCommand: JsonObject = obj("kind" to "interrupt".json())

        /**
         * The command that answers a chat's questions. Each has an answer: what was typed, or else
         * the chosen option; to a choose-all question, the ticked options and what was typed.
         */
        fun answerCommand(requestId: String, questions: List<JsonElement>, answers: JsonArray): JsonObject {
            if (questions.isEmpty() || answers.mapNotNull { it.long("questionIndex") }.toSet().size != questions.size)
                throw ClientException("Answer every question first.")
            val encoded =
                answers.map { answer ->
                    val index = requireNotNull(answer.long("questionIndex")).toInt()
                    val question =
                        questions.getOrNull(index)
                            ?: throw ClientException("The question changed. Refresh before answering.")
                    val typed = answer.text("other")?.trim().orEmpty()
                    val labels =
                        if (typed.isNotEmpty() && !question.flag("multiSelect")) listOf(typed.json())
                        else answer.array("selected").map { selected ->
                            val option = selected.jsonPrimitive.int
                            question.array("options").getOrNull(option)
                                ?: throw ClientException("The answer option changed.")
                        } + listOfNotNull(typed.takeIf { it.isNotEmpty() }?.json())
                    if (labels.isEmpty()) throw ClientException("Answer every question first.")
                    obj("questionId" to question.field("id"), "labels" to JsonArray(labels))
                }
            return obj(
                "kind" to "respondInput".json(),
                "requestId" to requestId.json(),
                "answers" to JsonArray(encoded),
            )
        }

        /** A chat config moved to another model. Its settings stay only for the same agent. */
        fun config(config: JsonElement, harness: String, model: String): JsonElement {
            val moved = config.setting("model", model.json())
            if (config.text("harness") == harness) return moved
            // The last agent's settings mean nothing to this one.
            return moved
                .setting("harness", harness.json())
                .setting("reasoning", JsonNull)
                .setting("modelOptions", obj())
        }

        /** Projects from `WatchSpaces` rows, with the projectless bucket last. */
        fun projects(spaces: List<JsonElement>): List<Project> =
            spaces.mapNotNull { space ->
                val path = space.text("path").orEmpty()
                Project(
                    space.text("id") ?: return@mapNotNull null,
                    space.text("name") ?: path.trimEnd('/').substringAfterLast('/').ifEmpty { path },
                    space.text("repositoryId")?.takeIf { it.isNotEmpty() },
                    space.text("remoteRepository")?.takeIf { it.isNotEmpty() },
                    space.text("path"),
                )
            } + Project(PROJECTLESS, ChatList.NO_PROJECT)

        /** A top-level chat row from `WatchChats` as a session. */
        fun session(chat: JsonElement): Session {
            val config = chat.field("config")
            return Session(
                requireNotNull(chat.text("id")),
                chat.text("spaceId") ?: PROJECTLESS,
                chat.text("title") ?: "New chat",
                config.text("harness") ?: "",
                config.text("model") ?: "",
                preview = chat.text("lastMessagePreview")?.takeIf { it.isNotBlank() },
                activityAt = chat.text("lastMessageAt") ?: chat.text("createdAt"),
                branch = chat.text("branch")?.takeIf { it.isNotBlank() },
                threadId = chat.text("threadId")?.takeIf { it.isNotBlank() },
                account = config.account,
            )
        }

        /**
         * The open sessions added to chats, oldest first. `WatchChats` sends `createdAt` as ISO 8601
         * text in UTC, so it sorts as it is.
         */
        fun addedSessions(chats: List<JsonElement>): List<Session> =
            chats
                .filter {
                    it.text("threadId") != null &&
                        it.text("parentChatId") == null &&
                        it.text("id") != null &&
                        !it.flag("archived")
                }
                .sortedBy { it.text("createdAt").orEmpty() }
                .map(::session)

        /**
         * Top-level rows for the chat list: a session added to a chat shows inside that chat, so it
         * is left out wherever its chat is listed too.
         */
        fun listed(chats: List<JsonElement>, listingSessions: Boolean = false): List<JsonElement> {
            val top = chats.filter { it.text("parentChatId") == null && it.text("id") != null }
            if (listingSessions) return top
            val known = top.mapNotNull { it.text("id") }.toSet()
            return top.filter { row -> row.text("threadId")?.let { it in known } != true }
        }
    }
}
