package sh.zuse.android

import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import java.io.InputStream
import java.io.OutputStream
import java.security.*
import java.security.cert.Certificate
import java.security.spec.AlgorithmParameterSpec
import java.util.*
import java.util.concurrent.CopyOnWriteArrayList
import javax.crypto.KeyGenerator
import javax.crypto.KeyGeneratorSpi
import javax.crypto.SecretKey
import kotlinx.coroutines.*
import kotlinx.serialization.json.*
import okhttp3.mockwebserver.*
import org.junit.*
import org.junit.Assert.*
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import sh.zuse.core.*

/**
 * What the app does with a cloud chat's messages, through its view model, against the three message
 * routes answered on this device; needs `-PdeploymentProfile=staging`. The chat's computer is asleep
 * throughout. SenderSuiteTests runs the shared sender suite the same way against `fake-messages`.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class CloudOutboxTests {
    private val app
        get() = ApplicationProvider.getApplicationContext<ZuseApplication>()

    private val server = MockWebServer()
    /** Every submit as it arrived, byte for byte. */
    private val bodies = CopyOnWriteArrayList<String>()
    /** Every id the server accepted, once each, in order. */
    private val accepted = CopyOnWriteArrayList<String>()
    private val acts = CopyOnWriteArrayList<String>()
    private val states = java.util.concurrent.ConcurrentHashMap<String, String>()
    private val texts = java.util.concurrent.ConcurrentHashMap<String, String>()
    /** Why a held message needs a person, for those that do. */
    private val needs = java.util.concurrent.ConcurrentHashMap<String, String>()
    /** Who sent a message, for those the test says it of. */
    private val origins = java.util.concurrent.ConcurrentHashMap<String, String>()
    /** Whether the cloud answers messages; otherwise it is out of order. */
    @Volatile private var takes = true
    /** It takes a message and loses the reply. */
    @Volatile private var drops = false
    @Volatile private var refusal: String? = null
    /** What a records read is refused with, when it is. */
    @Volatile private var unread: Pair<Int, String>? = null
    private val refusedReads = java.util.concurrent.atomic.AtomicInteger()
    @Volatile private var settings = "null"
    /** The chat's models as the server lists them; null while that can't be read. */
    @Volatile private var offered: String? = null
    /** The chat keeps its own settings, for this reason, whatever a message names. */
    @Volatile private var kept: String? = null
    /** Every read says a message still waits, as one that left the server before the cancel does. */
    @Volatile private var late = false
    /** What a history read still carries from before; nothing may come of it. */
    private val stale = """{"messageId":"m9","sessionId":"s","state":"held","heldReason":"turn-running","queueId":"m9","revision":4,"acceptedAt":1,"input":{"text":"stale"}}"""

    private fun record(id: String): String {
        val state = if (late) "held" else states[id]
        val held =
            when {
                state == "interrupted" -> ""","outcomeCode":"runtime_lost","noticeOpen":true,"canRetry":true,"intent":"run""""
                // Held for a person, though about to run: placed `run`.
                state == "held" && needs.containsKey(id) -> ""","heldReason":"${needs[id]}","intent":"run""""
                state == "held" -> ""","heldReason":"turn-running","intent":"queue""""
                else -> ""","intent":"run""""
            }
        val origin = origins[id]?.let { ""","origin":"$it"""" }.orEmpty()
        return """{"messageId":"$id","sessionId":"s","state":"$state"$held$origin,"queueId":"$id","revision":4,"acceptedAt":1,"input":{"text":${texts[id].orEmpty().json()}}${keptField()}}"""
    }

    private fun keptField() = kept?.let { ""","settingsKept":"$it"""" }.orEmpty()

    private val api =
        object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                val path = request.requestUrl!!.encodedPath
                val out = MockResponse().setResponseCode(503).setBody("{}")
                if (path.endsWith("/task-history"))
                    return MockResponse()
                        .setBody("""{"source":"admission","queuePaused":false,"messageRecordVersion":1,"messages":[$stale]}""")
                unread?.takeIf { path.endsWith("/conversations/s/messages") && request.method == "GET" }?.let { (status, body) ->
                    refusedReads.incrementAndGet()
                    return MockResponse().setResponseCode(status).setBody(body)
                }
                if (path.endsWith("/conversations/s/messages") && request.method == "GET")
                    return MockResponse()
                        .setBody("""{"records":[${states.keys.sorted().joinToString(",", transform = ::record)}],"revision":7,"more":false,"settings":$settings}""")
                if (path.endsWith("/conversations/s/messages")) {
                    val sent = request.body.readUtf8()
                    bodies += sent
                    if (!takes) return out
                    refusal?.let { return MockResponse().setResponseCode(402).setBody("""{"reason":"$it","code":"refused_for_test"}""") }
                    val body = WireJson.parseToJsonElement(sent)
                    val id = body.text("messageId")!!
                    texts[id] = body.field("content").text("text").orEmpty()
                    if (states.putIfAbsent(id, "accepted") == null) accepted += id
                    if (drops) return out
                    return MockResponse().setBody("""{"messageId":"$id","state":"${states[id]}","attempt":1,"revision":7${keptField()}}""")
                }
                if (path.endsWith("/act")) {
                    val id = path.removeSuffix("/act").substringAfterLast("/")
                    val verb = WireJson.parseToJsonElement(request.body.readUtf8()).text("verb")
                    acts += "$verb $id"
                    if (!takes) return out
                    if (verb == "cancel" && states[id] != "started") states[id] = "cancelled"
                    return MockResponse().setBody("""{"messageId":"$id","state":"${states[id]}","attempt":1,"revision":8}""")
                }
                if (path.endsWith("/model-catalog")) return offered?.let { MockResponse().setBody(it) } ?: out
                // The account's lists, which aren't what is tested, are empty.
                lists[path]?.let { return MockResponse().setBody(it) }
                unknown += "${request.method} $path"
                return MockResponse().setResponseCode(404).setBody("{}")
            }
        }

    private val lists =
        mapOf(
            "/v1/cloud/workspaces" to """{"workspaces":[]}""",
            "/v1/cloud/projects" to """{"projects":[]}""",
            "/v1/workspaces" to """{"available":true,"workspaces":[]}""",
            "/v1/environments" to """{"environments":[]}""",
        )
    private val unknown = CopyOnWriteArrayList<String>()

    private val chat = CloudChat("w", "p", "c", "s", title = "Chat", repositoryDisplayName = "acme/web", state = "paused", runtimeState = "paused")
    private val key = "${BuildConfig.API_URL}|user_test|personal|workspace:w|s"
    private lateinit var model: WorkspaceViewModel

    @Before
    fun signIn(): Unit = runBlocking {
        if (Security.getProvider("AndroidKeyStore") == null) Security.addProvider(MemoryKeys())
        server.dispatcher = api
        server.start(28700)
        val claims = """{"sub":"user_test","email":"ada@zuse.invalid","exp":4102444800}""".toByteArray().base64Url()
        app.vault.write("account", """{"access_token":"e30.$claims.test","refresh_token":"test","user":{"first_name":"Sam"}}""")
        AIConsent.allowed = true
    }

    @After
    fun stop() {
        app.outbox.stop()
        server.shutdown()
    }

    private fun until(what: String, condition: () -> Boolean) {
        repeat(1_500) {
            shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(50))
            if (condition()) return
            Thread.sleep(4)
        }
        fail("$what; error=${model.error}, draft=${model.draft}, sending=${model.sendingMessages}, refused=${model.refusedMessages}, bodies=${bodies.size}, accepted=$accepted, acts=$acts, unknown=$unknown")
    }

    /** The vault's lock may wait for something on the main thread, so that keeps going meanwhile. */
    private fun <T> vault(read: suspend Vault.() -> T): T {
        val answer = CoroutineScope(Dispatchers.IO).async { app.vault.read() }
        while (!answer.isCompleted) {
            shadowOf(Looper.getMainLooper()).idle()
            Thread.sleep(1)
        }
        return runBlocking { answer.await() }
    }

    private fun saved() = vault { readMetadata(key) }

    private fun open() {
        model = WorkspaceViewModel(app)
        until("signs in") { model.signedIn }
        model.openCloud(chat)
        until("opens") { model.inputsReady }
        assertNull("unknown=$unknown", model.error)
    }

    private fun send(text: String) {
        model.updateDraft(text)
        model.send()
        until("saves it") { saved().outbox.isNotEmpty() || bodies.isNotEmpty() }
    }

    /** The app dies where it is; what it saved is all the next one has. */
    private fun kill() {
        app.outbox.stop()
        model.setForeground(false)
    }

    @Test
    fun openingAnotherChatWhileOneOpensShowsNoError() {
        model = WorkspaceViewModel(app)
        until("signs in") { model.signedIn }
        model.openCloud(chat.copy(workspaceId = "other", chatId = "c2", initialSessionId = "s2"))
        // Before the first has read what it was left with.
        model.openCloud(chat)
        until("opens") { model.inputsReady }
        assertNull(model.error)
    }

    @Test
    fun chatSwitchDuringSendDoesNotCancelIt() {
        takes = false
        open()
        send("Hi")
        until("is trying") { bodies.size > 1 }
        model.selectSession(Session("other", "p", "Other", providerId = "", model = ""))
        until("the other chat is open") { model.selectedSession?.id == "other" && model.inputsReady }
        takes = true
        until("sends it") { accepted.size == 1 && saved().outbox.isEmpty() }
        assertEquals(1, bodies.toSet().size)
        assertEquals("", saved().draft)
    }

    @Test
    fun reconnectDuringSendDoesNotCancelIt() {
        takes = false
        open()
        send("Hi")
        until("is trying") { bodies.size > 1 }
        // Everything the screen holds open goes, and comes back.
        model.setForeground(false)
        model.setForeground(true)
        model.reconnect()
        takes = true
        until("sends it") { accepted.size == 1 && saved().outbox.isEmpty() }
        assertEquals(1, bodies.toSet().size)
    }

    @Test
    fun killedMidSendThenReopenedSendsOnceAndShowsOnce() {
        drops = true
        open()
        send("Hi")
        until("lands unanswered") { accepted.size == 1 }
        assertEquals(1, saved().outbox.size)
        kill()
        drops = false
        open()
        until("settles it") { saved().outbox.isEmpty() && model.sendingMessages.isEmpty() && model.recordedMessages.size == 1 }
        assertEquals(1, accepted.size)
        assertEquals(1, bodies.toSet().size)
        // Once: as the server's own, with nothing beside it that asks to be checked or sent again.
        assertEquals(listOf("Hi"), model.recordedMessages.map { it.text })
        assertTrue(model.pending.isEmpty() && model.refusedMessages.isEmpty())
        assertEquals("", model.draft)
    }

    @Test
    fun killedBeforeItLandedThenReopenedSendsItByItself() {
        takes = false
        open()
        send("Hi")
        until("is trying") { bodies.isNotEmpty() }
        kill()
        takes = true
        model = WorkspaceViewModel(app)
        // Nobody opens the chat: the message goes all the same.
        until("sends it") { accepted.size == 1 && saved().outbox.isEmpty() }
        assertEquals(1, bodies.toSet().size)
    }

    @Test
    fun whatTheReleasedAppLeftWaitingIsSentAtLaunchUnderItsOwnId() {
        val released = WireJson.parseToJsonElement(javaClass.getResource("/released-0.29.4-cloud-pending.json")!!.readText())
        val ids = released.field("value").array("pending").map { it.text("messageId")!! }
        settings = """{"sessionId":"s","settings":{"harness":"codex","model":"gpt-6.3-astra","reasoning":"high","modelOptions":{"speed":"fast"},"sandbox":"workspace-write","plan":false},"revision":3,"fixed":[]}"""
        vault { write("archive:$key", released.field("value").toString()) }
        model = WorkspaceViewModel(app)
        // Nobody opens the chat: they go all the same, in the order they were written, once each.
        until("sends them") { accepted.toList() == ids && saved().outbox.isEmpty() }
        assertEquals(ids, bodies.map { WireJson.parseToJsonElement(it).text("messageId") })
        assertEquals(listOf("run", "queue"), bodies.map { WireJson.parseToJsonElement(it).text("intent") })
        // The first was written with model options: it is sent with exactly those (the released app kept
        // the reasoning level among them), on the chat's settings for what it never saved with a
        // message. The second had none: the chat's own.
        assertEquals(
            WireJson.parseToJsonElement("""{"harness":"codex","model":"gpt-6.3-astra","modelOptions":{"thinking":"on"},"sandbox":"workspace-write","plan":false,"reasoning":"low"}"""),
            WireJson.parseToJsonElement(bodies[0]).field("settings"),
        )
        assertFalse("settings" in WireJson.parseToJsonElement(bodies[1]).jsonObject)
        assertTrue(saved().pending.isEmpty())
        // And once only, however often it is launched.
        kill()
        model = WorkspaceViewModel(app)
        shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(300))
        assertEquals(2, bodies.size)
    }

    @Test
    fun editTappedJustAfterTheAnswerStillBringsItBack() {
        takes = false
        open()
        send("Hi")
        until("is trying") { bodies.isNotEmpty() }
        val shown = saved().outbox.single()
        takes = true
        until("is answered") { accepted.size == 1 && saved().outbox.isEmpty() }
        // The person's finger was already on Edit.
        model.rewriteSending(shown)
        until("is a draft again") { model.draft == "Hi" && saved().outbox.isEmpty() && states[shown.messageId] == "cancelled" }
        assertEquals(1, accepted.size)
    }

    @Test
    fun removeOnAnUnconfirmedMessageGoesThroughTheServerCancel() {
        drops = true
        open()
        send("Hi")
        until("lands unanswered") { accepted.size == 1 }
        val id = accepted.single()
        model.updateDraft("typed since")
        model.removeSending(saved().outbox.single { it.messageId == id })
        until("asks the server") { "cancel $id" in acts }
        until("is gone") { saved().outbox.isEmpty() && model.sendingMessages.isEmpty() }
        assertEquals("cancelled", states[id])
        // Removed is removed: the composer is as the person left it.
        assertEquals("typed since", model.draft)
        until("saves what was typed") { saved().draft == "typed since" }
    }

    @Test
    fun editOfAnUnconfirmedMessageBringsItBackOnceTheServerCancelsIt() {
        drops = true
        open()
        send("Hi")
        until("lands unanswered") { accepted.size == 1 }
        val id = accepted.single()
        model.rewriteSending(saved().outbox.single { it.messageId == id })
        assertEquals("not before the server says so", "", model.draft)
        until("asks the server") { "cancel $id" in acts }
        until("is a draft again") { model.draft == "Hi" && saved().outbox.isEmpty() }
        assertEquals("cancelled", states[id])
        assertEquals("Hi", saved().draft)
        assertTrue(model.sendingMessages.isEmpty())
    }

    @Test
    fun leavingEveryChatDoesNotStopASend() {
        takes = false
        open()
        send("Hi")
        until("is trying") { bodies.size > 1 }
        // No chat, no computer: the account's messages still go.
        model.disconnect()
        assertNull(model.selectedSession)
        takes = true
        until("sends it") { accepted.size == 1 && saved().outbox.isEmpty() }
        assertEquals(1, bodies.toSet().size)
    }

    @Test
    fun aRefusalLooksDifferentFromUncertainty() {
        refusal = "plan-or-credits-needed"
        open()
        send("Hi")
        until("says why") { model.refusedMessages.singleOrNull()?.notSent == "Not sent · Needs a paid plan or credits" }
        until("is a draft again") { model.draft == "Hi" }
        assertTrue(model.sendingMessages.isEmpty() && accepted.isEmpty())
        val asked = bodies.size
        // Uncertainty is nothing of the kind: it is on its way, and stays out of the composer.
        refusal = null
        takes = false
        model.send()
        until("is trying") { bodies.size > asked + 1 }
        assertTrue(model.refusedMessages.isEmpty())
        assertEquals(listOf("Hi"), model.sendingMessages.map { it.text })
        assertEquals("", model.draft)
        assertNull("unknown=$unknown", model.error)
        takes = true
        until("sends it") { accepted.size == 1 && saved().outbox.isEmpty() }
    }

    /** The computer sleeps throughout; the choice is the cloud's to offer and the next message's to carry. */
    @Test
    fun theModelIsChosenWhileTheComputerSleeps() {
        settings = """{"settings":{"harness":"claude-code","model":"opus","sandbox":"workspace-write","modelOptions":{}},"revision":3,"fixed":[]}"""
        offered =
            """{"workspaceId":"w","policyRevision":1,"catalog":{"providers":[]},"offers":{"offers":[{"id":"claude-code:c1","agent":"claude-code","name":"Claude Code","payer":{"kind":"connection","connectionId":"c1","owner":"personal"},"defaultModel":"opus","models":[{"id":"opus","label":"Opus","reasoningLevels":["low","high"]},{"id":"haiku","label":"Haiku","reasoningLevels":[]}]}]}}"""
        open()
        until("lists the chat's models") { model.catalog.flatMap { it.models }.map { it.id } == listOf("opus", "haiku") }
        assertFalse("its computer is asleep", model.connected || model.synced)
        // Until then a message leaves the settings to the chat and names no model.
        until("knows the chat's settings") { model.selectedSession?.model == "opus" }
        // One message is on its way with the old model when another is chosen.
        takes = false
        send("First")
        until("is trying") { bodies.isNotEmpty() }
        model.changeModel("claude-code", "haiku")
        until("shows the pick") { model.selectedSession?.model == "haiku" }
        takes = true
        until("sends it") { accepted.size == 1 && saved().outbox.isEmpty() }
        send("Second")
        until("sends the next") { accepted.size == 2 }
        fun sent(at: Int) = WireJson.parseToJsonElement(bodies.last { WireJson.parseToJsonElement(it).text("messageId") == accepted[at] }).field("settings")
        assertEquals("opus", sent(0).text("model"))
        assertEquals("haiku", sent(1).text("model"))
        assertNull(model.error)
    }

    @Test
    fun theAccountPickedIsTheNextMessages() {
        settings = """{"settings":{"harness":"claude-code","model":"opus","sandbox":"workspace-write","modelOptions":{}},"account":"connection_1","revision":3,"fixed":[]}"""
        offered =
            """{"offers":{"offers":[{"id":"claude-code:connection_1","agent":"claude-code","name":"Claude Code","payer":{"kind":"connection","connectionId":"connection_1","label":"Personal"},"models":[{"id":"opus","label":"Opus"},{"id":"haiku","label":"Haiku"}]},{"id":"claude-code:connection_2","agent":"claude-code","name":"Claude Code","payer":{"kind":"connection","connectionId":"connection_2","label":"Work"},"models":[{"id":"opus","label":"Opus"},{"id":"haiku","label":"Haiku"}]}]}}"""
        open()
        until("lists the accounts") { model.logins?.map { it.name } == listOf("Personal", "Work") }
        until("knows the chat's own") { model.selectedSession?.account == "connection_1" }
        model.changeAccount(model.logins!!.last())
        assertEquals("connection_2", model.selectedSession?.account)
        // At once, and with another model of the same agent.
        model.changeModel("claude-code", "haiku")
        send("On the work account")
        until("sends it") { accepted.size == 1 }
        val sent = WireJson.parseToJsonElement(bodies.last()).field("settings")
        assertEquals("connection_2", sent.account)
        assertEquals("haiku", sent.text("model"))
        assertNull(model.error)
    }

    @Test
    fun theReasoningLevelGoesWithTheNextMessage() {
        settings = """{"settings":{"harness":"claude-code","model":"opus","reasoning":"low","sandbox":"workspace-write","modelOptions":{}},"revision":3,"fixed":[]}"""
        offered =
            """{"catalog":{"providers":[{"id":"claude-code","name":"Claude Code","defaultModel":"opus","models":[{"id":"opus","label":"Opus","reasoningLevels":["low","high"]},{"id":"haiku","label":"Haiku","reasoningLevels":[]}]}]}}"""
        open()
        until("lists the chat's models") { model.catalog.isNotEmpty() }
        until("shows the chat's own level") { model.selectedModelOptions == mapOf("reasoning" to "low") }
        model.selectedModelOptions = mapOf("reasoning" to "high")
        send("Think harder")
        until("sends it") { accepted.size == 1 }
        assertEquals("high", WireJson.parseToJsonElement(bodies.last()).field("settings").text("reasoning"))
        // A model without levels gets none.
        model.changeModel("claude-code", "haiku")
        until("shows the pick") { model.selectedSession?.model == "haiku" }
        send("Quickly now")
        until("sends the next") { accepted.size == 2 }
        assertNull(WireJson.parseToJsonElement(bodies.last()).field("settings").text("reasoning"))
    }

    @Test
    fun modelsThatCannotBeListedSaySoAndAreAskedForAgain() {
        open()
        until("says so") { model.modelsProblem != null }
        assertNull("the picker still opens", model.modelsBlocked)
        offered = """{"catalog":{"providers":[{"id":"claude-code","name":"Claude Code","defaultModel":"opus","models":[{"id":"opus","label":"Opus"}]}]}}"""
        model.refreshModels()
        until("lists them") { model.catalog.isNotEmpty() && model.modelsProblem == null }
    }

    private val opus = """{"settings":{"harness":"claude-code","model":"opus","sandbox":"workspace-write","modelOptions":{}},"revision":3,"fixed":[]}"""
    private val two =
        """{"catalog":{"providers":[{"id":"claude-code","name":"Claude Code","defaultModel":"opus","models":[{"id":"opus","label":"Opus","reasoningLevels":["low","high"]},{"id":"haiku","label":"Haiku"}]}]}}"""

    /** The settings the last request for the message accepted as number [at] named. */
    private fun ranWith(at: Int) =
        WireJson.parseToJsonElement(bodies.last { WireJson.parseToJsonElement(it).text("messageId") == accepted[at] }).field("settings")

    @Test
    fun aModelPickedBeforeTheChatsSettingsArriveRunsTheMessage() {
        settings = opus
        offered = two
        unread = 503 to "{}"
        open()
        until("lists the chat's models") { model.catalog.isNotEmpty() }
        model.changeModel("claude-code", "haiku")
        // At once: whatever the change still waits for.
        send("With haiku")
        val asked = refusedReads.get()
        until("asks for the settings again") { refusedReads.get() > asked + 3 }
        assertEquals("not sent on another model meanwhile", emptyList<String>(), bodies.toList())
        assertEquals("it waits like any other", listOf("With haiku"), model.sendingMessages.map { it.text })
        assertNull(model.error)
        // A later pick is the next message's.
        model.changeModel("claude-code", "opus")
        send("With opus")
        unread = null
        until("sends both") { accepted.size == 2 && saved().outbox.isEmpty() }
        assertEquals("haiku", ranWith(0).text("model"))
        assertEquals("the chat's own", "workspace-write", ranWith(0).text("sandbox"))
        assertEquals("opus", ranWith(1).text("model"))
        assertEquals("each as one request", 2, bodies.toSet().size)
    }

    @Test
    fun aModelPickedEarlierRunsAMessageSentBeforeTheSettingsArriveAndAcrossARestart() {
        settings = opus
        offered = two
        open()
        until("knows the chat's settings") { model.selectedSession?.model == "opus" }
        model.changeModel("claude-code", "haiku")
        until("shows the pick") { model.selectedSession?.model == "haiku" }
        until("keeps the pick") { vault { read("cloud-chat-choices") }.orEmpty().contains("haiku") }
        kill()
        unread = 503 to "{}"
        open()
        send("Still with haiku")
        val asked = refusedReads.get()
        until("asks for the settings again") { refusedReads.get() > asked + 3 }
        assertEquals("not sent on another model meanwhile", emptyList<String>(), bodies.toList())
        kill()
        unread = null
        model = WorkspaceViewModel(app)
        // Nobody opens the chat: the message goes all the same, with its pick.
        until("sends it") { accepted.size == 1 && saved().outbox.isEmpty() }
        assertEquals("haiku", ranWith(0).text("model"))
    }

    @Test
    fun aLevelPickedBeforeTheChatsSettingsArriveGoesWithTheMessage() {
        settings = opus
        offered = two
        unread = 503 to "{}"
        open()
        until("lists the chat's models") { model.catalog.isNotEmpty() }
        model.changeModel("claude-code", "opus")
        model.selectedModelOptions = mapOf("reasoning" to "high")
        send("Think harder")
        val asked = refusedReads.get()
        until("asks for the settings again") { refusedReads.get() > asked + 3 }
        unread = null
        until("sends it") { accepted.size == 1 && saved().outbox.isEmpty() }
        assertEquals("opus", ranWith(0).text("model"))
        assertEquals("high", ranWith(0).text("reasoning"))
    }

    @Test
    fun withNothingPickedAMessageDoesNotWaitForTheSettings() {
        settings = opus
        unread = 503 to "{}"
        open()
        send("Hi")
        until("sends it") { accepted.size == 1 && saved().outbox.isEmpty() }
        assertNull("on the chat's own", WireJson.parseToJsonElement(bodies.single()).field("settings") as? JsonObject)
    }

    @Test
    fun aRefusedPickKeepsTheTextAndIsNeverSwapped() {
        settings = opus
        offered = two
        unread = 503 to "{}"
        refusal = "model-not-offered"
        open()
        until("lists the chat's models") { model.catalog.isNotEmpty() }
        model.changeModel("claude-code", "haiku")
        send("With haiku")
        unread = null
        until("says so") { model.refusedMessages.size == 1 }
        assertTrue(model.refusedMessages.single().notSent!!.contains("This model isn’t offered here"))
        until("keeps the text") { model.draft == "With haiku" }
        assertEquals(listOf("haiku"), bodies.map { WireJson.parseToJsonElement(it).field("settings").text("model") })
    }

    @Test
    fun settingsAreFixedAtSend() {
        settings = """{"settings":{"harness":"claude-code","model":"opus","sandbox":"workspace-write","modelOptions":{}},"revision":3,"fixed":[]}"""
        open()
        until("knows the chat's settings") { model.selectedSession?.model == "opus" }
        takes = false
        send("Hi")
        until("is trying") { bodies.isNotEmpty() }
        model.changeModel("claude-code", "haiku")
        until("shows the pick") { model.selectedSession?.model == "haiku" }
        val before = bodies.size
        until("tries again") { bodies.size > before + 1 }
        takes = true
        until("sends it") { accepted.size == 1 && saved().outbox.isEmpty() }
        assertEquals(1, bodies.toSet().size)
        assertEquals("opus", WireJson.parseToJsonElement(bodies.first()).field("settings").text("model"))
        // The pick is this phone's until a message carries it: the next one does.
        send("Again")
        until("sends the next") { accepted.size == 2 }
        assertEquals("haiku", WireJson.parseToJsonElement(bodies.last()).field("settings").text("model"))
    }

    @Test
    fun inAnInternChatAMessageWrittenWhileItWorksJoinsTheTurnWhateverWasPicked() {
        settings = """{"settings":{"harness":"claude-code","model":"opus","sandbox":"workspace-write","modelOptions":{}},"revision":3,"fixed":[]}"""
        open()
        until("knows the chat's settings") { model.selectedSession?.model == "opus" }
        val config = InternConfig("Lead", "", "d", emptyList(), InternModel("claude-code"), "d", 1, 1)
        model.interns.interns = listOf(Intern("i", 1, config = config, status = InternStatus.Active, coordinatorChatId = "s"))
        // Picked differently from what the chat runs with.
        model.changeModel("claude-code", "haiku")
        until("shows the pick") { model.selectedSession?.model == "haiku" }
        model.activeTurnId = "turn-1"
        send("Look at this too")
        until("sends it") { accepted.size == 1 && saved().outbox.isEmpty() }
        val steer = WireJson.parseToJsonElement(bodies.single())
        assertEquals("join-turn", steer.text("intent"))
        assertEquals("haiku", steer.field("settings").text("model"))
        // And nothing says it waits, or why.
        until("shows it as sent") { model.sendingMessages.isEmpty() }
        assertNull(model.error)
        assertTrue(model.refusedMessages.isEmpty())
        // In any other chat it waits for the turn to end, as before.
        model.interns.interns = emptyList()
        model.activeTurnId = "turn-1"
        send("And this")
        until("sends it") { accepted.size == 2 && saved().outbox.isEmpty() }
        assertEquals("queue", WireJson.parseToJsonElement(bodies.last()).text("intent"))
    }

    @Test
    fun sendNowOnAWaitingMessageIsOneJoinTurnActAlsoWithAFileWhileATurnRuns() {
        states["m1"] = "held"
        texts["m1"] = "Look at this"
        open()
        until("shows the queue") { model.queue.rows.map { it.id } == listOf("m1") }
        model.activeTurnId = "turn-1"
        model.actOnQueue(QueueAction.Send, model.queue.rows.single().copy(files = 1))
        until("asks the server") { acts.isNotEmpty() }
        assertEquals(listOf("join-turn m1"), acts.toList())
        assertNull(model.error)
    }

    @Test
    fun aWaitingMessageTakenBackIsOffTheScreenWhateverALateReadSays() {
        states["m1"] = "held"
        texts["m1"] = "Look at this"
        late = true
        open()
        until("shows the queue") { model.queue.rows.map { it.id } == listOf("m1") }
        model.rewrite(model.queue.rows.single())
        until("is a draft again") {
            val back = model.draft == "Look at this"
            if (back) assertTrue("still on the screen", model.queue.rows.isEmpty() && model.recordedMessages.isEmpty() && model.sendingMessages.isEmpty())
            back
        }
        repeat(100) {
            shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(100))
            Thread.sleep(2)
            assertTrue("a late read brought it back", model.queue.rows.isEmpty())
        }
    }

    @Test
    fun aMessageThatRanOnTheChatsOwnModelSaysSoAndThePickerShowsThatModel() {
        settings = """{"settings":{"harness":"claude-code","model":"opus","sandbox":"workspace-write","modelOptions":{}},"revision":3,"fixed":[]}"""
        open()
        until("knows the chat's settings") { model.selectedSession?.model == "opus" }
        // A word this app does not know says the same.
        for ((index, word) in listOf("model-not-offered", "phase-of-the-moon").withIndex()) {
            kept = null
            model.changeModel("claude-code", "gone")
            until("shows the pick") { model.selectedSession?.model == "gone" }
            kept = word
            send("Look at this too")
            until("sends it") { accepted.size == index + 1 && saved().outbox.isEmpty() }
            assertEquals("gone", WireJson.parseToJsonElement(bodies.last()).field("settings").text("model"))
            until("the picker shows the chat's own") { model.selectedSession?.model == "opus" }
            val id = accepted.last()
            until("says so") { model.noteUnder(id) == "That model isn't available. This message ran on the chat's current one." }
            // Still once it finished.
            states[id] = "finished"
            until("is finished") { model.recordedMessages.isEmpty() }
            assertNotNull(model.noteUnder(id))
            assertNull(model.noteUnder("another"))
            assertNull(model.error)
        }
    }

    @Test
    fun messagesThatNeverRanShowWithTheirWordsAndRetryAlsoAfterARelaunch() {
        fun shown() = model.shownMessages.map { it.text } + model.recordRows.map { it.endedMessage().text }
        states["m1"] = "interrupted"
        texts["m1"] = "First words"
        open()
        until("one shows") { shown() == listOf("First words") }
        assertTrue("said once", model.messageNotices.isEmpty())
        // Two in a row, each with its own reason and Retry, after a relaunch too.
        states["m2"] = "interrupted"
        texts["m2"] = "Second words"
        kill()
        open()
        until("both show") { shown() == listOf("First words", "Second words") }
        for (id in listOf("m1", "m2")) {
            val ended = model.endedUnrun(id)!!
            assertEquals("The computer was lost while working on this. (runtime_lost) Reference: ${CloudMessages.reference(id)}", ended.detail)
            assertTrue(ended.canRetry)
        }
        model.settle(model.endedUnrun("m1")!!, retry = true)
        until("asks the server") { acts.toList() == listOf("retry m1") }
        // With a transcript row it is not shown a second time, and its notice says why.
        model.messages.add(Message("m1:t0", "s", "user", obj("_tag" to "text".json(), "text" to "First words".json(), "_entryId" to "m1".json())))
        assertEquals(listOf("First words", "Second words"), shown())
        assertEquals(listOf("m1"), model.messageNotices.map { it.messageId })
    }

    @Test
    fun recordsComeFromTheRecordsReadNotHistory() {
        states["m1"] = "held"
        texts["m1"] = "Later"
        open()
        until("shows the queue") { model.queue.rows.map { it.id } == listOf("m1") }
        assertEquals(listOf("Later"), model.queue.rows.map { it.text })
        states["m2"] = "interrupted"
        until("reads on") { model.queue.rows.size == 1 && model.recordedMessages.isEmpty() }
        assertFalse(model.queue.rows.any { it.messageId == "m9" })
    }

    @Test
    fun aMessageThatNeedsAPersonSaysSoUnderItsBubbleWhereverTheServerPlacedIt() {
        states["m1"] = "held"
        texts["m1"] = "Run this"
        needs["m1"] = "plan-or-credits-needed"
        open()
        until("shows it") { model.recordedMessages.map { it.messageId } == listOf("m1") }
        // About to run, so no queue row; but never only a thinking indicator.
        assertTrue(model.queue.rows.isEmpty())
        assertEquals(
            "A plan or more credits are needed to run this. (plan-or-credits-needed) Reference: ${CloudMessages.reference("m1")}",
            model.recordedMessages.single().personNotice,
        )
        // A reason this app has never heard of is still said, in the server's word.
        needs["m1"] = "solar-flare"
        until("says the new reason") {
            model.recordedMessages.singleOrNull()?.personNotice == "Something went wrong (solar-flare) Reference: ${CloudMessages.reference("m1")}"
        }
        // Waiting for nothing but its computer, it says nothing.
        needs["m1"] = "computer-asleep"
        states["m2"] = "accepted"
        until("reads on") { model.recordedMessages.size == 2 }
        until("says nothing") { model.recordedMessages.all { it.personNotice == null } }
    }

    @Test
    fun nothingThinksWhileAMessageWaitsForAPerson() {
        states["m1"] = "held"
        texts["m1"] = "Run this"
        needs["m1"] = "computer-asleep"
        open()
        until("waits for its computer") { model.cloudThinking }
        // Credits, access, or a pause: only a person can get it going.
        for (reason in listOf("plan-or-credits-needed", "sender-access-changed", "paused-by-person", "solar-flare")) {
            needs["m1"] = reason
            until("waits for a person: $reason") { model.recordedMessages.singleOrNull()?.heldReason == reason }
            assertFalse(reason, model.cloudThinking)
        }
        needs["m1"] = "computer-waking"
        until("goes on") { model.cloudThinking }
    }

    @Test
    fun aDeletedChatSaysSoByItself() {
        states["m1"] = "accepted"
        texts["m1"] = "Run this"
        open()
        until("shows the chat") { model.cloudThinking }
        assertNull(model.chatGone)
        // What passes is not said to be gone: an outage, and a chat on its way to another computer.
        for (passing in listOf(503 to "{}", 404 to "{}", 409 to """{"reason":"conversation-unavailable","code":"cloud_handoff_in_progress"}""")) {
            unread = passing
            val asked = refusedReads.get()
            // The first of them was read to the end once the next one is asked for.
            until("read again") { refusedReads.get() > asked + 2 }
            assertNull(model.chatGone)
        }
        unread = 404 to """{"reason":"conversation-unavailable","code":"cloud_workspace_not_found"}"""
        until("says so") { model.chatGone == "This chat is no longer available. (conversation-unavailable)" }
        assertFalse(model.cloudThinking)
        assertTrue("nothing was sent", bodies.isEmpty())
        // The server has it after all.
        unread = null
        until("takes it back") { model.chatGone == null }
    }

    @Test
    fun aReportThatNeedsAPersonSaysWhyAndNeverItsWords() {
        for ((id, origin) in mapOf("m1" to "report", "m2" to "own-thread", "m3" to "report")) {
            states[id] = "held"
            texts[id] = "[Message from Zapper {}]\n\nDone"
            origins[id] = origin
        }
        needs["m1"] = "plan-or-credits-needed"
        // This one waits for nothing but its computer: there is nothing to say of it.
        needs["m2"] = "computer-asleep"
        open()
        until("says why") { model.recordRows.map { it.messageId } == listOf("m1") }
        val row = model.recordRows.single()
        assertNull(row.shownWords)
        assertEquals(
            "A plan or more credits are needed to run this. (plan-or-credits-needed) Reference: ${CloudMessages.reference("m1")}",
            row.personNotice,
        )
        // Nor in the queue, nor as a notice once it ended.
        assertTrue(model.queue.rows.isEmpty())
        states["m1"] = "interrupted"
        until("says nothing more") { model.recordRows.isEmpty() }
        assertTrue(model.messageNotices.isEmpty() && model.shownMessages.isEmpty())
    }

    @Test
    fun aFileTheComputerDoesNotHaveSaysSoAtSendWhileItSleeps() {
        val file = obj("path" to "photo.png".json())
        vault { updateMetadata(key) { it.copy(attachments = listOf(file)) } }
        open()
        // Whatever the app says, however briefly: a computer that can't be reached clears it again.
        val said = CopyOnWriteArrayList<String>()
        val watch = androidx.compose.runtime.snapshots.Snapshot.registerGlobalWriteObserver { model.error?.let(said::add) }
        model.updateDraft("Look")
        model.send()
        until("says why") { said.any { it.contains("Upload this attachment") } }
        watch.dispose()
        // Nothing was sent or lost: it is all still in the composer.
        assertEquals("Look", model.draft)
        assertEquals(listOf<JsonElement>(file), model.attachments.toList())
        assertTrue(bodies.isEmpty() && saved().outbox.isEmpty())
        until("can send again") { !model.sending }
    }
}

/** The key store of a device, which plain Java has none of. */
class MemoryKeys : Provider("AndroidKeyStore", 1.0, "Keys in memory") {
    init {
        put("KeyStore.AndroidKeyStore", Store::class.java.name)
        put("KeyGenerator.AES", Generator::class.java.name)
        put("KeyPairGenerator.EC", PairGenerator::class.java.name)
    }

    class Generator : KeyGeneratorSpi() {
        override fun engineInit(random: SecureRandom?) {}

        override fun engineInit(params: AlgorithmParameterSpec?, random: SecureRandom?) {}

        override fun engineInit(size: Int, random: SecureRandom?) {}

        override fun engineGenerateKey(): SecretKey =
            KeyGenerator.getInstance("AES", Security.getProviders("KeyGenerator.AES").first { it !is MemoryKeys })
                .apply { init(256) }
                .generateKey()
                .also { keys["zuse.native.storage"] = it }
    }

    class PairGenerator : KeyPairGeneratorSpi() {
        override fun initialize(size: Int, random: SecureRandom?) {}

        override fun initialize(params: AlgorithmParameterSpec?, random: SecureRandom?) {}

        override fun generateKeyPair(): KeyPair =
            KeyPairGenerator.getInstance("EC", Security.getProviders("KeyPairGenerator.EC").first { it !is MemoryKeys })
                .apply { initialize(java.security.spec.ECGenParameterSpec("secp256r1")) }
                .generateKeyPair()
                .also {
                    keys["zuse.native.device"] = it.private
                    certificate = Holder(it.public)
                }
    }

    /** Only its public key is ever read. */
    class Holder(private val key: PublicKey) : Certificate("X.509") {
        override fun getEncoded() = ByteArray(0)

        override fun verify(key: PublicKey?) {}

        override fun verify(key: PublicKey?, provider: String?) {}

        override fun toString() = "test"

        override fun getPublicKey() = key
    }

    class Store : KeyStoreSpi() {
        override fun engineGetKey(alias: String, password: CharArray?): Key? = keys[alias]

        override fun engineLoad(stream: InputStream?, password: CharArray?) {}

        override fun engineLoad(param: KeyStore.LoadStoreParameter?) {}

        override fun engineGetCertificateChain(alias: String?): Array<Certificate>? = null

        override fun engineGetCertificate(alias: String?): Certificate? = certificate

        override fun engineGetCreationDate(alias: String?) = Date(0)

        override fun engineSetKeyEntry(alias: String, key: Key, password: CharArray?, chain: Array<out Certificate>?) {}

        override fun engineSetKeyEntry(alias: String?, key: ByteArray?, chain: Array<out Certificate>?) {}

        override fun engineSetCertificateEntry(alias: String?, cert: Certificate?) {}

        override fun engineDeleteEntry(alias: String) {
            keys.remove(alias)
        }

        override fun engineAliases(): Enumeration<String> = Collections.enumeration(keys.keys)

        override fun engineContainsAlias(alias: String) = alias in keys

        override fun engineSize() = keys.size

        override fun engineIsKeyEntry(alias: String) = alias in keys

        override fun engineIsCertificateEntry(alias: String?) = false

        override fun engineGetCertificateAlias(cert: Certificate?): String? = null

        override fun engineStore(stream: OutputStream?, password: CharArray?) {}
    }

    private companion object {
        val keys = Hashtable<String, Key>()
        var certificate: Certificate? = null
    }
}
