package sh.zuse.android

import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import java.security.Security
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import okhttp3.mockwebserver.*
import org.junit.*
import org.junit.Assert.*
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import sh.zuse.core.*

/** One entry per computer, and taking entries off the list; needs `-PdeploymentProfile=staging`. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class ComputerListTests {
    private val app
        get() = ApplicationProvider.getApplicationContext<ZuseApplication>()

    private val server = MockWebServer()
    private val asked = CopyOnWriteArrayList<String>()
    /** The computers on the account. */
    private val linked = CopyOnWriteArrayList<String>()
    @Volatile private var refuses = false
    private lateinit var model: WorkspaceViewModel

    private val api =
        object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                val path = request.requestUrl!!.encodedPath
                asked += path
                return when (path) {
                    "/v1/environments" ->
                        MockResponse()
                            .setBody(
                                linked.joinToString(",", "{\"environments\":[", "]}") {
                                    """{"environmentId":"$it","label":"$it","providerKind":"desktop","wireProtocolVersion":1,"capabilities":{"features":["zuse-rpc-json-v1"]}}"""
                                }
                            )
                    "/v1/client/environment-unlink" -> {
                        if (refuses) return MockResponse().setResponseCode(503).setBody("""{"error":"managed_tunnel_disabled"}""")
                        linked -= WireJson.parseToJsonElement(request.body.readUtf8()).text("environmentId")!!
                        MockResponse().setBody("""{"ok":true}""")
                    }
                    "/v1/cloud/workspaces" -> MockResponse().setBody("""{"workspaces":[]}""")
                    "/v1/cloud/projects" -> MockResponse().setBody("""{"projects":[]}""")
                    "/v1/workspaces" -> MockResponse().setBody("""{"available":true,"workspaces":[]}""")
                    else -> MockResponse().setResponseCode(409).setBody("""{"error":"environment_offline"}""")
                }
            }
        }

    @Before
    fun signIn(): Unit = runBlocking {
        if (Security.getProvider("AndroidKeyStore") == null) Security.addProvider(MemoryKeys())
        server.dispatcher = api
        server.start(28700)
        val claims = """{"sub":"user_test","email":"ada@zuse.invalid","exp":4102444800}""".toByteArray().base64Url()
        app.vault.write("account", """{"access_token":"e30.$claims.test","refresh_token":"test","user":{"first_name":"Sam"}}""")
    }

    @After
    fun stop() {
        model.setForeground(false)
        app.outbox.stop()
        server.shutdown()
    }

    private fun until(what: String, condition: () -> Boolean) {
        repeat(1_500) {
            shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(50))
            if (condition()) return
            Thread.sleep(4)
        }
        fail("$what; error=${model.error}, computers=$computers, asked=$asked")
    }

    /** Nothing answers at a paired computer's address here. */
    private fun paired(id: String, computer: String?, label: String = id) =
        SavedDevice(id, label, "ws://127.0.0.1:9/$id", "zt_test", environmentId = computer)

    private fun open(vararg devices: SavedDevice, account: List<String>) {
        runBlocking { app.vault.write("devices", WireJson.encodeToString(devices.toList())) }
        linked.addAll(account)
        model = WorkspaceViewModel(app)
        until("lists the account") { model.signedIn && model.computers.size == account.size }
    }

    private val computers
        get() = model.places.map { it.first }.filter { it != WorkspaceViewModel.CLOUD_PLACE }

    @Test
    fun aPairedComputerOnTheAccountIsListedOnceAndAlsoGoesThroughTheAccount() {
        open(paired("a", "studio"), account = listOf("studio", "laptop"))
        assertEquals(listOf("device:a", "computer:laptop"), computers)
        assertEquals(setOf("device:a", "computer:laptop"), model.connections.keys)
        assertTrue(model.onAccount("device:a"))
        // Its own address doesn't answer. With the other computer gone, only this one asks.
        model.removeComputer("computer:laptop", fromAccount = true)
        until("is gone") { computers == listOf("device:a") }
        asked.clear()
        model.connections.getValue("device:a").reopen()
        until("asks the account") { "/v1/client/dpop-token" in asked }
    }

    @Test
    fun removingEverywhereTakesItOffTheAccountToo() {
        open(paired("a", "studio"), account = listOf("studio"))
        model.removeComputer("device:a", fromAccount = true)
        until("is gone") { computers.isEmpty() }
        model.refreshCloud()
        until("stays gone") { asked.count { it == "/v1/environments" } > 1 && !model.cloudLoading }
        assertTrue(computers.isEmpty() && linked.isEmpty() && model.connections.isEmpty())
    }

    @Test
    fun forgettingOnlyThePairingLeavesItOnTheAccount() {
        open(paired("a", "studio"), account = listOf("studio"))
        model.removeComputer("device:a", fromAccount = false)
        until("is listed through the account") { computers == listOf("computer:studio") }
        assertFalse("/v1/client/environment-unlink" in asked)
    }

    @Test
    fun aRefusedRemovalChangesNothing() {
        refuses = true
        open(paired("a", "studio"), account = listOf("studio", "laptop"))
        var done = false
        model.removeComputer("device:a", fromAccount = true) { done = true }
        until("says why") { model.error != null }
        assertEquals(listOf("device:a", "computer:laptop"), computers)
        assertFalse(done)
    }

    @Test
    fun mergingTakesTheOlderEntryAwayAndOpensTheCurrentOne() {
        // Set up again, the computer has a new identity; both are on the account.
        open(paired("old", "studio-1", "Studio"), paired("new", "studio-2", "Studio"), account = listOf("studio-1", "studio-2"))
        model.connect(Source.Device(model.devices.first { it.id == "old" }))
        assertEquals("device:old", model.currentPlace)
        model.mergeComputer("device:old", "device:new")
        until("is merged") { computers == listOf("device:new") && model.currentPlace == "device:new" }
        assertEquals(listOf("studio-2"), linked.toList())
    }

    @Test
    fun openingAPairedComputersAccountEntryOpensThePairedOne() {
        open(paired("a", "studio"), account = listOf("studio"))
        model.connect(Source.Computer(model.computers.single()))
        assertEquals("device:a", model.currentPlace)
    }
}
