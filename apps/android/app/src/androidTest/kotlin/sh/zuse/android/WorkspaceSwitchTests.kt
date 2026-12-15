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

    private fun chat(id: String, title: String, sharing: String) =
        """{"workspaceId":"$id","projectId":"p","chatId":"chat-$id","initialSessionId":"session-$id","title":"$title","repositoryDisplayName":"$id repo","state":"paused","desiredState":"paused","sharing":$sharing}"""

    private val api =
        object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                val path = request.requestUrl!!.encodedPath
                val scope = request.getHeader("x-zuse-workspace")
                requests += path to scope
                if (slow) Thread.sleep((10L..250L).random())
                val acme = scope == "organization:org_acme"
                if (acme && !memberOfAcme)
                    return MockResponse().setResponseCode(403).setBody("""{"error":"organization_access_denied"}""")
                return when (path) {
                    "/v1/workspaces" ->
                        MockResponse().setBody(
                            """{"available":true,"workspaces":[{"id":"personal","name":null,"role":"owner","legacy":true}""" +
                                (if (memberOfAcme) """,{"id":"org_acme","name":"Acme","role":"member"}""" else "") +
                                """,{"id":"org_books","name":"Books","role":"billing"}]}"""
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
        listOf("account-workspace", "last-source").forEach { app.vault.write(it, null) }
    }

    @After
    fun signOut(): Unit = runBlocking {
        if (BuildConfig.DEPLOYMENT_PROFILE != "staging") return@runBlocking
        app.account.signOut()
        server.shutdown()
    }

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
            assertTrue(requests.filter { it.first == "/v1/environments" }.all { it.second == null })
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
        val acme = AccountWorkspace("org_acme", "Acme", "member")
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
}
