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

    /**
     * The launch page of one workspace. Whatever an operation started here sends goes to this
     * workspace, even when another is picked before it gets to send.
     */
    private inner class Page(val identity: String) {
        private val owner = app.account.identity
        val cloud =
            CloudClient(
                BuildConfig.API_URL,
                {
                    if (app.account.identity != owner) throw ClientException("The account changed. Try again.")
                    app.account.token()
                },
                allowLoopbackHttp = BuildConfig.DEBUG && BuildConfig.DEPLOYMENT_PROFILE == "staging",
                // The workspace picked on this phone: a token's org_id claim is not a choice to work there.
                organizationId = app.account.workspace.organizationId,
            )

        /** Files already uploaded, and the request they belong to, so a retry doesn't send them twice. */
        var uploads: Pair<String, Map<String, JsonElement>>? = null

        /** Coming back to a workspace makes a new page, so an earlier visit's results stay off it. */
        val shown
            get() = page === this && identity == app.account.cloudIdentity
    }

    private var page: Page? = null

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

    var busy by mutableStateOf(false)
        private set

    var failure by mutableStateOf<String?>(null)

    var pendingLaunch by mutableStateOf<JsonElement>(JsonNull)
        private set

    var pendingRepository by mutableStateOf<JsonElement>(JsonNull)
        private set

    /** Reading the choices, which picking another workspace cancels. */
    private var reading: Job? = null

    /** What is being sent per workspace. It finishes there, so its saved request is settled. */
    private val sending = HashMap<String, Job>()

    /** One thing a page does at a time. [intentKey] is its saved request, dropped when refused. */
    private class Operation(val page: Page) {
        var intentKey: String? = null
    }

    private fun action(page: Page, sends: Boolean = false, block: suspend Operation.() -> Unit): Job? {
        if (busy) return null
        busy = true
        failure = null
        val operation = Operation(page)
        val job =
            viewModelScope.launch(start = CoroutineStart.LAZY) {
                try {
                    operation.block()
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (error: Throwable) {
                    if (
                        error is HttpRequestFailure &&
                            error.status in 400..499 &&
                            error.status !in listOf(408, 409, 429)
                    ) {
                        operation.intentKey?.let { app.vault.write(it, null) }
                        if (page.shown && operation.intentKey?.endsWith(":launch") == true) pendingLaunch = JsonNull
                    }
                    if (page.shown) failure = error.message ?: "Cloud operation failed."
                } finally {
                    // A newer page keeps its own.
                    if (this@CloudViewModel.page === page) busy = false
                }
            }
        if (sends) sending[page.identity] = job
        job.start()
        return job
    }

    fun load() {
        val identity = app.account.cloudIdentity
        val page =
            page?.takeIf { it.identity == identity }
                ?: Page(identity).also {
                    // Another workspace has its own repositories and agents.
                    reading?.cancel()
                    page = it
                    options = null
                    projects = emptyList()
                    catalog = emptyList()
                    provider = ""
                    providerProblem = null
                    pendingLaunch = JsonNull
                    pendingRepository = JsonNull
                    uploading = false
                    busy = false
                    failure = null
                }
        action(page) {
            // Sent on an earlier visit and still under way: how it ends decides what is left to retry.
            sending[identity]?.join()
            loadData(page)
        }?.let { reading = it }
    }

    private suspend fun loadData(page: Page) = coroutineScope {
        // Capabilities add allocation blockers; context alone is enough when they fail.
        val contextRequest = async { page.cloud.context() }
        val capabilitiesRequest = async { runCatching { page.cloud.capabilities() }.getOrNull() }
        val context = contextRequest.await()
        val capabilities = capabilitiesRequest.await()
        val repository =
            app.vault
                .read("cloud-intent:${page.identity}:repository")
                ?.let(WireJson::parseToJsonElement)
                ?.field("body") ?: JsonNull
        val saved =
            app.vault
                .read("cloud-intent:${page.identity}:launch")
                ?.let(WireJson::parseToJsonElement)
                ?.field("body") ?: JsonNull
        if (!page.shown) return@coroutineScope
        val value = CloudLaunchOptions(context, capabilities)
        options = value
        projects = context.projects.filter { it.canCreate != false }
        value.provider().fold(
            { provider = it; providerProblem = null },
            { provider = ""; providerProblem = it.message },
        )
        catalog = (value.catalog(provider) ?: context.agentCatalog ?: CloudAgentCatalog()).modelProviders()
        pendingRepository = repository
        // A body saved by an older version may not match the current contract; drop it.
        val request = CloudWorkspaceCreateRequest.parse(saved)
        val stale = request == null || (request.agentConnectionId == null && value.requiresConnection)
        pendingLaunch = if (stale) JsonNull else saved
        if (stale && saved != JsonNull) app.vault.write("cloud-intent:${page.identity}:launch", null)
    }

    /** Forgets the message that didn't go through, so the choices can change again. */
    fun discardLaunch() {
        val page = page ?: return
        action(page) {
            app.vault.write("cloud-intent:${page.identity}:launch", null)
            page.uploads = null
            if (page.shown) pendingLaunch = JsonNull
        }
    }

    fun connectRepository(url: String, branch: String, private: Boolean, done: (String) -> Unit) {
        val page = page ?: return
        action(page, sends = true) {
            val key = "cloud-intent:${page.identity}:repository"
            intentKey = key
            val request =
                app.vault.prepareIntent(
                    key,
                    obj(
                        "repositoryUrl" to url.json(),
                        "defaultBranch" to branch.json(),
                        "visibility" to (if (private) "private" else "public").json(),
                    ),
                )
            val result = page.cloud.request("/v1/cloud/projects", "POST", request)
            app.vault.write(key, null)
            if (!page.shown) return@action
            loadData(page)
            if (page.shown) done(result.text("projectId") ?: result.field("project").text("projectId").orEmpty())
        }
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
        /** The connected account to run on, when one was picked. */
        val account: String? = null,
    )

    /** Where new cloud chats remember their accounts: another workspace has others. */
    val accountPlace: String
        get() = "${NewChatChoices.CLOUD_PLACE}|${app.account.cloudIdentity}"

    /** A cloud chat the server accepted; its machine starts in the background. */
    data class Launched(val chat: CloudChat, val prompt: String, val agent: String, val model: String)

    /**
     * Starts a cloud chat in the workspace on screen. [accepted] runs once the server has the
     * message, wherever the user is by then; [done] only while its page is still the one shown.
     */
    fun launch(choice: Launch, accepted: () -> Unit, done: (Launched) -> Unit) {
        val page = page ?: return
        action(page, sends = true) { launch(page, choice, accepted, done) }
    }

    private suspend fun Operation.launch(
        page: Page,
        choice: Launch,
        accepted: () -> Unit,
        done: (Launched) -> Unit,
    ) {
        // Starting a cloud chat runs an agent, so consent is asked for every launch, as on iPhone.
        if (!AIConsent.request() || !page.shown) return
        val key = "cloud-intent:${page.identity}:launch"
        intentKey = key
        val request =
            CloudWorkspaceCreateRequest.parse(pendingLaunch)?.let {
                app.vault.prepareIntent(key, pendingLaunch.jsonObject)
            } ?: run {
                val value = options ?: throw ClientException("Cloud choices are still loading.")
                var connection: String? = null
                if (value.requiresConnection) {
                    connection =
                        value.connection(choice.agent, choice.account)?.connectionId
                            ?: throw ClientException(connectHint(choice.agent, choice.account))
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
                    val (id, files) = uploadFiles(page, choice.files, value.context.launchAttachmentLimit)
                    // Nothing was asked of an agent yet; the message is still there to send.
                    if (!page.shown) return
                    app.vault.prepareIntent(key, base.copy(attachments = files).body, id = id)
                }
            }
        if (page.shown) pendingLaunch = JsonObject(request - "idempotencyKey")
        val created =
            try {
                page.cloud.createWorkspace(request)
            } catch (failure: HttpRequestFailure) {
                // Refused outright: nothing was created, so the choices can change before retrying.
                if (CloudErrorText.rejected(failure.code)) {
                    app.vault.write(key, null)
                    page.uploads = null
                    if (page.shown) pendingLaunch = JsonNull
                }
                throw failure
            }
        // Created, so nothing is left to retry; the chat waits in the workspace it was started in.
        app.vault.write(key, null)
        page.uploads = null
        accepted()
        if (!page.shown) return
        pendingLaunch = JsonNull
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
    fun connectHint(agent: String, picked: String? = null): String {
        val name = catalog.firstOrNull { it.id == agent }?.name ?: "this agent"
        if (picked != null && options?.connection(agent) != null)
            return "The $name account you picked isn’t connected any more. Choose another one under the model."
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
    private suspend fun uploadFiles(page: Page, files: List<LaunchFile>, limit: Int?): Pair<String, List<JsonElement>> {
        val most = limit ?: CloudLaunchFiles.DEFAULT_LIMIT
        if (files.size > most)
            throw ClientException("A cloud message takes up to $most files. Remove some and send again.")
        uploading = true
        try {
            val request = page.uploads?.first ?: java.util.UUID.randomUUID().toString()
            val done = page.uploads?.second.orEmpty().toMutableMap()
            try {
                for (file in files) {
                    if (done[file.id] != null) continue
                    val data = withContext(Dispatchers.IO) { readLaunchFile(file) }
                    done[file.id] = page.cloud.uploadLaunchFile(data, file.name, file.id, request)
                    page.uploads = request to done.toMap()
                }
            } catch (failure: HttpRequestFailure) {
                // Sending again starts over under a new identity.
                if (failure.code == "cloud_launch_upload_expired") page.uploads = null
                throw failure
            }
            return request to files.mapNotNull { done[it.id] }
        } finally {
            if (this.page === page) uploading = false
        }
    }
}
