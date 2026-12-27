package sh.zuse.core

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody

class CloudClient(
    val baseUrl: String,
    private val token: suspend () -> String,
    private val http: OkHttpClient =
        RpcClient.defaultHttp()
            .newBuilder()
            .callTimeout(30, java.util.concurrent.TimeUnit.SECONDS)
            .readTimeout(30, java.util.concurrent.TimeUnit.SECONDS)
            .build(),
    private val allowLoopbackHttp: Boolean = false,
    organizationId: String? = null,
) {
    /** The organization whose workspace cloud requests act in; null means the personal workspace. */
    val organizationId: String? = organizationId?.takeIf { it.isNotEmpty() }

    /** One request to this cloud, with who asks and in which workspace. */
    private suspend fun prepared(
        path: String,
        method: String,
        body: String?,
        proof: ((String, String, String?) -> String)? = null,
        deviceToken: String? = null,
    ): Request {
        val base = baseUrl.toHttpUrl()
        val localHttp = allowLoopbackHttp && base.scheme == "http" &&
            (base.host == "127.0.0.1" || base.host == "::1")
        require((base.isHttps || localHttp) && base.username.isEmpty() && base.password.isEmpty() &&
            base.encodedPath == "/" && base.query == null && base.fragment == null) {
            "Cloud requires HTTPS."
        }
        val url = base.resolve(path) ?: throw ClientException("Invalid cloud address.")
        require(url.host == base.host && url.port == base.port && url.scheme == base.scheme)
        val credential = deviceToken ?: token()
        val builder =
            Request.Builder()
                .url(url)
                .header(
                    "Authorization",
                    "${if (deviceToken == null) "Bearer" else "DPoP"} $credential",
                )
        // Cloud routes act in the scope header's workspace (personal when absent); personal
        // computer and device routes refuse an organization scope.
        if (organizationId != null && deviceToken == null && url.encodedPath.startsWith("/v1/cloud/"))
            builder.header("x-zuse-workspace", "organization:$organizationId")
        if (proof != null) builder.header("DPoP", proof(method, url.toString(), deviceToken))
        builder.method(
            method,
            if (method == "GET" || method == "HEAD" || (method == "DELETE" && body == null)) null
            else (body ?: "{}").toRequestBody("application/json".toMediaType()),
        )
        return builder.build()
    }

    /**
     * One request of the message routes, sent as the very bytes of [body]: the reply whatever its
     * status, or null when nothing answered within 20 seconds.
     */
    suspend fun answer(method: String, path: String, body: String? = null): CloudAnswer? {
        val call = http.newCall(prepared(path, method, body))
        call.timeout().timeout(20, java.util.concurrent.TimeUnit.SECONDS)
        // Whoever stops waiting for it ends the request too.
        return suspendCancellableCoroutine { waiting ->
            waiting.invokeOnCancellation { call.cancel() }
            call.enqueue(
                object : okhttp3.Callback {
                    override fun onFailure(call: okhttp3.Call, e: java.io.IOException) = waiting.resumeWith(Result.success(null))

                    override fun onResponse(call: okhttp3.Call, response: okhttp3.Response) =
                        waiting.resumeWith(
                            Result.success(
                                try {
                                    response.use { CloudAnswer(it.code, it.body?.string().orEmpty()) }
                                } catch (_: java.io.IOException) {
                                    null
                                }
                            )
                        )
                }
            )
        }
    }

    suspend fun request(
        path: String,
        method: String = "GET",
        body: JsonElement? = null,
        proof: ((String, String, String?) -> String)? = null,
        deviceToken: String? = null,
    ): JsonElement {
        val request = prepared(path, method, body?.toString(), proof, deviceToken)
        return withContext(Dispatchers.IO) {
            http.newCall(request).execute().use { response ->
                if (!response.isSuccessful) {
                    val detail =
                        runCatching { WireJson.parseToJsonElement(response.body?.string().orEmpty()) }
                            .getOrNull()
                    val code = detail?.text("error") ?: detail?.text("code")
                    val reason = detail?.text("message") ?: detail?.field("error")?.text("message")
                    throw HttpRequestFailure(
                        response.code,
                        when {
                            response.code == 401 -> "Your account session expired. Sign in again."
                            code != null && reason == null -> CloudErrorText.message(code)
                            reason != null -> reason.take(500)
                            else -> "Cloud request failed (${response.code})."
                        },
                        if (response.code == 403 || response.code == 404) "access-unavailable" else code,
                        code,
                    )
                }
                val text = response.body?.string().orEmpty()
                if (text.isBlank()) JsonNull else WireJson.parseToJsonElement(text)
            }
        }
    }

    /**
     * Asks for the signed-in account and everything in it to be permanently deleted. Returning
     * means the server accepted; clearing the account's computers carries on there.
     */
    suspend fun deleteAccount() {
        request("/v1/account", "DELETE")
    }

    /**
     * The account's cloud chats. Workspace rows only carry a `projectId`, so the projects list is
     * fetched alongside to name each chat's repository; when that fails the chats still load,
     * under a generic name rather than the raw id.
     */
    suspend fun chats(scope: CloudChatScope = CloudChatScope.Active): List<CloudChat> {
        val rows = request("/v1/cloud/workspaces").array("workspaces")
        if (rows.isEmpty()) return emptyList()
        val listed =
            try {
                projects()
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                null
            }
        return chats(rows, listed, scope)
    }

    /** What a chat can run, whether or not its computer is awake; asking doesn't wake it. */
    suspend fun models(workspaceId: String): List<ModelProvider> =
        request("/v1/cloud/workspaces/${encodeSegment(workspaceId)}/model-catalog").decode<CloudChatModels>().listed().modelProviders()

    suspend fun environments(): List<RemoteEnvironment> =
        request("/v1/environments").field("environments").decode()

    /**
     * Removes a linked computer from the account, for every device. Removing one that is already
     * gone succeeds.
     */
    suspend fun unlinkEnvironment(id: String) {
        request("/v1/client/environment-unlink", "POST", obj("environmentId" to id.json()))
    }

    /**
     * Opens the workspace's gateway once it can take one. A paused workspace is woken only when
     * [wakeIfPaused]; [progress] hears each runtime state while it starts, so a caller can tell a
     * slow wake from a stalled one.
     */
    suspend fun connect(
        workspaceId: String,
        wakeIfPaused: Boolean = true,
        progress: ((String) -> Unit)? = null,
    ): RpcClient {
        val id = encodeSegment(workspaceId)
        val workspace = waitForRuntime(workspaceId, prepareConnection(workspaceId, wakeIfPaused), progress)
        val protocol = CloudGateway.protocol(workspace)
        val ticket =
            request(
                "/v1/cloud/workspaces/$id/gateway/ticket",
                "POST",
                obj(
                    "protocol" to protocol.json(),
                    "rpcProtocol" to
                        (if (protocol == CloudGateway.RUST) CloudGateway.RPC
                            else CloudGateway.EFFECT)
                            .json(),
                ),
            )
        CloudGateway.validate(ticket, workspaceId, protocol)
        val address =
            ticket.text("wsUrl") ?: throw ClientException("Missing cloud gateway address.")
        require(address.startsWith("wss://"))
        // The ticket must point at this workspace's gateway on the API origin itself.
        val gateway = address.replaceFirst("wss://", "https://").toHttpUrl()
        val origin = baseUrl.toHttpUrl()
        if (origin.isHttps && (!gateway.host.equals(origin.host, ignoreCase = true) || gateway.port != origin.port))
            throw ClientException("Invalid cloud connection ticket.")
        val protocols =
            listOf(
                ticket.text("protocol") ?: throw ClientException("Missing gateway protocol."),
                ticket.text("credential") ?: throw ClientException("Missing gateway credential."),
            )
        val rpc =
            RpcClient(address, protocols, http = http, cloudExpiresAt = ticket.long("expiresAt"))
        try {
            rpc.connect()
            return rpc
        } catch (error: Throwable) {
            rpc.close()
            throw error
        }
    }

    private suspend fun prepareConnection(workspaceId: String, wakeIfPaused: Boolean): JsonElement {
        val workspace = request("/v1/cloud/workspaces/${encodeSegment(workspaceId)}")
        val row = if (workspace.field("workspace").text("workspaceId") == null) workspace else workspace.field("workspace")
        if (row.text("state") == "paused" && row.text("desiredState") != "ready") {
            if (!wakeIfPaused)
                throw CodedClientException("This cloud workspace is paused. Open it from Cloud to wake it.", "workspace-paused")
            control(workspaceId, CloudWorkspaceAction.Resume, java.util.UUID.randomUUID().toString())
        }
        return workspace
    }

    /**
     * Waits until the workspace can take a gateway connection: ready, or its runtime ingress
     * already up. Archived, deleted and failed workspaces stop here.
     */
    private suspend fun waitForRuntime(
        workspaceId: String,
        prepared: JsonElement,
        progress: ((String) -> Unit)?,
    ): JsonElement {
        val deadline = System.nanoTime() + 600_000_000_000L
        var workspace = prepared
        var pause = 2_000L
        while (true) {
            val row = if (workspace.field("workspace").text("workspaceId") == null) workspace else workspace.field("workspace")
            val state = row.text("state").orEmpty()
            progress?.invoke(state)
            if (state in listOf("archived", "archiving", "deleted", "deleting") ||
                row.text("desiredState") in listOf("archived", "deleted"))
                throw CodedClientException(
                    "This cloud workspace is archived. Restore it from Cloud to continue.",
                    "cloud_workspace_unavailable",
                )
            if (state == "failed") {
                val status = row.text("statusCode")?.let { " (${CloudErrorText.humanize(it)})" }.orEmpty()
                throw CodedClientException(
                    "This cloud computer failed to start$status. Wake it from Cloud to retry.",
                    "cloud_workspace_unavailable",
                )
            }
            if (state == "ready" || row.flag("runtimeIngressReady")) return row
            if (System.nanoTime() > deadline)
                throw ClientException("The cloud computer is still starting. Zuse will keep trying.")
            kotlinx.coroutines.delay(pause)
            pause = (pause * 2).coerceAtMost(5_000)
            workspace = request("/v1/cloud/workspaces/${encodeSegment(workspaceId)}")
        }
    }

    suspend fun connectEnvironment(
        id: String,
        proof: (String, String, String?) -> String,
        canonicalAccount: Boolean = false,
    ): RpcClient {
        if (canonicalAccount) {
            val encoded =
                HttpUrl.Builder()
                    .scheme("https")
                    .host("local")
                    .addPathSegment(id)
                    .build()
                    .encodedPath
                    .removePrefix("/")
            val rpc =
                RpcClient(
                    "wss://account.invalid/api/account-rpc",
                    http = http,
                    accountEnvironmentId = id,
                    accountGrant = {
                        val device = request("/v1/client/dpop-token", "POST", proof = proof)
                        val access =
                            device.text("accessToken")
                                ?: throw ClientException("Missing device grant.")
                        val registrationPath = "/v1/mobile/devices"
                        val registrationProof =
                            proof(
                                "POST",
                                baseUrl.toHttpUrl().resolve(registrationPath).toString(),
                                access,
                            )
                        val header =
                            WireJson.parseToJsonElement(
                                String(
                                    java.util.Base64.getUrlDecoder()
                                        .decode(registrationProof.substringBefore('.'))
                                )
                            )
                        val jwk = header.field("jwk")
                        val keyId =
                            java.security.MessageDigest.getInstance("SHA-256")
                                .digest(jwk.toString().toByteArray())
                                .joinToString("") { "%02x".format(it) }
                        request(
                            registrationPath,
                            "POST",
                            obj(
                                "deviceId" to "android-$keyId".json(),
                                "platform" to "android".json(),
                                "dpopJwk" to jwk,
                            ),
                            proof = proof,
                            deviceToken = access,
                        )
                        val connection =
                            request(
                                "/v1/environments/$encoded/connect",
                                "POST",
                                obj(
                                    "requireManaged" to true.json(),
                                    "wireProtocolVersion" to 1.json(),
                                ),
                                proof = proof,
                                deviceToken = access,
                            )
                        val endpoint =
                            connection.field("endpoint").text("wsBaseUrl")
                                ?: throw ClientException("Missing computer address.")
                        require(endpoint.startsWith("wss://"))
                        AccountGrant(
                            id,
                            endpoint.replaceFirst("wss://", "https://"),
                            connection.text("connectToken")
                                ?: throw ClientException("Missing connection grant."),
                            connection.long("expiresAt")
                                ?: throw ClientException("Missing grant expiry."),
                        )
                    },
                )
            try {
                rpc.connect()
                return rpc
            } catch (error: Throwable) {
                rpc.close()
                throw error
            }
        }
        val grant = request("/v1/client/dpop-token", "POST", proof = proof)
        val encoded =
            HttpUrl.Builder()
                .scheme("https")
                .host("local")
                .addPathSegment(id)
                .build()
                .encodedPath
                .removePrefix("/")
        val connection =
            request(
                "/v1/environments/$encoded/connect",
                "POST",
                proof = proof,
                deviceToken =
                    grant.text("accessToken") ?: throw ClientException("Missing device grant."),
            )
        val endpoint =
            connection.field("endpoint").text("wsBaseUrl")
                ?: throw ClientException("Missing computer address.")
        require(endpoint.startsWith("wss://"))
        val rpc =
            RpcClient(
                endpoint,
                token =
                    connection.text("connectToken")
                        ?: throw ClientException("Missing connection grant."),
            )
        try {
            rpc.connect()
            require(rpc.call("connect.describe").text("environmentId") == id) {
                "The computer identity changed."
            }
            return rpc
        } catch (error: Throwable) {
            rpc.close()
            throw error
        }
    }

    companion object {
        /**
         * Workspace rows as the chats in [scope], naming each repository from [projects] (null
         * when the projects list couldn't be loaded).
         */
        fun chats(rows: List<JsonElement>, projects: List<CloudProject>?, scope: CloudChatScope = CloudChatScope.Active): List<CloudChat> {
            val names = projects.orEmpty().associate { it.projectId to it.displayName }
            val identities =
                projects.orEmpty().mapNotNull { p -> p.repositoryIdentity?.takeIf { it.isNotEmpty() }?.let { p.projectId to it } }.toMap()
            return rows
                .filter { row ->
                    if (row.text("state") in listOf("deleted", "deleting")) return@filter false
                    val archived = row.text("state") in listOf("archived", "archiving") || row.text("desiredState") == "archived"
                    when (scope) {
                        CloudChatScope.All -> true
                        CloudChatScope.Archived -> archived
                        CloudChatScope.Active -> !archived
                    }
                }
                .map { row ->
                    val projectId = row.text("projectId").orEmpty()
                    val repository =
                        listOf(row.text("repositoryDisplayName"), names[projectId])
                            .mapNotNull { it?.trim() }
                            .firstOrNull { it.isNotEmpty() && it != projectId }
                    CloudChat(
                        workspaceId = row.text("workspaceId") ?: throw ClientException("Invalid cloud workspace record."),
                        projectId = projectId,
                        chatId = row.text("chatId") ?: throw ClientException("Invalid cloud workspace record."),
                        initialSessionId = row.text("initialSessionId") ?: throw ClientException("Invalid cloud workspace record."),
                        activeSessionId = row.text("activeSessionId"),
                        title = row.text("title") ?: "Cloud chat",
                        repositoryDisplayName = repository ?: CloudChat.UNKNOWN_REPOSITORY,
                        state = row.text("state") ?: "unknown",
                        runtimeState = row.text("runtimeState") ?: "unknown",
                        desiredState = row.text("desiredState"),
                        branch = row.text("branch")?.trim()?.takeIf { it.isNotEmpty() },
                        // Unix milliseconds; anything else (an older server's date string) is dropped.
                        lastActivityAt = (row.field("lastActivityAt") as? JsonPrimitive)?.longOrNull
                            ?: (row.field("updatedAt") as? JsonPrimitive)?.longOrNull,
                        repositoryIdentity = identities[projectId],
                        // A shape this version doesn't know must not hide the whole list.
                        sharing = runCatching { row.field("sharing").decode<CloudChatSharing>() }.getOrNull(),
                    )
                }
        }

        internal fun encodeSegment(value: String): String =
            HttpUrl.Builder().scheme("https").host("local").addPathSegment(value).build().encodedPath.removePrefix("/")
    }
}
