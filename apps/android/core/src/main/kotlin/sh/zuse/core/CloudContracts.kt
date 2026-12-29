package sh.zuse.core

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

// Wire contracts for the cloud API (`crates/protocol/src/cloud*.rs`). Unknown fields are ignored
// and enum values stay strings, so a newer server can't break an older app.

/** The agents cloud connections exist for (`AgentId`), by the harness the catalog lists. */
object CloudAgent {
    /** The connection agent id for a harness, or null for one the cloud has no connections for. */
    fun of(harness: String): String? =
        when (harness) {
            "claude-code",
            "claude" -> "claude"
            "codex" -> "codex"
            "grok" -> "grok"
            else -> null
        }

    fun title(agent: String): String = agent.replaceFirstChar(Char::uppercaseChar)
}

/** `AgentConnection` plus the `connectionScope` tag `/cloud/context` adds. */
@Serializable
data class CloudAgentConnection(
    val connectionId: String,
    val agent: String,
    val state: String,
    val accountLabel: String? = null,
    val connectionScope: String? = null,
    val method: String? = null,
)

/** A repository connected to the account. */
data class CloudProject(
    val projectId: String,
    val displayName: String,
    val defaultBranch: String,
    val repositoryIdentity: String? = null,
    val repositoryUrl: String? = null,
    val canCreate: Boolean? = null,
) {
    val repository: String?
        get() = repositoryIdentity ?: repositoryUrl

    companion object {
        fun parse(value: JsonElement): CloudProject? {
            val id = value.text("projectId") ?: return null
            val identity = value.text("repositoryIdentity")
            return CloudProject(
                id,
                value.text("displayName")?.takeIf { it.isNotEmpty() } ?: identity ?: id,
                value.text("defaultBranch")?.takeIf { it.isNotEmpty() } ?: "main",
                identity,
                value.text("repositoryUrl"),
                (value.field("canCreate") as? JsonPrimitive)?.booleanOrNull,
            )
        }
    }
}

/** `CloudAgentCatalog`: launch choices for cloud computers. */
@Serializable
data class CloudAgentCatalog(val providers: List<Agent> = emptyList()) {
    @Serializable
    data class Model(
        val id: String,
        val label: String,
        val reasoningLevels: List<String>? = null,
    )

    @Serializable
    data class Agent(
        val id: String,
        val name: String,
        val defaultModel: String = "",
        val models: List<Model> = emptyList(),
    ) {
        /** `CloudAgentModels::resolve_model`: exact id, or a Claude family alias. */
        fun resolve(model: String): Model? {
            models.firstOrNull { it.id == model }?.let { return it }
            if (id != "claude-code" || model !in listOf("sonnet", "opus", "haiku", "fable")) return null
            return models.firstOrNull { it.id.startsWith("claude-$model-") }
        }
    }

    /** The model picker's catalog for a cloud launch: one provider per agent harness. */
    fun modelProviders(): List<ModelProvider> {
        val names = listOf("minimal", "low", "medium", "high", "xhigh", "max", "ultra", "persistent", "ultracode")
        return providers.mapNotNull { agent ->
            if (agent.models.isEmpty()) return@mapNotNull null
            val models =
                agent.models.map { model ->
                    // Prompt-prefix levels don't map to the launch request's `reasoning` field.
                    val levels = model.reasoningLevels.orEmpty().filter { it in names }
                    ModelProvider.Model(
                        model.id,
                        model.label,
                        if (levels.size > 1)
                            listOf(
                                ModelProvider.OptionDescriptor(
                                    "reasoning",
                                    "select",
                                    if ("medium" in levels) "medium" else levels.first(),
                                    levels.map { ModelProvider.Option(it, CloudErrorText.reasoningLabel(it)) },
                                )
                            )
                        else emptyList(),
                    )
                }
            ModelProvider(agent.id, agent.name, agent.resolve(agent.defaultModel)?.id ?: models[0].id, models)
        }
    }
}

/**
 * The models one cloud chat can run, as `…/model-catalog` lists them whether or not its computer is
 * awake: the server holds a message's model to the same list. The rules are `Offers::picker_catalog`
 * in crates/protocol/src/cloud_launch.rs, and the cases both are held to
 * crates/protocol/fixtures/messages/chat-models.json.
 */
@Serializable
data class CloudChatModels(val catalog: CloudAgentCatalog? = null, val offers: Offers? = null) {
    @Serializable
    data class Payer(
        val kind: String = "",
        val connectionId: String? = null,
        val owner: String? = null,
        val label: String? = null,
    )

    @Serializable
    data class Offer(
        val agent: String,
        val name: String,
        val payer: Payer = Payer(),
        val models: List<CloudAgentCatalog.Model> = emptyList(),
        val defaultModel: String? = null,
    ) {
        val usable: Boolean
            get() = payer.kind in listOf("connection", "credits") && models.isNotEmpty()
    }

    @Serializable data class Offers(val offers: List<Offer> = emptyList())

    fun listed(): CloudAgentCatalog {
        val agents = linkedMapOf<String, CloudAgentCatalog.Agent>()
        for (offer in offers?.offers.orEmpty().filter { it.usable }) for (model in offer.models) {
            // Credit and native subscription models run in Zuse's own harness, whoever pays.
            val native = runsInZuse(offer.agent, model.id)
            val id = if (native) "zuse" else offer.agent
            val known = agents[id] ?: CloudAgentCatalog.Agent(id, if (native) "Zuse" else offer.name)
            agents[id] =
                known.copy(
                    models = if (known.models.any { it.id == model.id }) known.models else known.models + model,
                    defaultModel = known.defaultModel.ifEmpty { model.id.takeIf { it == offer.defaultModel }.orEmpty() },
                )
        }
        if (agents.isEmpty()) return CloudAgentCatalog(catalog?.providers.orEmpty().filter { it.models.isNotEmpty() })
        // Credits are never a default; a subscription model always is.
        return CloudAgentCatalog(
            agents.values.map { agent ->
                agent.copy(
                    defaultModel =
                        agent.defaultModel.ifEmpty { agent.models.firstOrNull { !it.id.startsWith("managed/") }?.id.orEmpty() }
                )
            }
        )
    }

    private fun runsInZuse(agent: String, model: String): Boolean =
        when (agent) {
            "codex" -> model.startsWith("chatgpt/")
            "grok" -> model.startsWith("supergrok/")
            "zuse" -> listOf("managed/", "chatgpt/", "supergrok/").any(model::startsWith)
            else -> false
        }
}

/** `ComputerSize`: a provider's own size. */
@Serializable
data class CloudComputerSize(
    val id: String,
    val label: String,
    val vcpus: Int = 0,
    val memoryMib: Int = 0,
    val diskGib: Int = 0,
)

/** `SizeOption`: a plan size for new computers, the same for every provider. */
@Serializable
data class CloudSizeOption(
    val id: String,
    val label: String,
    val vcpus: Int = 0,
    val memoryMib: Int = 0,
    val available: Boolean = true,
    val requiresPlan: String? = null,
)

/** `ProviderCapabilities`. Provider ids are internal and never shown. */
@Serializable
data class CloudProviderCapability(
    val id: String,
    val configured: Boolean = false,
    val managedBaseReady: Boolean = false,
    val commandAdmissionVersion: Int? = null,
    val preservesDisk: Boolean = false,
    val sizes: List<CloudComputerSize> = emptyList(),
    val unavailableReason: String? = null,
) {
    val canCreate: Boolean
        get() = configured && managedBaseReady && preservesDisk && sizes.isNotEmpty()
}

/** `CloudCapabilities`, from `/cloud/capabilities` or `computerCapabilities` in context. */
@Serializable
data class CloudCapabilities(
    val providers: List<CloudProviderCapability> = emptyList(),
    val canAllocate: Boolean? = null,
    val allocationBlockers: List<String>? = null,
    val defaultProvider: String? = null,
    val computerSizes: List<CloudSizeOption>? = null,
)

/** `/cloud/context`: everything a launch picker needs. */
data class CloudContext(
    val ownerId: String? = null,
    val projects: List<CloudProject> = emptyList(),
    val agentCatalog: CloudAgentCatalog? = null,
    val providerAgentCatalogs: Map<String, CloudAgentCatalog>? = null,
    val computerCapabilities: CloudCapabilities? = null,
    /** Null when the server has no agent-connection authority; launches then omit a connection. */
    val agentConnections: List<CloudAgentConnection>? = null,
    val commandAdmissionVersion: Int? = null,
    /** How many files a new chat's first message may carry. */
    val launchAttachmentLimit: Int? = null,
) {
    companion object {
        fun parse(value: JsonElement): CloudContext {
            fun <T> optional(key: String, read: (JsonElement) -> T): T? =
                value.field(key).takeIf { it != JsonNull }?.let(read)
            return CloudContext(
                value.text("ownerId"),
                value.array("projects").mapNotNull(CloudProject::parse),
                optional("agentCatalog") { it.decode<CloudAgentCatalog>() },
                optional("providerAgentCatalogs") { it.decode<Map<String, CloudAgentCatalog>>() },
                optional("computerCapabilities") { it.decode<CloudCapabilities>() },
                optional("agentConnections") { it.decode<List<CloudAgentConnection>>() },
                value.long("commandAdmissionVersion")?.toInt(),
                value.long("launchAttachmentLimit")?.toInt(),
            )
        }
    }
}

/** `CloudWorkspaceCreateRequest` (`deny_unknown_fields`), without its idempotency key. */
data class CloudWorkspaceCreateRequest(
    val projectId: String,
    val providerId: String,
    val baseRef: String,
    val agent: String,
    val model: String,
    val agentConnectionId: String? = null,
    val sizeId: String? = null,
    val reasoning: String? = null,
    val firstMessage: String? = null,
    val initialMessageDelivery: String? = null,
    val runtimeMode: String = "approval-required",
    /** Uploaded files, as their commits returned them. */
    val attachments: List<JsonElement> = emptyList(),
) {
    val body: JsonObject
        get() =
            obj(
                "projectId" to projectId.json(),
                "providerId" to providerId.json(),
                "baseRef" to baseRef.json(),
                "agent" to agent.json(),
                "model" to model.json(),
                "runtimeMode" to runtimeMode.json(),
                "agentConnectionId" to agentConnectionId?.json(),
                "sizeId" to sizeId?.json(),
                "reasoning" to reasoning?.json(),
                "firstMessage" to firstMessage?.json(),
                "initialMessageDelivery" to initialMessageDelivery?.json(),
                "attachments" to if (attachments.isEmpty()) null else JsonArray(attachments),
            )

    companion object {
        /** Every field the server accepts; anything else is rejected. */
        val acceptedFields =
            setOf(
                "agentConnectionId", "environmentRevision", "attachments", "pendingAttachments",
                "projectId", "providerId", "baseRef", "agent", "model", "reasoning", "modelOptions",
                "idempotencyKey", "branch", "sizeId", "runtimeMode", "permissions", "secretBindings",
                "localDeviceId", "firstMessage", "initialMessageDelivery", "forkSource",
            )
        const val SERVER_ADMITTED = "server-admitted-v2"

        /** Reads back a saved body; null when it isn't one this app can retry as is. */
        fun parse(body: JsonElement): CloudWorkspaceCreateRequest? {
            val fields = body as? JsonObject ?: return null
            if (!acceptedFields.containsAll(fields.keys)) return null
            return CloudWorkspaceCreateRequest(
                body.text("projectId") ?: return null,
                body.text("providerId") ?: return null,
                body.text("baseRef") ?: return null,
                body.text("agent") ?: return null,
                body.text("model") ?: return null,
                body.text("agentConnectionId"),
                body.text("sizeId"),
                body.text("reasoning"),
                body.text("firstMessage"),
                body.text("initialMessageDelivery"),
                body.text("runtimeMode") ?: "approval-required",
                body.array("attachments"),
            )
        }

        /** `refs/heads/<branch>` for a branch name, as the desktop app sends it. */
        fun baseRef(branch: String): String {
            val name = branch.trim()
            return if (name.startsWith("refs/")) name else "refs/heads/$name"
        }
    }
}

/** The create response: `{workspace, chatId, initialSessionId, initialMessageDelivery?}`. */
data class CloudWorkspaceCreated(
    val workspaceId: String,
    val chatId: String?,
    val initialSessionId: String,
    val state: String?,
) {
    companion object {
        fun parse(value: JsonElement): CloudWorkspaceCreated {
            val workspace = value.field("workspace")
            val id = workspace.text("workspaceId")
            val session = value.text("initialSessionId") ?: workspace.text("initialSessionId")
            if (id == null || session == null)
                throw ClientException(
                    "The workspace response was incomplete. Refresh your cloud list before trying again."
                )
            return CloudWorkspaceCreated(
                id,
                value.text("chatId") ?: workspace.text("chatId"),
                session,
                workspace.text("state"),
            )
        }
    }
}

/** A launch choice that can't be made, with the server's code for it. */
class CloudChoiceException(message: String, val code: String) : ClientException(message)

/** Launch choices derived from server data, mirroring the desktop picker's rules. */
class CloudLaunchOptions(val context: CloudContext, val capabilities: CloudCapabilities? = null) {
    private val computers: CloudCapabilities?
        get() = capabilities ?: context.computerCapabilities

    /** The account's default provider when it can create computers, else the first that can. */
    fun provider(): Result<String> {
        val rows = computers?.providers.orEmpty().sortedBy { it.id }
        val ready = rows.filter { it.canCreate && catalog(it.id)?.providers?.isNotEmpty() == true }
        computers?.defaultProvider?.let { id -> if (ready.any { it.id == id }) return Result.success(id) }
        ready.firstOrNull()?.let { return Result.success(it.id) }
        val reason = rows.mapNotNull { it.unavailableReason }.firstOrNull { it.isNotBlank() }
        return Result.failure(CloudChoiceException(reason ?: NOT_READY, "cloud_provider_unavailable"))
    }

    /** Why new computers can't start right now, or null when they can. */
    val allocationProblem: String?
        get() {
            if (computers?.canAllocate != false) return null
            return computers?.allocationBlockers?.firstOrNull()?.let(CloudErrorText::message) ?: NOT_READY
        }

    /** The launch catalog for a provider: its own when the server lists one per provider. */
    fun catalog(provider: String): CloudAgentCatalog? =
        context.providerAgentCatalogs?.let { return it[provider] } ?: context.agentCatalog

    /** Plan sizes the account can pick (empty from older servers). */
    val planSizes: List<CloudSizeOption>
        get() = computers?.computerSizes.orEmpty()

    /** Sizes to offer: plan sizes, or the provider's own when there are none. */
    fun sizeChoices(provider: String): List<CloudSizeOption> {
        if (planSizes.isNotEmpty()) return planSizes
        return computers?.providers?.firstOrNull { it.id == provider }?.sizes.orEmpty()
            .filter { it.id.isNotBlank() && it.vcpus > 0 && it.memoryMib > 0 && it.diskGib > 0 }
            .map { CloudSizeOption(it.id, it.label, it.vcpus, it.memoryMib) }
    }

    /** The size to send: the preferred one while allowed, else `default`, else the first allowed. */
    fun size(provider: String, preferred: String?): Result<String> {
        val choices = sizeChoices(provider)
        choices.firstOrNull { it.id == preferred }?.let { choice ->
            return if (choice.available) Result.success(choice.id)
            else
                Result.failure(
                    CloudChoiceException(
                        "${choice.label} needs a different plan. Choose another size or upgrade in Billing.",
                        "cloud_size_unavailable",
                    )
                )
        }
        val allowed = choices.filter { it.available }
        (allowed.firstOrNull { it.id == "default" } ?: allowed.firstOrNull())?.let {
            return Result.success(it.id)
        }
        return Result.failure(
            CloudChoiceException(
                "No cloud computer size is available right now. Try again shortly.",
                "cloud_size_unavailable",
            )
        )
    }

    /** Whether launches use server-admitted first messages (`commandAdmissionVersion` 2 for both). */
    fun serverAdmission(provider: String): Boolean =
        context.commandAdmissionVersion == 2 &&
            computers?.providers?.any { it.id == provider && it.commandAdmissionVersion == 2 } == true

    /** Whether the server gates launches on an agent connection. */
    val requiresConnection: Boolean
        get() = context.agentConnections != null

    /**
     * The usable connection for an agent harness: the workspace's own first, then personal, each in
     * stable id order.
     */
    fun connection(harness: String): CloudAgentConnection? = connections(harness).firstOrNull()

    /**
     * The connection to start on: the one [picked], else the first. One picked that is gone is
     * never replaced by another.
     */
    fun connection(harness: String, picked: String?): CloudAgentConnection? =
        connections(harness).let { usable -> if (picked == null) usable.firstOrNull() else usable.firstOrNull { it.connectionId == picked } }

    /** Every usable connection for an agent harness, in that order. */
    fun connections(harness: String): List<CloudAgentConnection> {
        val agent = CloudAgent.of(harness) ?: return emptyList()
        val organization = context.ownerId?.startsWith("organization:") == true
        return context.agentConnections.orEmpty()
            .filter {
                it.agent == agent &&
                    it.state == "connected" &&
                    it.connectionId.isNotEmpty() &&
                    it.connectionId.trim() == it.connectionId
            }
            .mapNotNull { row ->
                when (row.connectionScope) {
                    "organization" -> if (organization) 0 to row else null
                    "personal" -> (if (organization) 1 else 0) to row
                    null -> if (!organization) 0 to row else null
                    else -> null
                }
            }
            .sortedWith(compareBy({ it.first }, { it.second.connectionId }))
            .map { it.second }
    }

    companion object {
        private const val NOT_READY =
            "Cloud computers are not ready for this account yet. Try again later or ask your administrator."
    }
}

/** Readable text for the cloud API's snake_case error codes. */
object CloudErrorText {
    fun message(code: String): String =
        when (code) {
            "agent_connection_required" -> "Connect this agent before starting a cloud chat."
            "cloud_workspace_creation_disabled" -> "Starting cloud chats isn't available for this account yet."
            "cloud_provider_unavailable",
            "cloud_size_unavailable" -> "Cloud computers aren't available right now. Try again shortly."
            "cloud_launch_attachments_limited",
            "too_many_launch_assets",
            "cloud_task_assets_too_large" -> "That’s more files than one cloud message takes. Remove some and send again."
            "cloud_launch_attachments_runtime_update_required" ->
                "This repository’s cloud computer needs an update before new chats can take files."
            "cloud_launch_upload_expired",
            "launch_asset_unavailable",
            "launch_asset_released" -> "The files couldn’t be uploaded. Send again."
            "runtime_agent_unsupported" -> "This agent can't run in the cloud yet."
            "organization_workspaces_disabled" -> "Cloud isn't enabled for this organization."
            "workspace_access_denied" -> "Your role doesn't allow this. Ask an admin."
            else -> humanize(code)
        }

    fun humanize(code: String): String =
        code.replace('_', ' ').replace('-', ' ').replaceFirstChar(Char::uppercaseChar)

    fun reasoningLabel(level: String): String =
        when (level) {
            "xhigh" -> "X-High"
            "persistent" -> "Persistent (24h)"
            "ultracode" -> "Ultracode"
            else -> level.replaceFirstChar(Char::uppercaseChar)
        }

    /**
     * Definite refusals of a create request: it was validated and rejected, so no workspace exists
     * and the choices can change before trying again.
     */
    fun rejected(code: String?): Boolean {
        if (code == null) return false
        return code == "agent_connection_required" ||
            code.startsWith("invalid_") ||
            code in
                setOf(
                    "cloud_launch_upload_expired", "cloud_launch_attachments_limited",
                    "cloud_launch_attachments_runtime_update_required", "cloud_task_assets_too_large",
                    "too_many_launch_assets", "launch_asset_unavailable", "launch_asset_released",
                    "cloud_provider_unavailable", "cloud_size_unavailable", "runtime_agent_unsupported",
                    "runtime_permission_import_required", "access-unavailable",
                )
    }
}

private fun segment(value: String): String = java.net.URLEncoder.encode(value, "UTF-8").replace("+", "%20")

suspend fun CloudClient.context(): CloudContext = CloudContext.parse(request("/v1/cloud/context"))

suspend fun CloudClient.capabilities(): CloudCapabilities =
    request("/v1/cloud/capabilities").decode()

suspend fun CloudClient.projects(): List<CloudProject> =
    request("/v1/cloud/projects").array("projects").mapNotNull(CloudProject::parse)

/** POST `/cloud/workspaces` with a saved intent's body (including its idempotency key). */
suspend fun CloudClient.createWorkspace(body: JsonObject): CloudWorkspaceCreated =
    CloudWorkspaceCreated.parse(request("/v1/cloud/workspaces", "POST", body))

/** The workspace as it is now. */
suspend fun CloudClient.workspace(id: String): JsonElement {
    val value = request("/v1/cloud/workspaces/${segment(id)}")
    return if (value.field("workspace").text("workspaceId") == null) value else value.field("workspace")
}

/**
 * Starts a cloud chat that failed to start again. Its message isn't sent twice, and repeating the
 * same [commandId] is harmless.
 */
suspend fun CloudClient.retryStart(workspaceId: String, retry: CloudStartupProgress.Retry, commandId: String) {
    val path = "/v1/cloud/workspaces/${segment(workspaceId)}"
    when (retry) {
        is CloudStartupProgress.Retry.Start ->
            request("$path/allocations/${segment(retry.operation)}/retry", "POST", obj("commandId" to commandId.json()))
        CloudStartupProgress.Retry.Setup ->
            request("$path/runtime-repairs", "POST", obj("idempotencyKey" to commandId.json()))
    }
}
