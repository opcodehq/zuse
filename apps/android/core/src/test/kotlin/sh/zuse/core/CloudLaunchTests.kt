package sh.zuse.core

import kotlin.test.*
import kotlinx.serialization.json.*

class CloudLaunchTests {
    private fun progress(json: String?) =
        CloudStartupProgress(json?.let(WireJson::parseToJsonElement), repository = "acme/web", agent = "Codex")


    @Test
    fun `cloud startup walks through machine and agent`() {
        val cases =
            listOf(
                Triple<String?, List<String>, List<CloudStartupProgress.StepState>>(null, listOf("Waiting for a machine", "Start Codex"), listOf(CloudStartupProgress.StepState.Active, CloudStartupProgress.StepState.Pending)),
                Triple(
                    """{"state":"provisioning","startupPhase":"booting"}""",
                    listOf("Starting machine", "Start Codex"),
                    listOf(CloudStartupProgress.StepState.Active, CloudStartupProgress.StepState.Pending),
                ),
                Triple(
                    """{"state":"provisioning","startupPhase":"authenticating-runtime","runtimeIngressReady":true}""",
                    listOf("Machine ready", "Starting Codex"),
                    listOf(CloudStartupProgress.StepState.Done, CloudStartupProgress.StepState.Active),
                ),
                Triple(
                    """{"state":"provisioning","startupPhase":"resuming","runtimeIngressReady":true}""",
                    listOf("Waking machine", "Start Codex"),
                    listOf(CloudStartupProgress.StepState.Active, CloudStartupProgress.StepState.Pending),
                ),
            )
        for ((json, titles, states) in cases) {
            val value = progress(json)
            assertEquals(titles, value.steps.map { it.title })
            assertEquals(states, value.steps.map { it.state })
            assertTrue(value.failure == null && !value.finished && !value.settled)
        }
        val running = progress("""{"state":"ready","startupPhase":"running"}""")
        assertTrue(running.finished && running.settled)
    }

    @Test
    fun `cloud startup does not wait for the code`() {
        val getting =
            """"state":"provisioning","startupPhase":"syncing-repository","preparation":{"repository":{"state":"running"}}"""
        val starting = progress("{$getting}")
        assertEquals(listOf("Machine ready", "Starting Codex"), starting.steps.map { it.title })
        assertFalse(starting.finished)
        for (key in listOf("agentReadyAt", "messageAcceptedAt", "firstTurnStartedAt")) {
            val up = progress("""{$getting,"startupTimings":{"$key":1}}""")
            assertTrue(up.finished && !up.settled)
        }
    }

    @Test
    fun `cloud startup without phases follows the state`() {
        assertEquals("Waiting for a machine", progress("""{"state":"queued"}""").steps[0].title)
        assertEquals("Starting machine", progress("""{"state":"provisioning"}""").steps[0].title)
        assertEquals(CloudStartupProgress.StepState.Active, progress("""{"state":"setup"}""").steps[1].state)
        assertTrue(progress("""{"state":"ready"}""").finished)
    }

    @Test
    fun `cloud startup failures say which step stopped`() {
        val machine = progress("""{"state":"failed","startupPhase":"failed"}""")
        assertEquals(listOf(CloudStartupProgress.StepState.Failed, CloudStartupProgress.StepState.Pending), machine.steps.map { it.state })
        assertTrue(machine.failure != null && !machine.finished)
        val code =
            progress(
                """{"state":"provisioning","startupPhase":"syncing-repository","startupTimings":{"agentReadyAt":1},"preparation":{"repository":{"state":"failed","errorCode":"repository_network_unavailable"}}}"""
            )
        assertEquals(listOf("Machine ready", "Couldn’t get acme/web", "Codex ready"), code.steps.map { it.title })
        assertEquals(listOf(CloudStartupProgress.StepState.Done, CloudStartupProgress.StepState.Failed, CloudStartupProgress.StepState.Done), code.steps.map { it.state })
        assertEquals("The machine couldn’t reach GitHub. Your message is saved.", code.failure)
        val agent =
            progress(
                """{"state":"setup","startupPhase":"starting-agent","preparation":{"repository":{"state":"completed"},"credentials":{"state":"failed"}}}"""
            )
        assertEquals(listOf(CloudStartupProgress.StepState.Done, CloudStartupProgress.StepState.Failed), agent.steps.map { it.state })
    }

    @Test
    fun `cloud startup offers only the retry the server does`() {
        val rejected =
            progress(
                """{"state":"provisioning","startupPhase":"allocating","allocationRecovery":{"state":"rejected","operationId":"op","retryAvailable":true}}"""
            )
        assertEquals(listOf(CloudStartupProgress.StepState.Failed, CloudStartupProgress.StepState.Pending), rejected.steps.map { it.state })
        assertEquals(CloudStartupProgress.Retry.Start("op"), rejected.retry)
        val setup =
            """"state":"setup","startupPhase":"syncing-repository","runtimeRepairAvailable":true,"runtimeRepairCanEdit":true,"preparation":{"repository":{"state":"failed"}}"""
        assertEquals(CloudStartupProgress.Retry.Setup, progress("{$setup}").retry)
        val again = progress("""{$setup,"runtimeRepair":{"operationId":"r","state":"starting"}}""")
        assertTrue(again.failure == null && again.retry == null)
        val unpaid = progress("""{"state":"queued","statusCode":"cloud_subscription_required"}""")
        assertTrue(unpaid.failure != null && unpaid.retry == null)
        assertNull(progress("""{"state":"failed","startupPhase":"failed"}""").retry)
    }

    private val capabilities =
        """{"providers":[
            {"id":"boxd","configured":true,"managedBaseReady":false,"commandAdmissionVersion":2,"preservesDisk":true,
             "sizes":[{"id":"default","label":"Standard","vcpus":2,"memoryMib":2048,"diskGib":8}],
             "unavailableReason":"Not enabled for this account."},
            {"id":"e2b","configured":true,"managedBaseReady":true,"commandAdmissionVersion":2,"preservesDisk":true,
             "sizes":[{"id":"default","label":"Standard","vcpus":2,"memoryMib":2048,"diskGib":8}]}],
           "canAllocate":true,"allocationBlockers":[],
           "computerSizes":[
            {"id":"default","label":"Standard","vcpus":4,"memoryMib":16384,"available":true},
            {"id":"large","label":"Large","vcpus":8,"memoryMib":32768,"available":false,"requiresPlan":"cloud-max"}]}"""

    private val catalog =
        """{"providers":[
            {"id":"claude-code","name":"Claude","defaultModel":"sonnet","models":[
              {"id":"claude-sonnet-5","label":"Sonnet 5","reasoningLevels":["low","medium","high","ultrathink"]},
              {"id":"claude-haiku-5","label":"Haiku 5"}]},
            {"id":"codex","name":"Codex","defaultModel":"gpt-codex","models":[
              {"id":"gpt-codex","label":"Codex","reasoningLevels":["low","medium","high"]}]}]}"""

    private fun context(owner: String = "user_1", connections: String = "null") =
        CloudContext.parse(
            WireJson.parseToJsonElement(
                """{"ownerId":"$owner",
                 "projects":[{"projectId":"proj_1","repositoryIdentity":"github.com/acme/web","displayName":"acme/web","defaultBranch":"trunk"},
                   {"projectId":"proj_2","displayName":"","defaultBranch":"","repositoryIdentity":"github.com/acme/api"}],
                 "agentCatalog":$catalog,"providerAgentCatalogs":{"e2b":$catalog,"boxd":$catalog},
                 "computerCapabilities":$capabilities,"commandAdmissionVersion":2,"launchAttachmentLimit":4,
                 "agentConnections":$connections}"""
            )
        )

    @Test
    fun `launch options follow the server's choices`() {
        val options = CloudLaunchOptions(context())
        assertEquals("e2b", options.provider().getOrThrow())
        assertEquals(listOf("acme/web", "github.com/acme/api"), options.context.projects.map { it.displayName })
        assertEquals("main", options.context.projects[1].defaultBranch)
        assertEquals("default", options.size("e2b", null).getOrThrow())
        assertTrue(options.size("e2b", "large").isFailure)
        assertTrue(options.serverAdmission("e2b"))
        assertFalse(options.requiresConnection)
        assertNull(options.allocationProblem)
        assertEquals(4, options.context.launchAttachmentLimit)
        val providers = options.catalog("e2b")!!.modelProviders()
        assertEquals("claude-sonnet-5", providers[0].defaultModel)
        // Prompt-prefix levels aren't offered.
        assertEquals(listOf("low", "medium", "high"), providers[0].models[0].reasoning?.options?.map { it.id })
        assertEquals("medium", providers[0].models[0].reasoning?.defaultId)
        assertNull(providers[0].models[1].reasoning)
    }

    @Test
    fun `launches use the workspace's own agent connection first`() {
        fun row(id: String, agent: String, scope: String?, state: String = "connected") =
            """{"connectionId":"$id","agent":"$agent","method":"api-key","state":"$state"${scope?.let { ""","connectionScope":"$it"""" } ?: ""}}"""
        val personal = CloudLaunchOptions(context(connections = "[${row("b", "claude", null)},${row("a", "claude", null, "expired")}]"))
        assertTrue(personal.requiresConnection)
        assertEquals("b", personal.connection("claude-code")?.connectionId)
        assertNull(personal.connection("codex"))
        val organization =
            CloudLaunchOptions(
                context(
                    owner = "organization:o",
                    connections = "[${row("p", "codex", "personal")},${row("w", "codex", "organization")},${row("x", "codex", null)}]",
                )
            )
        assertEquals("w", organization.connection("codex")?.connectionId)
        // Any of them can be picked; one that is gone is never replaced by another.
        assertEquals(listOf("w", "p"), organization.logins().map { it.id })
        assertEquals(listOf("Workspace · API key", "API key"), organization.logins().map { it.name })
        assertEquals("p", organization.connection("codex", "p")?.connectionId)
        assertEquals("w", organization.connection("codex", null)?.connectionId)
        assertNull(organization.connection("codex", "gone"))
    }

    @Test
    fun `workspace create requests match the deny unknown fields contract`() {
        val request =
            CloudWorkspaceCreateRequest(
                "proj_1",
                "e2b",
                CloudWorkspaceCreateRequest.baseRef("main"),
                "claude-code",
                "claude-sonnet-5",
                agentConnectionId = "conn_a",
                sizeId = "default",
                reasoning = "high",
                firstMessage = "Hello",
                initialMessageDelivery = CloudWorkspaceCreateRequest.SERVER_ADMITTED,
                runtimeMode = AccessLevel.cloudRuntimeMode(AccessLevel.FULL),
            )
        val body = request.body
        assertTrue(CloudWorkspaceCreateRequest.acceptedFields.containsAll(body.keys))
        assertEquals("refs/heads/main", body.text("baseRef"))
        assertEquals("full-access", body.text("runtimeMode"))
        val minimal = CloudWorkspaceCreateRequest("p", "boxd", "refs/heads/main", "codex", "m").body
        assertEquals(6, minimal.size)
        assertEquals(request, CloudWorkspaceCreateRequest.parse(body.setting("idempotencyKey", "key".json())))
        assertNull(CloudWorkspaceCreateRequest.parse(body.setting("sealedSecret", JsonNull)))
        assertEquals("refs/tags/v1", CloudWorkspaceCreateRequest.baseRef("refs/tags/v1"))
        assertTrue(CloudErrorText.rejected("invalid_model"))
        assertFalse(CloudErrorText.rejected("internal"))
    }

    @Test
    fun `cloud takes any file`() {
        fun type(name: String, data: ByteArray = "text".toByteArray()) = CloudLaunchFiles.mimeType(name, data)
        assertEquals("image/jpeg", type("Photo.JPG"))
        assertEquals("text/plain", type("main.swift"))
        assertEquals("application/octet-stream", type("app.bin", byteArrayOf(0, 1, 2)))
        assertEquals("-_8", CloudLaunchFiles.encode(byteArrayOf(0xfb.toByte(), 0xff.toByte())))
    }
}
