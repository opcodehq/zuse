package sh.zuse.android

import android.net.Uri
import android.os.Looper
import androidx.compose.runtime.snapshots.Snapshot
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.security.*
import java.time.Duration
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import javax.net.ssl.KeyManagerFactory
import javax.net.ssl.SSLContext
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okhttp3.mockwebserver.*
import org.junit.*
import org.junit.Assert.*
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import sh.zuse.core.*

/**
 * A cloud chat on screen while its live connection comes and goes, through the app's view model;
 * needs `-PdeploymentProfile=staging`. The computer lists what a real one does: the chat's thread,
 * and its first conversation in that thread under an id of its own.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class LiveCloudChatTests {
    private val app
        get() = ApplicationProvider.getApplicationContext<ZuseApplication>()

    private val api = MockWebServer()
    private val gateway = MockWebServer()
    private val sockets = CopyOnWriteArrayList<WebSocket>()

    /** The chat's computer can't be reached. */
    @Volatile private var asleep = false

    /** Holds back the end of an upload until it is counted down. */
    @Volatile private var uploads = CountDownLatch(0)
    private val chat = CloudChat("w", "cloud-project", "thread", "first", title = "Chat", repositoryDisplayName = "acme/web", state = "ready", runtimeState = "online")
    private lateinit var model: WorkspaceViewModel

    private val config = """"config":{"harness":"claude-code","model":"claude-sonnet-5","sandbox":"workspace-write"}"""
    private fun row(id: String, more: String = "") =
        """{"id":"$id","spaceId":"space","deviceId":"d","cwd":"/work","title":"Chat","createdAt":"2026-12-24T10:00:0${id.length % 10}Z",$config$more}"""

    @Volatile private var rows = listOf(row("thread"), row("first", ""","threadId":"thread""""))
    private val transcript =
        """{"reset":[{"id":"u1","role":"user","parts":[{"id":"p","kind":"text","text":"Hello"}]},{"id":"a1","role":"assistant","parts":[{"id":"p","kind":"text","text":"Hi there"}]}],"count":2}"""

    private fun answer(socket: WebSocket, text: String) {
        val request = WireJson.parseToJsonElement(text)
        val id = request.field("id")
        val item =
            when (request.text("method")) {
                "WatchSpaces" -> """[{"id":"space","path":"/work","name":"web"}]"""
                "WatchChats" -> rows.joinToString(",", "[", "]")
                "WatchSessions" -> "[]"
                "WatchDocMessages" -> transcript
                else -> null
            }
        when {
            item != null -> socket.send("""{"id":$id,"item":$item}""")
            request.text("method") == "ListHarnesses" -> socket.send("""{"id":$id,"ok":[]}""")
            request.text("method") == "UploadCommit" -> {
                uploads.await()
                socket.send("""{"id":$id,"ok":{"path":"/uploads/notes.txt"}}""")
            }
            request.text("method") != null -> socket.send("""{"id":$id,"ok":{"deviceId":"d"}}""")
        }
    }

    @Before
    fun connects(): Unit = runBlocking {
        if (Security.getProvider("AndroidKeyStore") == null) Security.addProvider(MemoryKeys())
        gateway.useHttps(tls().socketFactory, false)
        gateway.dispatcher =
            object : Dispatcher() {
                override fun dispatch(request: RecordedRequest) =
                    if (asleep) MockResponse().setResponseCode(503)
                    else MockResponse()
                        .setHeader("Sec-WebSocket-Protocol", "zuse-workspace-rust-v1")
                        .withWebSocketUpgrade(
                            object : WebSocketListener() {
                                override fun onOpen(webSocket: WebSocket, response: Response) {
                                    sockets += webSocket
                                    webSocket.send("""{"_zuseGateway":"availability","state":"available"}""")
                                }

                                override fun onMessage(webSocket: WebSocket, text: String) = answer(webSocket, text)
                            }
                        )
            }
        gateway.start()
        api.dispatcher =
            object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    val path = request.requestUrl!!.encodedPath
                    val body =
                        when {
                            path.endsWith("/gateway/ticket") ->
                                """{"wsUrl":"wss://localhost:${gateway.port}/v1/cloud/workspaces/w/gateway","workspaceId":"w","protocol":"zuse-workspace-rust-v1","rpcProtocol":"zuse-rpc-v1","generation":1,"gatewayEpoch":1,"credential":"ticket","expiresAt":${System.currentTimeMillis() + 60_000}}"""
                            path == "/v1/cloud/workspaces/w" ->
                                """{"workspaceId":"w","state":"ready","desiredState":"ready","runtimeIngressReady":true,"rpcProtocol":"zuse-rpc-v1"}"""
                            path.endsWith("/task-history") -> """{"source":"admission","queuePaused":false,"messageRecordVersion":1,"messages":[]}"""
                            path.endsWith("/messages") -> """{"records":[],"revision":1,"more":false,"settings":null}"""
                            path == "/v1/cloud/workspaces" -> """{"workspaces":[]}"""
                            path == "/v1/cloud/projects" -> """{"projects":[]}"""
                            path == "/v1/workspaces" -> """{"available":true,"workspaces":[]}"""
                            path == "/v1/environments" -> """{"environments":[]}"""
                            else -> return MockResponse().setResponseCode(404).setBody("{}")
                        }
                    return MockResponse().setBody(body)
                }
            }
        api.start(28700)
        val claims = """{"sub":"user_test","email":"ada@zuse.invalid","exp":4102444800}""".toByteArray().base64Url()
        app.vault.write("account", """{"access_token":"e30.$claims.test","refresh_token":"test","user":{"first_name":"Sam"}}""")
        AIConsent.allowed = true
    }

    @After
    fun stop() {
        app.outbox.stop()
        if (::model.isInitialized) model.setForeground(false)
        api.shutdown()
        gateway.shutdown()
    }

    /** What the chat's page shows its text field for: the open conversation is the page's own. */
    private fun onScreen() = "page=${model.pagerChat?.id} open=${model.selectedSession?.id}"

    private fun until(what: String, each: () -> Unit = {}, condition: () -> Boolean) {
        repeat(3_000) {
            // A screen does this every frame, and there is none here.
            Snapshot.sendApplyNotifications()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(50))
            each()
            if (condition()) return
            Thread.sleep(4)
        }
        fail("$what; ${onScreen()}, error=${model.error}, connected=${model.connected}, synced=${model.synced}, issue=${model.connectionIssue}, sockets=${sockets.size}")
    }

    private fun open() {
        model = WorkspaceViewModel(app)
        until("signs in") { model.signedIn }
        model.openCloud(chat)
        until("is live") { model.connected && model.synced && model.messages.isNotEmpty() }
    }

    /** The connection breaks and comes back, and at no moment is the chat gone from its page. */
    private fun drop(stays: String) {
        val before = sockets.size
        sockets.last().close(1012, "service restarting")
        val same = { assertEquals(stays, onScreen()) }
        until("notices", same) { !model.connected }
        until("is live again", same) { sockets.size > before && model.connected && model.synced }
        same()
        assertTrue("the messages are gone", model.messages.isNotEmpty())
    }

    /** The lock screen and widgets know a cloud chat by its session. */
    @Test
    fun aLinkToAChatsSessionOpensIt() {
        model = WorkspaceViewModel(app)
        until("signs in") { model.signedIn }
        model.handleLink(Uri.parse("zuse://chat/first"))
        until("opens", { if (model.cloudChats.isEmpty()) model.cloudChats += chat }) { model.openChatId == "thread" }
    }

    @Test
    fun aChatStaysOnScreenHoweverOftenItsConnectionDrops() {
        open()
        assertEquals("page=first open=first", onScreen())
        repeat(3) { drop("page=first open=first") }
    }

    /** A field that is disabled, even for a moment, loses the keyboard. */
    @Test
    fun theTextFieldStaysUsableWhileTheConnectionDrops() {
        open()
        model.updateDraft("half a")
        val field = CopyOnWriteArrayList<Boolean>()
        val watching = Snapshot.registerGlobalWriteObserver { field += model.canType }
        try {
            repeat(3) { drop("page=first open=first") }
        } finally {
            watching.dispose()
        }
        assertTrue("watched nothing", field.isNotEmpty())
        assertFalse("the field was disabled", field.contains(false))
        model.updateDraft("half a word")
        assertEquals("half a word", model.draft)
    }

    /** A conversation added to the chat is a page of that same chat, after a reconnect too. */
    @Test
    fun aConversationAddedToTheChatStaysInItsPages() {
        rows = rows + row("second", ""","threadId":"thread"""")
        open()
        repeat(2) { drop("page=first open=first") }
        assertEquals(listOf("second"), model.addedSessions(model.pagerChat!!).map { it.id })
        model.selectSession(model.addedSessions(model.pagerChat!!).single())
        until("opens it") { model.synced }
        assertEquals("page=first open=second", onScreen())
        repeat(2) { drop("page=first open=second") }
    }

    /** What another app shares is in the message as soon as it can be, and is left there to send. */
    @Test
    fun aShareWaitsInTheMessageForTheChatsComputer() {
        open()
        model.updateDraft("Look at this")
        asleep = true
        sockets.last().close(1012, "service restarting")
        until("notices") { !model.connected }
        runBlocking {
            app.shares.receive("https://example.com/report", listOf(ShareInbox.Offer("notes.txt", "text/plain") { "hello".byteInputStream() }), "thread")
        }
        until("has the text") { model.draft == "Look at this\n\nhttps://example.com/report" }
        assertEquals(listOf("notes.txt"), model.sharing.here.map { it.file.name })
        model.send()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1))
        assertEquals("nothing is sent without its file", "Look at this\n\nhttps://example.com/report", model.draft)

        asleep = false
        until("has the file") { model.attachments.size == 1 && model.sharing.here.isEmpty() }
        assertEquals("notes.txt", model.attachments.single().text("originalName"))
        assertTrue(app.shares.shares.value.isEmpty())
        assertEquals("it is still to be sent", "Look at this\n\nhttps://example.com/report", model.draft)
    }

    /** A share picked for a chat in the share sheet opens that chat while its file is on its way. */
    @Test
    fun aFileStaysInTheMessageWhenItsChatIsOpenedMeanwhile() {
        open()
        uploads = CountDownLatch(1)
        runBlocking {
            app.shares.receive("", listOf(ShareInbox.Offer("notes.txt", "text/plain") { "hello".byteInputStream() }), "thread")
        }
        until("sends the file") { model.sharing.sending != null }
        model.handleLink(Uri.parse("zuse://chat/thread"))
        until("opens the chat", { if (model.cloudChats.isEmpty()) model.cloudChats += chat }) { model.chatsShown == 1 && model.inputsReady }
        assertTrue(model.attachments.isEmpty())
        uploads.countDown()
        until("has the file") { model.attachments.isNotEmpty() }
        assertEquals("notes.txt", model.attachments.single().text("originalName"))
    }

    /** A share for a new chat outlives the app until that chat is started. */
    @Test
    fun aShareWithoutAChatIsAskedAboutUntilItHasOne() {
        open()
        runBlocking { app.shares.receive("Read this", emptyList()) }
        until("asks") { model.sharing.asking != null }
        model.sharing.askLater(model.sharing.asking!!)
        assertNull(model.sharing.asking)
        assertEquals(1, model.sharing.waiting.size)
        model.sharing.askAgain()
        until("asks again") { model.sharing.asking != null }
        model.sharing.choose(model.sharing.asking!!, null)
        assertEquals("Read this", model.newChatPrompt)
        assertNull(model.sharing.asking)

        model = WorkspaceViewModel(app)
        until("asks after a restart") { model.sharing.asking?.text == "Read this" }
        model.sharing.discard(model.sharing.asking!!)
        until("is gone") { app.shares.shares.value.isEmpty() }
    }

    companion object {
        /** A certificate for this machine. */
        private val store: File by lazy {
            File.createTempFile("localhost", ".p12").apply {
                delete()
                deleteOnExit()
                val made =
                    ProcessBuilder(
                            File(System.getProperty("java.home"), "bin/keytool").path, "-genkeypair", "-alias", "localhost",
                            "-keyalg", "RSA", "-dname", "CN=localhost", "-ext", "SAN=dns:localhost,ip:127.0.0.1",
                            "-storetype", "PKCS12", "-keystore", path, "-storepass", "changeit",
                        )
                        .redirectErrorStream(true)
                        .start()
                assertTrue(made.waitFor(60, TimeUnit.SECONDS) && made.exitValue() == 0)
            }
        }

        /** Before the app makes its first connection, which reads what to trust once. */
        @BeforeClass
        @JvmStatic
        fun trust() {
            System.setProperty("javax.net.ssl.trustStore", store.path)
            System.setProperty("javax.net.ssl.trustStorePassword", "changeit")
            System.setProperty("javax.net.ssl.trustStoreType", "PKCS12")
        }

        /** From the provider every test here runs with, which is there once a test starts. */
        private fun tls(): SSLContext {
            val keys = KeyStore.getInstance("PKCS12").apply { store.inputStream().use { load(it, "changeit".toCharArray()) } }
            return SSLContext.getInstance("TLS", "Conscrypt").apply {
                init(
                    KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm())
                        .apply { init(keys, "changeit".toCharArray()) }
                        .keyManagers,
                    null,
                    null,
                )
            }
        }
    }
}
