package sh.zuse.android

import android.app.Application
import androidx.compose.runtime.*
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.*
import kotlinx.serialization.json.*
import sh.zuse.core.*

class CloudViewModel(application: Application) : AndroidViewModel(application) {
    private val app
        get() = getApplication<ZuseApplication>()

    private val cloud
        get() = CloudClient(
            BuildConfig.API_URL,
            app.account::token,
            allowLoopbackHttp = BuildConfig.DEBUG && BuildConfig.DEPLOYMENT_PROFILE == "staging",
            // The workspace picked on this phone: a token's org_id claim is not a choice to work there.
            organizationId = app.account.workspace.organizationId,
        )

    /** Launch choices from `/cloud/context` and capabilities; null until they first load. */
    var options by mutableStateOf<CloudLaunchOptions?>(null)
        private set

    /** Repositories a cloud chat can start in. */
    var projects by mutableStateOf<List<CloudProject>>(emptyList())
        private set

    /** The agents and models cloud computers run, for the model picker. */
    var catalog by mutableStateOf<List<ModelProvider>>(emptyList())
        private set

    /** The cloud provider new computers come from; the server decides it. */
    var provider by mutableStateOf("")
        private set

    /** Why no provider can start a computer, when none can. */
    var providerProblem by mutableStateOf<String?>(null)
        private set

    /** Files for the first message are uploading. */
    var uploading by mutableStateOf(false)
        private set

    /** Files already uploaded, and the request they belong to, so a retry doesn't send them twice. */
    private var uploads: Pair<String, Map<String, JsonElement>>? = null

    var busy by mutableStateOf(false)
        private set

    var failure by mutableStateOf<String?>(null)

    var pendingLaunch by mutableStateOf<JsonElement>(JsonNull)
        private set

    var pendingRepository by mutableStateOf<JsonElement>(JsonNull)
        private set

    private var activeIntentKey: String? = null

    /** What is running, and the account and workspace the choices above are for. */
    private var running: Job? = null
    private var loadedFor: String? = null

    private fun action(block: suspend () -> Unit) =
        viewModelScope.launch {
            if (busy) return@launch
            busy = true
            failure = null
            activeIntentKey = null
            try {
                block()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                if (
                    error is HttpRequestFailure &&
                        error.status in 400..499 &&
                        error.status !in listOf(408, 409, 429)
                ) {
                    activeIntentKey?.let { app.vault.write(it, null) }
                    if (activeIntentKey?.endsWith(":launch") == true) pendingLaunch = JsonNull
                }
                failure = error.message ?: "Cloud operation failed."
            } finally {
                busy = false
            }
        }.also { if (running?.isActive != true) running = it }

    fun load() = viewModelScope.launch {
        val identity = app.account.cloudIdentity
        if (loadedFor != identity) {
            // Another workspace has its own repositories and agents. A launch under way stays saved
            // with the workspace it was for.
            running?.cancelAndJoin()
            options = null
            projects = emptyList()
            catalog = emptyList()
            provider = ""
            providerProblem = null
            pendingLaunch = JsonNull
            pendingRepository = JsonNull
            uploads = null
            failure = null
            loadedFor = identity
        }
        action { loadData() }
    }

    private suspend fun loadData() = coroutineScope {
        val identity = app.account.cloudIdentity
        // Capabilities add allocation blockers; context alone is enough when they fail.
        val contextRequest = async { cloud.context() }
        val capabilitiesRequest = async { runCatching { cloud.capabilities() }.getOrNull() }
        val context = contextRequest.await()
        val capabilities = capabilitiesRequest.await()
        check(identity == app.account.cloudIdentity)
        val value = CloudLaunchOptions(context, capabilities)
        options = value
        projects = context.projects.filter { it.canCreate != false }
        value.provider().fold(
            { provider = it; providerProblem = null },
            { provider = ""; providerProblem = it.message },
        )
        catalog = (value.catalog(provider) ?: context.agentCatalog ?: CloudAgentCatalog()).modelProviders()
        pendingRepository =
            app.vault
                .read("cloud-intent:$identity:repository")
                ?.let(WireJson::parseToJsonElement)
                ?.field("body") ?: JsonNull
        val saved =
            app.vault
                .read("cloud-intent:$identity:launch")
                ?.let(WireJson::parseToJsonElement)
                ?.field("body") ?: JsonNull
        // A body saved by an older version may not match the current contract; drop it.
        val request = CloudWorkspaceCreateRequest.parse(saved)
        pendingLaunch =
            if (saved == JsonNull) JsonNull
            else if (request == null || (request.agentConnectionId == null && value.requiresConnection)) {
                app.vault.write("cloud-intent:$identity:launch", null)
                JsonNull
            } else saved
    }

    /** Forgets the message that didn't go through, so the choices can change again. */
    fun discardLaunch() = action {
        app.vault.write("cloud-intent:${app.account.cloudIdentity}:launch", null)
        pendingLaunch = JsonNull
        uploads = null
    }

    private suspend fun prepare(operation: String, body: JsonObject): Pair<String, JsonObject> {
        val key = "cloud-intent:${app.account.cloudIdentity}:$operation"
        activeIntentKey = key
        return key to app.vault.prepareIntent(key, body)
    }

    fun connectRepository(url: String, branch: String, private: Boolean, done: (String) -> Unit) =
        action {
            val identity = app.account.cloudIdentity
            val (key, request) =
                prepare(
                    "repository",
                    obj(
                        "repositoryUrl" to url.json(),
                        "defaultBranch" to branch.json(),
                        "visibility" to (if (private) "private" else "public").json(),
                    ),
                )
            val result = cloud.request("/v1/cloud/projects", "POST", request)
            app.vault.write(key, null)
            if (identity != app.account.cloudIdentity) return@action
            loadData()
            done(result.text("projectId") ?: result.field("project").text("projectId").orEmpty())
        }

    /** A file picked for the first message of a cloud chat. */
    data class LaunchFile(val id: String, val uri: android.net.Uri, val name: String)

    /** What a cloud chat starts with. */
    data class Launch(
        val project: CloudProject,
        val agent: String,
        val model: String,
        val reasoning: String?,
        val access: String,
        val size: String?,
        val branch: String,
        val message: String,
        val files: List<LaunchFile>,
    )

    /** A cloud chat the server accepted; its machine starts in the background. */
    data class Launched(val chat: CloudChat, val prompt: String, val agent: String, val model: String)

    fun launch(choice: Launch, done: (Launched) -> Unit) = action {
        // Starting a cloud chat runs an agent, so consent is asked for every launch, as on iPhone.
        if (!AIConsent.request()) return@action
        val identity = app.account.cloudIdentity
        val key = "cloud-intent:$identity:launch"
        activeIntentKey = key
        val request =
            CloudWorkspaceCreateRequest.parse(pendingLaunch)?.let {
                app.vault.prepareIntent(key, pendingLaunch.jsonObject)
            } ?: run {
                val value = options ?: throw ClientException("Cloud choices are still loading.")
                var connection: String? = null
                if (value.requiresConnection) {
                    connection =
                        value.connection(choice.agent)?.connectionId
                            ?: throw ClientException(connectHint(choice.agent))
                }
                val text = choice.message.trim()
                val base =
                    CloudWorkspaceCreateRequest(
                        choice.project.projectId,
                        provider.ifEmpty { throw ClientException(providerProblem ?: "Cloud computers aren't available right now.") },
                        CloudWorkspaceCreateRequest.baseRef(choice.branch.ifBlank { choice.project.defaultBranch }),
                        choice.agent,
                        choice.model,
                        agentConnectionId = connection,
                        sizeId = value.size(provider, choice.size).getOrThrow(),
                        reasoning = choice.reasoning,
                        firstMessage =
                            if (text.isEmpty() && choice.files.isEmpty()) null
                            else text.ifEmpty { CloudLaunchFiles.FILES_ONLY },
                        initialMessageDelivery =
                            if (value.serverAdmission(provider)) CloudWorkspaceCreateRequest.SERVER_ADMITTED else null,
                        runtimeMode = AccessLevel.cloudRuntimeMode(choice.access),
                    )
                if (choice.files.isEmpty()) app.vault.prepareIntent(key, base.body)
                else {
                    val (id, files) = uploadFiles(choice.files, value.context.launchAttachmentLimit)
                    check(identity == app.account.cloudIdentity)
                    app.vault.prepareIntent(key, base.copy(attachments = files).body, id = id)
                }
            }
        pendingLaunch = JsonObject(request - "idempotencyKey")
        val created =
            try {
                cloud.createWorkspace(request)
            } catch (failure: HttpRequestFailure) {
                // Refused outright: nothing was created, so the choices can change before retrying.
                if (CloudErrorText.rejected(failure.code)) {
                    app.vault.write(key, null)
                    pendingLaunch = JsonNull
                    uploads = null
                }
                throw failure
            }
        // Created, so nothing is left to retry; the chat waits in the workspace it was started in.
        app.vault.write(key, null)
        if (identity != app.account.cloudIdentity) return@action
        pendingLaunch = JsonNull
        uploads = null
        val sent = request.text("firstMessage").orEmpty()
        done(
            Launched(
                CloudChat(
                    created.workspaceId,
                    choice.project.projectId,
                    created.chatId ?: created.initialSessionId,
                    created.initialSessionId,
                    title = "New chat",
                    repositoryDisplayName = choice.project.displayName,
                    state = created.state ?: "queued",
                    runtimeState = "starting",
                ),
                sent,
                request.text("agent") ?: choice.agent,
                request.text("model") ?: choice.model,
            )
        )
    }

    /** Agent sign-in for cloud chats also lives in the desktop app. */
    fun connectHint(agent: String): String {
        val name = catalog.firstOrNull { it.id == agent }?.name ?: "this agent"
        return "Connect $name for cloud chats under Agent accounts, or in Zuse on your computer under Settings → Cloud."
    }

    /** Reads a picked file, refusing one over the limit without holding more of it than that. */
    private fun readLaunchFile(file: LaunchFile): ByteArray {
        val limit = CloudLaunchFiles.MAXIMUM_BYTES
        val tooLarge = ClientException("${file.name} is too large. Cloud chats take files up to 20 MB.")
        val size =
            runCatching {
                    app.contentResolver
                        .query(file.uri, arrayOf(android.provider.OpenableColumns.SIZE), null, null, null)
                        ?.use { cursor ->
                            val column = cursor.getColumnIndex(android.provider.OpenableColumns.SIZE)
                            if (column >= 0 && cursor.moveToFirst() && !cursor.isNull(column)) cursor.getLong(column)
                            else null
                        }
                }
                .getOrNull()
        if (size != null && size > limit) throw tooLarge
        val stream =
            app.contentResolver.openInputStream(file.uri) ?: throw ClientException("Could not open ${file.name}.")
        val data = stream.use { input ->
            val out = java.io.ByteArrayOutputStream()
            val buffer = ByteArray(64 * 1024)
            while (true) {
                val read = input.read(buffer)
                if (read < 0) break
                out.write(buffer, 0, read)
                // The size column can be missing or wrong; stop once the file is past the limit.
                if (out.size() > limit) throw tooLarge
            }
            out.toByteArray()
        }
        return data
    }

    /** Uploads the files under one new request's identity, which it returns with them. */
    private suspend fun uploadFiles(files: List<LaunchFile>, limit: Int?): Pair<String, List<JsonElement>> {
        val most = limit ?: CloudLaunchFiles.DEFAULT_LIMIT
        if (files.size > most)
            throw ClientException("A cloud message takes up to $most files. Remove some and send again.")
        uploading = true
        try {
            val request = uploads?.first ?: java.util.UUID.randomUUID().toString()
            val done = uploads?.second.orEmpty().toMutableMap()
            try {
                for (file in files) {
                    if (done[file.id] != null) continue
                    val data = withContext(Dispatchers.IO) { readLaunchFile(file) }
                    done[file.id] = cloud.uploadLaunchFile(data, file.name, file.id, request)
                    uploads = request to done.toMap()
                }
            } catch (failure: HttpRequestFailure) {
                // Sending again starts over under a new identity.
                if (failure.code == "cloud_launch_upload_expired") uploads = null
                throw failure
            }
            return request to files.mapNotNull { done[it.id] }
        } finally {
            uploading = false
        }
    }
}
