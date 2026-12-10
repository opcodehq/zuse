package sh.zuse.core

import kotlinx.coroutines.delay
import kotlinx.serialization.json.*

/**
 * How far a new cloud chat has come: its machine, then its agent. The agent takes the first message
 * while the machine is still getting the code, so that is only mentioned if it fails. Everything
 * here is what the server last reported, never a guess from the time that has passed.
 */
class CloudStartupProgress(row: JsonElement?, repository: String? = null, agent: String? = null) {
    enum class StepState {
        Done,
        Active,
        Pending,
        Failed,
    }

    data class Step(val id: String, val title: String, val state: StepState)

    sealed interface Retry {
        /** The machine never came up: run its first start again. */
        data class Start(val operation: String) : Retry

        /** The machine is up but its setup failed: run that again. */
        data object Setup : Retry
    }

    val steps: List<Step>
    /** Why it stopped, in words for the person waiting. */
    val failure: String?
    /** How the server offers to start it again, if it does. */
    val retry: Retry?
    /** Nothing is left to go wrong: the code is there too. */
    val settled: Boolean

    /** The agent can answer. */
    val finished: Boolean
        get() = failure == null && steps.all { it.state == StepState.Done }

    init {
        val preparation = row?.field("preparation") ?: JsonNull
        fun stage(key: String) = preparation.field(key).text("state")
        val phase = row?.text("startupPhase") ?: phase(row?.text("state"))
        val timings = row?.field("startupTimings") ?: JsonNull
        fun reached(vararg keys: String) = keys.any { timings.field(it) != JsonNull }
        var machine = StepState.Active
        var machineTitle = "Starting machine"
        var agentUp = false
        when (phase) {
            "allocating" -> machineTitle = "Waiting for a machine"
            "resuming",
            "paused",
            "sleeping" -> machineTitle = "Waking machine"
            "syncing-repository",
            "starting-agent",
            "running" -> machine = StepState.Done
            "failed" ->
                machine = if (reached("connectedAt", "repositoryReadyAt")) StepState.Done else StepState.Active
            else ->
                machine =
                    if (row?.field("runtimeIngressReady") == JsonPrimitive(true)) StepState.Done
                    else StepState.Active
        }
        if (machine == StepState.Done)
            agentUp =
                phase == "running" ||
                    (phase != "failed" && reached("agentReadyAt", "messageAcceptedAt", "firstTurnStartedAt"))
        // While setup is being run again, what failed last time is still reported.
        val repair = row?.field("runtimeRepair") ?: JsonNull
        val repairing =
            repair.text("operationId") != null &&
                repair.text("state") != "ready" &&
                repair.text("errorCode") == null &&
                repair.field("requiresAttention") != JsonPrimitive(true)
        val recovery = row?.field("allocationRecovery") ?: JsonNull
        val rejected = recovery.text("state") == "rejected"
        val unpaid =
            row?.text("statusCode") in listOf("cloud_entitlement_required", "cloud_subscription_required")
        val failedStage = listOf("repository", "environment", "credentials").firstOrNull { stage(it) == "failed" }
        val failed = row?.text("state") == "failed" || row?.text("startupPhase") == "failed"
        val stopped = !repairing && (failedStage != null || rejected || unpaid || failed)
        val operation = recovery.text("operationId")
        retry =
            when {
                !stopped || unpaid -> null
                rejected && recovery.field("retryAvailable") == JsonPrimitive(true) && operation != null ->
                    Retry.Start(operation)
                row?.field("runtimeRepairAvailable") == JsonPrimitive(true) &&
                    row.field("runtimeRepairCanEdit") == JsonPrimitive(true) -> Retry.Setup
                else -> null
            }
        failure =
            when {
                !stopped -> null
                unpaid -> "Your plan doesn’t include cloud machines right now. Your message is saved."
                else -> reason(failedStage, preparation, retry != null)
            }
        settled = !stopped && phase == "running"
        val codeFailed = stopped && failedStage in listOf("repository", "environment")
        if (stopped && (rejected || unpaid)) machine = StepState.Active
        if (stopped && !codeFailed && machine != StepState.Done) machine = StepState.Failed
        val agentState =
            when {
                machine != StepState.Done -> StepState.Pending
                stopped && !codeFailed -> StepState.Failed
                agentUp -> StepState.Done
                codeFailed -> StepState.Pending
                else -> StepState.Active
            }
        val name = agent ?: "the agent"
        val rows = mutableListOf(
            Step(
                "machine",
                when (machine) {
                    StepState.Done -> "Machine ready"
                    StepState.Failed -> "Machine didn’t start"
                    else -> machineTitle
                },
                machine,
            )
        )
        if (codeFailed) {
            val code = repository ?: "your code"
            rows.add(
                Step(
                    "code",
                    if (failedStage == "repository") "Couldn’t get $code" else "Couldn’t set up $code",
                    StepState.Failed,
                )
            )
        }
        rows.add(
            Step(
                "agent",
                when (agentState) {
                    StepState.Done -> (if (agent == null) "The agent" else name) + " ready"
                    StepState.Failed -> "Couldn’t start $name"
                    StepState.Active -> "Starting $name"
                    StepState.Pending -> "Start $name"
                },
                agentState,
            )
        )
        steps = rows
    }

    override fun equals(other: Any?): Boolean =
        other is CloudStartupProgress &&
            other.steps == steps &&
            other.failure == failure &&
            other.retry == retry &&
            other.settled == settled

    override fun hashCode(): Int = steps.hashCode() * 31 + (failure?.hashCode() ?: 0)

    private companion object {
        /** A server that doesn't name the phase still says the state. */
        fun phase(state: String?): String =
            when (state) {
                null,
                "queued" -> "allocating"
                "setup" -> "syncing-repository"
                "ready" -> "running"
                "paused",
                "resuming" -> "resuming"
                else -> "booting"
            }

        fun reason(stage: String?, preparation: JsonElement, retry: Boolean): String =
            when {
                stage == "repository" &&
                    preparation.field("repository").text("errorCode") == "repository_network_unavailable" ->
                    "The machine couldn’t reach GitHub. Your message is saved."
                stage == "repository" -> "Check that Zuse can still open this repository. Your message is saved."
                stage == "environment" -> "Your project’s setup commands failed. Your message is saved."
                stage == "credentials" -> "Your agent’s account needs to be reconnected. Your message is saved."
                retry -> "Your message is saved."
                else -> "Your message is saved. Open Zuse on your computer to fix it."
            }
    }
}

/**
 * Files for a new cloud chat's first message (`crates/protocol/src/cloud_assets.rs`). They upload
 * under the create request's idempotency key before anything is created.
 */
object CloudLaunchFiles {
    const val MAXIMUM_BYTES = 20 * 1024 * 1024
    const val CHUNK_BYTES = 512 * 1024
    /** What servers that don't advertise a limit take per message. */
    const val DEFAULT_LIMIT = 8
    /** What an agent is asked when a chat starts with files and no words. */
    const val FILES_ONLY = "Please review the attached files."

    /** The type cloud storage takes for a file, or null for one it doesn't. Other text is plain. */
    fun mimeType(name: String, data: ByteArray): String? =
        when (name.substringAfterLast('.', "").lowercase()) {
            "png" -> "image/png"
            "jpg",
            "jpeg" -> "image/jpeg"
            "gif" -> "image/gif"
            "webp" -> "image/webp"
            "avif" -> "image/avif"
            "pdf" -> "application/pdf"
            "md",
            "markdown" -> "text/markdown"
            "json" -> "application/json"
            "zip" -> "application/zip"
            else -> if (data.none { it == 0.toByte() } && utf8(data)) "text/plain" else null
        }

    private fun utf8(data: ByteArray): Boolean =
        try {
            Charsets.UTF_8.newDecoder().decode(java.nio.ByteBuffer.wrap(data))
            true
        } catch (_: java.nio.charset.CharacterCodingException) {
            false
        }

    /** Unpadded base64url, as the server reads chunks and digests. */
    fun encode(data: ByteArray): String = java.util.Base64.getUrlEncoder().withoutPadding().encodeToString(data)
}

/**
 * Uploads one file and returns what the create request's `attachments` lists for it. [uploadId]
 * must stay the same when the upload is tried again.
 */
suspend fun CloudClient.uploadLaunchFile(
    data: ByteArray,
    name: String,
    uploadId: String,
    idempotencyKey: String,
): JsonElement {
    if (data.isEmpty()) throw ClientException("$name is empty.")
    if (data.size > CloudLaunchFiles.MAXIMUM_BYTES)
        throw ClientException("$name is too large. Cloud chats take files up to 20 MB.")
    val mime =
        CloudLaunchFiles.mimeType(name, data)
            ?: throw ClientException("Cloud chats take images, PDFs, text and zip files. Remove $name.")
    val identity = mapOf("idempotencyKey" to idempotencyKey.json(), "uploadId" to uploadId.json())
    var start = 0
    var sequence = 0
    while (start < data.size) {
        val chunk = data.copyOfRange(start, minOf(start + CloudLaunchFiles.CHUNK_BYTES, data.size))
        val body =
            JsonObject(identity + mapOf("seq" to sequence.json(), "bytes" to CloudLaunchFiles.encode(chunk).json()))
        retryingUpload { request("/v1/cloud/launch-assets/chunk", "POST", body) }
        start += CloudLaunchFiles.CHUNK_BYTES
        sequence++
    }
    val digest = java.security.MessageDigest.getInstance("SHA-256").digest(data)
    val commit =
        JsonObject(
            identity +
                mapOf(
                    "mimeType" to mime.json(),
                    "originalName" to name.json(),
                    "sizeBytes" to data.size.json(),
                    "sha256" to CloudLaunchFiles.encode(digest).json(),
                )
        )
    val asset = retryingUpload { request("/v1/cloud/launch-assets/commit", "POST", commit) }.field("asset")
    if (asset.text("assetId") == null) throw ClientException("$name couldn’t be uploaded. Try again.")
    return asset
}

/** Chunks and commits are idempotent, so a dropped connection is tried again. */
private suspend fun <T> retryingUpload(send: suspend () -> T): T {
    var attempt = 1
    while (true) {
        try {
            return send()
        } catch (failure: java.io.IOException) {
            if (attempt >= 3) throw failure
            delay(attempt * 1000L)
            attempt++
        }
    }
}
