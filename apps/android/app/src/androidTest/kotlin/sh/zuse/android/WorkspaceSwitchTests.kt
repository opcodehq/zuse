package sh.zuse.android

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.runBlocking
import okhttp3.mockwebserver.*
import org.junit.*
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.runner.RunWith
import sh.zuse.core.*

/** Switching workspaces against a cloud API on this device; needs `-PdeploymentProfile=staging`. */
@RunWith(AndroidJUnit4::class)
class WorkspaceSwitchTests {
    @get:Rule val compose = createEmptyComposeRule()
    private val app
        get() = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as ZuseApplication

    private val server = MockWebServer()
    private val requests = CopyOnWriteArrayList<Pair<String, String?>>()
    @Volatile private var memberOfAcme = true
    /** Slows each answer by a different amount, so they come back out of order. */
    @Volatile private var slow = false

    /** Creating a chat and uploading a file wait for this. */
    @Volatile private var held = java.util.concurrent.CountDownLatch(0)
    @Volatile private var listsWorkspaces = true
    @Volatile private var hasPersonal = true

    private val context =
        """{"ownerId":"u","projects":[{"projectId":"p","displayName":"acme/web","defaultBranch":"main"}],
            "agentCatalog":{"providers":[{"id":"claude-code","name":"Claude","defaultModel":"m","models":[{"id":"m","label":"M"}]}]},
            "launchAttachmentLimit":4}"""
    private val capabilities =
        """{"providers":[{"id":"e2b","configured":true,"managedBaseReady":true,"commandAdmissionVersion":2,"preservesDisk":true,
            "sizes":[{"id":"default","label":"Standard","vcpus":2,"memoryMib":2048,"diskGib":8}]}],"canAllocate":true,"allocationBlockers":[]}"""

    private fun chat(id: String, title: String, sharing: String) =
        """{"workspaceId":"$id","projectId":"p","chatId":"chat-$id","initialSessionId":"session-$id","title":"$title","repositoryDisplayName":"$id repo","state":"paused","desiredState":"paused","sharing":$sharing}"""

    private val api =
        object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                val path = request.requestUrl!!.encodedPath
                val scope = request.getHeader("x-zuse-workspace")
                requests += "${request.method} $path" to scope
                if (slow) Thread.sleep((10L..250L).random())
                val acme = scope == "organization:org_acme"
                if (acme && !memberOfAcme)
                    return MockResponse().setResponseCode(403).setBody("""{"error":"organization_access_denied"}""")
                if (request.method == "POST" && path == "/v1/cloud/projects")
                    return MockResponse().setBody("""{"projectId":"p"}""")
                if (request.method == "POST" && path == "/v1/cloud/workspaces") {
                    held.await()
                    return MockResponse().setBody("""{"workspace":{"workspaceId":"new","state":"queued"},"chatId":"c","initialSessionId":"s"}""")
                }
                if (request.method == "POST" && "launch" in path) {
                    held.await()
                    return MockResponse().setBody("""{"asset":{"assetId":"a"}}""")
                }
                if (path == "/v1/workspaces" && !listsWorkspaces) return MockResponse().setResponseCode(503).setBody("{}")
                return when (path) {
                    "/v1/cloud/context" -> MockResponse().setBody(context)
                    "/v1/cloud/capabilities" -> MockResponse().setBody(capabilities)
                    "/v1/workspaces" ->
                        MockResponse().setBody(
                            """{"available":true,"workspaces":[{"id":"org_books","name":"Books","role":"billing"}""" +
                                (if (hasPersonal) """,{"id":"personal","name":null,"role":"owner","legacy":true}""" else "") +
                                (if (memberOfAcme) """,{"id":"org_acme","name":"Acme","role":"member"}""" else "") + "]}"
                        )
                    "/v1/cloud/workspaces" ->
                        MockResponse().setBody(
                            """{"workspaces":[${
                                if (acme) chat("team", "Team rollout", """{"yourPermission":"view","creatorDisplayName":"Ada","canManage":false}""")
                                else chat("mine", "My own chat", "null")
                            }]}"""
                        )
                    "/v1/cloud/projects" -> MockResponse().setBody("""{"projects":[]}""")
                    "/v1/environments" -> MockResponse().setBody("""{"environments":[]}""")
                    "/v1/cloud/workspaces/mine/pause" -> MockResponse().setBody("""{"workspaceId":"mine"}""")
                    else -> MockResponse().setResponseCode(404).setBody("{}")
                }
            }
        }

    @Before
    fun signIn(): Unit = runBlocking {
        assumeTrue(BuildConfig.DEPLOYMENT_PROFILE == "staging")
        server.dispatcher = api
        server.start(28700)
        val claims = """{"sub":"user_test","email":"ada@zuse.invalid","exp":4102444800}""".toByteArray().base64Url()
        app.vault.write("account", """{"access_token":"e30.$claims.test","refresh_token":"test","user":{"first_name":"Sam"}}""")
        listOf("account-workspace", "last-source", launchKey, repositoryKey).forEach { app.vault.write(it, null) }
    }

    @After
    fun signOut(): Unit = runBlocking {
        if (BuildConfig.DEPLOYMENT_PROFILE != "staging") return@runBlocking
        app.account.signOut()
        server.shutdown()
    }

    private val acme = AccountWorkspace("org_acme", "Acme", "member")
    private val identity = "${BuildConfig.API_URL}|user_test|personal"
    private val launchKey = "cloud-intent:$identity:launch"
    private val repositoryKey = "cloud-intent:$identity:repository"

    private fun saved(key: String) = runBlocking { app.vault.read(key) }

    private fun sent(name: String) = requests.filter { it.first == "POST $name" }

    private fun waitForText(text: String) =
        compose.waitUntil(20_000) { compose.onAllNodesWithText(text).fetchSemanticsNodes().isNotEmpty() }

    private fun screenshot(name: String) {
        compose.waitForIdle()
        val image = InstrumentationRegistry.getInstrumentation().uiAutomation.takeScreenshot() ?: return
        app.openFileOutput("workspace-$name.png", 0).use { image.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, it) }
    }

    @Test
    fun switchingShowsTheOtherWorkspacesChatsAndLosingAccessGoesBack() {
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            lateinit var model: WorkspaceViewModel
            scenario.onActivity { model = ViewModelProvider(it)[WorkspaceViewModel::class.java] }
            waitForText("My own chat")
            // From the Chats header, there and back.
            compose.waitUntil(20_000) { model.accountWorkspaces.size == 2 }
            compose.onNodeWithContentDescription("Workspace: Sam").performClick()
            waitForText("Acme")
            screenshot("switcher-open")
            compose.onNodeWithText("Acme").performClick()
            waitForText("Team rollout")
            screenshot("switcher-acme")
            compose.onNodeWithContentDescription("Workspace: Acme").performClick()
            waitForText("Sam")
            compose.onNodeWithText("Sam").performClick()
            waitForText("My own chat")
            screenshot("switcher-personal")
            compose.onNodeWithText("More").performClick()
            screenshot("more")
            compose.onNodeWithText("Workspace").performClick()
            waitForText("Acme")
            // Billing members have nothing to open.
            compose.onAllNodesWithText("Books").assertCountEquals(0)
            compose.onNodeWithText("Acme").performClick()
            compose.waitUntil(20_000) { model.cloudChats.singleOrNull()?.title == "Team rollout" }
            compose.onNode(hasText("Acme") and isSelectable()).assertIsSelected()
            screenshot("picker")
            // Computers are the account's: never asked for in a workspace.
            assertTrue(requests.filter { it.first == "GET /v1/environments" }.all { it.second == null })
            // The pick outlives the app.
            runBlocking {
                val next = Account(app.vault).apply { hydrate() }
                assertEquals("org_acme", next.workspace.id)
            }
            // A teammate's view-only chat offers nothing to write with.
            scenario.onActivity { model.openCloud(model.cloudChats.single()) }
            compose.onNodeWithContentDescription("Close settings").performClick()
            waitForText("View only. Ada shared this chat with you.")
            compose.onAllNodesWithText("Ask Zuse").assertCountEquals(0)
            screenshot("chats")
            memberOfAcme = false
            scenario.onActivity { model.refreshCloud() }
            compose.waitUntil(20_000) { model.cloudChats.singleOrNull()?.title == "My own chat" }
            assertTrue(model.account.workspace.isPersonal)
            assertNull(model.openCloudChat)
            assertEquals("You can’t open Acme any more. Showing Sam.", model.error)
        }
    }

    private suspend fun cachedTitles(identity: String) =
        app.vault.read("cloud-catalog:$identity")?.let(WireJson::parseToJsonElement)
            ?.field("chats")?.decode<List<CloudChat>>()?.map { it.title }

    @Test
    fun fastSwitchingNeverMixesWorkspaces() {
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            lateinit var model: WorkspaceViewModel
            scenario.onActivity { model = ViewModelProvider(it)[WorkspaceViewModel::class.java] }
            waitForText("My own chat")
            compose.waitUntil(20_000) { model.accountWorkspaces.size == 2 }
            // A computer's chats belong to the account and stay listed everywhere.
            runBlocking {
                val chats = listOf(Session("local", "web", "On my laptop", providerId = "claude", model = "m"))
                val projects = """[{"id":"web","name":"web","path":"/web"}]"""
                app.vault.write("catalog:device:pc", """{"projects":$projects,"chats":${WireJson.encodeToString(kotlinx.serialization.serializer<List<Session>>(), chats)}}""")
            }
            scenario.onActivity {
                model.devices.add(SavedDevice("pc", "Laptop", "http://127.0.0.1:9", "token"))
                model.syncConnections()
            }
            compose.waitUntil(20_000) { model.chatRows().any { it.title == "On my laptop" } }

            // Each workspace saves its list at least once; the switches below may cut later loads short.
            scenario.onActivity { model.selectWorkspace(acme) }
            compose.waitUntil(20_000) { runBlocking { cachedTitles(AccountWorkspace.identity(identity, acme)) } == listOf("Team rollout") }
            scenario.onActivity { model.selectWorkspace(AccountWorkspace.Personal) }
            compose.waitUntil(20_000) { model.cloudChats.singleOrNull()?.title == "My own chat" && !model.cloudLoading }

            slow = true
            val mixed = CopyOnWriteArrayList<String>()
            repeat(40) { round ->
                scenario.onActivity {
                    model.selectWorkspace(if (round % 2 == 0) acme else AccountWorkspace.Personal)
                    if (round % 5 == 0) model.refreshCloud()
                }
                Thread.sleep((0L..450L).random())
                scenario.onActivity {
                    val wrong = if (model.account.workspace.isPersonal) "Team rollout" else "My own chat"
                    if (model.chatRows().any { it.title == wrong }) mixed += "round $round showed $wrong"
                    if (model.chatRows().none { it.title == "On my laptop" }) mixed += "round $round lost the laptop"
                }
            }
            assertEquals(emptyList<String>(), mixed.toList())
            compose.waitUntil(20_000) { model.cloudChats.singleOrNull()?.title == "My own chat" && !model.cloudLoading }
            val mine = model.account.identity
            runBlocking {
                assertEquals(listOf("My own chat"), cachedTitles(mine))
                assertEquals(listOf("Team rollout"), cachedTitles(AccountWorkspace.identity(mine, acme)))
            }

            // An action that finishes after switching is done, not left to retry.
            val before = requests.size
            scenario.onActivity { model.requestCloudAction(model.cloudChats.single(), CloudWorkspaceAction.Pause) }
            compose.waitUntil(20_000) { requests.drop(before).any { it.first.endsWith("/pause") } }
            scenario.onActivity { model.selectWorkspace(acme) }
            assertNull(requests.drop(before).first { it.first.endsWith("/pause") }.second)
            compose.waitUntil(20_000) { model.cloudRequestsBusy.isEmpty() && model.cloudChats.singleOrNull()?.title == "Team rollout" }
            compose.waitUntil(20_000) { runBlocking { app.vault.read("cloud-intent:$mine:lifecycle:mine") } == null }
            assertTrue(model.pendingCloudActions.isEmpty())
            slow = false

            // A project picked here doesn't hide the other workspace's chats.
            compose.onNodeWithContentDescription("Showing active chats").performClick()
            compose.onAllNodesWithText("team repo").onLast().performClick()
            compose.waitUntil(20_000) { compose.onAllNodesWithText("On my laptop").fetchSemanticsNodes().isEmpty() }
            compose.onNodeWithContentDescription("Workspace: Acme").performClick()
            waitForText("Sam")
            compose.onNodeWithText("Sam").performClick()
            waitForText("My own chat")
            waitForText("On my laptop")
            scenario.onActivity {
                model.devices.clear()
                model.syncConnections()
            }
            runBlocking { app.vault.write("catalog:device:pc", null) }
            assertNull(model.error)
        }
    }

    /** Opens the app in the personal workspace, its launch choices loaded. */
    private fun launching(block: (ActivityScenario<MainActivity>, WorkspaceViewModel, CloudViewModel) -> Unit) {
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            lateinit var model: WorkspaceViewModel
            lateinit var cloud: CloudViewModel
            scenario.onActivity {
                model = ViewModelProvider(it)[WorkspaceViewModel::class.java]
                cloud = ViewModelProvider(it)[CloudViewModel::class.java]
            }
            waitForText("My own chat")
            assertEquals(identity, model.account.identity)
            compose.waitUntil(20_000) { model.accountWorkspaces.size == 2 }
            scenario.onActivity { cloud.load() }
            compose.waitUntil(20_000) { cloud.provider.isNotEmpty() && !cloud.busy }
            val allowed = AIConsent.allowed
            scenario.onActivity { AIConsent.allowed = true }
            try {
                block(scenario, model, cloud)
            } finally {
                held.countDown()
                scenario.onActivity { AIConsent.allowed = allowed }
            }
        }
    }

    private fun message(cloud: CloudViewModel, files: List<CloudViewModel.LaunchFile> = emptyList()) =
        CloudViewModel.Launch(cloud.projects.single(), "claude-code", "m", null, AccessLevel.ASK, null, "main", "Fix it", files)

    @Test
    fun aRepositoryIsConnectedWhereItWasAdded() = launching { scenario, model, cloud ->
        scenario.onActivity {
            cloud.connectRepository("https://github.com/acme/api", "main", true) { }
            model.selectWorkspace(acme)
        }
        compose.waitUntil(20_000) { sent("/v1/cloud/projects").isNotEmpty() }
        assertEquals(listOf<String?>(null), sent("/v1/cloud/projects").map { it.second })
        compose.waitUntil(20_000) { saved(repositoryKey) == null }
    }

    @Test
    fun aChatCreatedAfterSwitchingIsSettled() = launching { scenario, model, cloud ->
        held = java.util.concurrent.CountDownLatch(1)
        var opened = 0
        scenario.onActivity {
            model.newChatPrompt = "Fix it"
            cloud.launch(message(cloud), accepted = { model.newChatSent("Fix it", emptyList()) }) { opened++ }
        }
        compose.waitUntil(20_000) { sent("/v1/cloud/workspaces").isNotEmpty() }
        scenario.onActivity { model.selectWorkspace(acme) }
        compose.waitUntil(20_000) { model.account.workspace.id == acme.id }
        // The other workspace's page loads without waiting for it, or stopping it.
        scenario.onActivity { cloud.load() }
        compose.waitUntil(20_000) { cloud.provider.isNotEmpty() && !cloud.busy }
        assertNotNull(saved(launchKey))
        // Back where it was sent from, the page waits to learn how it ended.
        scenario.onActivity {
            model.selectWorkspace(AccountWorkspace.Personal)
            cloud.load()
        }
        Thread.sleep(500)
        assertTrue(cloud.busy)
        held.countDown()
        compose.waitUntil(20_000) { cloud.provider.isNotEmpty() && !cloud.busy }
        assertNull(saved(launchKey))
        assertEquals(kotlinx.serialization.json.JsonNull, cloud.pendingLaunch)
        assertEquals("", model.newChatPrompt)
        assertEquals(0, opened)
        assertEquals(listOf<String?>(null), sent("/v1/cloud/workspaces").map { it.second })
        // Something written since stays.
        scenario.onActivity {
            model.newChatPrompt = "Another"
            model.newChatSent("Fix it", emptyList())
        }
        assertEquals("Another", model.newChatPrompt)
    }

    @Test
    fun filesUploadWhereTheMessageWasWritten() = launching { scenario, model, cloud ->
        held = java.util.concurrent.CountDownLatch(1)
        val files =
            listOf("a", "b").map {
                val file = java.io.File(app.cacheDir, "$it.txt").apply { writeText(it) }
                CloudViewModel.LaunchFile(java.util.UUID.randomUUID().toString(), android.net.Uri.fromFile(file), file.name)
            }
        scenario.onActivity {
            model.newChatPrompt = "Fix it"
            cloud.launch(message(cloud, files), accepted = { fail("Nothing was created") }) { fail("Nothing was created") }
            model.selectWorkspace(acme)
        }
        val uploads = { requests.filter { it.first.startsWith("POST ") && "launch" in it.first } }
        compose.waitUntil(20_000) { uploads().isNotEmpty() }
        held.countDown()
        compose.waitUntil(20_000) { uploads().size == files.size * 2 && !cloud.busy }
        assertTrue(uploads().all { it.second == null })
        assertNull(cloud.failure)
        // A part and a commit each.
        assertEquals(files.size * 2, uploads().size)
        assertEquals(0, sent("/v1/cloud/workspaces").size)
        assertEquals("Fix it", model.newChatPrompt)
    }

    @Test
    fun refreshingTheListAfterLosingAccessShowsTheOtherWorkspacesChats() = launching { scenario, model, _ ->
        scenario.onActivity { model.selectWorkspace(acme) }
        compose.waitUntil(20_000) { model.cloudChats.singleOrNull()?.title == "Team rollout" && !model.cloudLoading }
        memberOfAcme = false
        scenario.onActivity { model.refreshWorkspaces() }
        compose.waitUntil(20_000) { model.account.workspace.isPersonal }
        compose.waitUntil(20_000) { model.cloudChats.singleOrNull()?.title == "My own chat" }
    }

    @Test
    fun aListThatLoadsLateReplacesTheChatsShownMeanwhile() {
        listsWorkspaces = false
        hasPersonal = false
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            lateinit var model: WorkspaceViewModel
            scenario.onActivity { model = ViewModelProvider(it)[WorkspaceViewModel::class.java] }
            waitForText("My own chat")
            compose.waitUntil(20_000) { !model.cloudLoading }
            listsWorkspaces = true
            scenario.onActivity { model.refreshWorkspaces() }
            compose.waitUntil(20_000) { model.account.workspace.id == acme.id }
            compose.waitUntil(20_000) { model.cloudChats.singleOrNull()?.title == "Team rollout" }
        }
    }
}
