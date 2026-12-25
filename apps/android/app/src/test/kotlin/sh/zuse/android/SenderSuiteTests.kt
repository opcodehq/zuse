package sh.zuse.android

import android.os.Looper
import androidx.lifecycle.viewModelScope
import androidx.test.core.app.ApplicationProvider
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.URL
import java.security.Security
import kotlin.concurrent.thread
import kotlinx.coroutines.*
import kotlinx.serialization.json.*
import org.junit.*
import org.junit.Assert.*
import org.junit.runner.RunWith
import org.robolectric.ParameterizedRobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import sh.zuse.core.*

/**
 * The sender suite every app that sends messages passes (crates/protocol/fixtures/messages/
 * sender-suite), driven through the app's view model and its one outbox against the contract's own
 * `fake-messages` server; needs `-PdeploymentProfile=staging` and `ZUSE_FAKE_MESSAGES` (the binary).
 *
 * A phone's files are on the chat's computer from the moment they are attached, so the app has no
 * upload to the server: a scenario's upload is this driver's step in front of the outbox (once per
 * file, tried again until it is taken, begun again after a kill), and the message then names the file.
 *
 * Each scenario runs as written and, where it asks for it, once more per step with the app killed
 * and started again after that step. From a step that sends until the next step that isn't a send,
 * a kill or a restart, nothing leaves the phone for that conversation: "sent quickly" and "killed
 * after Send" then mean the same thing every run (the row is saved and nothing has left). The order
 * of `accepted` is held per conversation, which is what I5 promises; two conversations race.
 */
@RunWith(ParameterizedRobolectricTestRunner::class)
@Config(sdk = [35])
class SenderSuiteTests(private val name: String, private val killAfter: Int) {
    companion object {
        private val directory = File("../../../crates/protocol/fixtures/messages/sender-suite")

        private fun scenario(name: String) = WireJson.parseToJsonElement(directory.resolve("$name.json").readText())

        @JvmStatic
        @ParameterizedRobolectricTestRunner.Parameters(name = "{0} killed after step {1}")
        fun runs(): List<Array<Any>> {
            val files = directory.listFiles { file -> file.extension == "json" }
            check(!files.isNullOrEmpty()) { "No sender suite at $directory" }
            return files.map { it.nameWithoutExtension }.sorted().flatMap { name ->
                val read = scenario(name)
                val kills = if (read.flag("killAtEachStep")) read.array("client").indices else IntRange.EMPTY
                (listOf(-1) + kills).map { arrayOf<Any>(name, it) }
            }
        }
    }

    /** Between the app and the fake: what the network does to a phone. */
    private class Network(private val target: Int) {
        /** Every request fails before it leaves. */
        @Volatile var offline = false
        /** Messages and acts of these conversations (their paths) and uploads fail before they leave. */
        @Volatile var holding = emptySet<String>()
        private val listener = ServerSocket().apply { reuseAddress = true; bind(java.net.InetSocketAddress(InetAddress.getByName("127.0.0.1"), 28700)) }

        init {
            thread(isDaemon = true) {
                while (true) {
                    val client = try { listener.accept() } catch (_: IOException) { break }
                    thread(isDaemon = true) { runCatching { serve(client) }; runCatching { client.close() } }
                }
            }
        }

        private fun serve(client: Socket) {
            if (offline) return
            val input = client.getInputStream()
            val request = ByteArrayOutputStream()
            // The head, then as much body as it says it has.
            while (!request.toString(Charsets.ISO_8859_1).endsWith("\r\n\r\n")) {
                val byte = input.read()
                if (byte < 0) return
                request.write(byte)
            }
            val head = request.toString(Charsets.ISO_8859_1)
            val line = head.substringBefore("\r\n")
            if (holding.any { "POST $it" in line } || (holding.isNotEmpty() && " /uploads/" in line)) return
            val length = Regex("(?i)content-length: *(\\d+)").find(head)?.groupValues?.get(1)?.toInt() ?: 0
            repeat(length) { request.write(input.read().also { if (it < 0) return }) }
            Socket("127.0.0.1", target).use { server ->
                server.getOutputStream().write(request.toByteArray())
                server.getOutputStream().flush()
                server.getInputStream().copyTo(client.getOutputStream())
            }
        }

        fun close() = listener.close()
    }

    /** The files of a message on their way up, before it can be sent. */
    private class Upload(val step: JsonElement) {
        @Volatile var done = false
        @Volatile var abandoned = false

        init {
            thread(isDaemon = true) {
                for (file in step.array("files")) {
                    while (!abandoned) {
                        val taken =
                            runCatching {
                                val connection = URL("http://127.0.0.1:28700/uploads/${file.text("name")}").openConnection() as HttpURLConnection
                                connection.requestMethod = "PUT"
                                connection.doOutput = true
                                connection.outputStream.use { it.write(ByteArray(file.long("bytes")!!.toInt())) }
                                connection.responseCode == 200 && WireJson.parseToJsonElement(connection.inputStream.readBytes().decodeToString()).text("assetId") != null
                            }
                        if (taken.getOrDefault(false)) break
                        Thread.sleep(20)
                    }
                }
                done = !abandoned
            }
        }
    }

    private class Sent(val id: String, val workspace: String, val session: String, val text: String, val files: List<JsonElement>)

    private val app
        get() = ApplicationProvider.getApplicationContext<ZuseApplication>()

    private lateinit var fake: Process
    private var port = 0
    private lateinit var network: Network
    private lateinit var model: WorkspaceViewModel
    private val sent = LinkedHashMap<String, Sent>()
    /** Labels whose draft was sent as another message: seen as a draft then, and not one any more. */
    private val resent = HashSet<String>()
    /** The chat on screen, which a restart opens again. */
    private var open: Pair<String, String>? = null
    private var upload: Upload? = null

    @Before
    fun start() {
        val binary = checkNotNull(System.getenv("ZUSE_FAKE_MESSAGES")) { "Set ZUSE_FAKE_MESSAGES to the fake-messages binary" }
        fake = ProcessBuilder(binary, "--port", "0").redirectErrorStream(true).start()
        port = fake.inputStream.bufferedReader().readLine().substringAfterLast(":").trim().toInt()
        network = Network(port)
        if (Security.getProvider("AndroidKeyStore") == null) Security.addProvider(MemoryKeys())
        val claims = """{"sub":"user_test","email":"ada@zuse.invalid","exp":4102444800}""".toByteArray().base64Url()
        background { app.vault.write("account", """{"access_token":"e30.$claims.test","refresh_token":"test","user":{"first_name":"Sam"}}""") }
        AIConsent.allowed = true
    }

    @After
    fun stop() {
        if (!::fake.isInitialized) return
        app.outbox.stop()
        if (::model.isInitialized) model.viewModelScope.cancel()
        if (::network.isInitialized) network.close()
        fake.destroyForcibly()
    }

    // ---------------------------------------------------------------- the fake

    private fun control(method: String, path: String, body: String? = null): JsonElement {
        val connection = URL("http://127.0.0.1:$port$path").openConnection() as HttpURLConnection
        connection.requestMethod = method
        if (body != null) {
            connection.doOutput = true
            connection.outputStream.use { it.write(body.toByteArray()) }
        }
        val text = (if (connection.responseCode < 400) connection.inputStream else connection.errorStream)?.use { it.readBytes().decodeToString() }.orEmpty()
        check(connection.responseCode == 200) { "$method $path answered ${connection.responseCode}: $text" }
        return WireJson.parseToJsonElement(text)
    }

    private fun script(rules: List<JsonElement>) = control("POST", "/__fake/script", obj("rules" to JsonArray(rules)).toString())

    private fun log() = control("GET", "/__fake/log")

    private fun requests(route: String) = log().array("requests").count { it.text("route") == route }

    // ---------------------------------------------------------------- the app

    private fun key(workspace: String, session: String) = "${BuildConfig.API_URL}|user_test|personal|workspace:$workspace|$session"

    /** Work off the main thread, which keeps turning meanwhile: the vault may wait for it. */
    private fun <T> background(work: suspend () -> T): T {
        val answer = CoroutineScope(Dispatchers.IO).async { runCatching { work() } }
        while (!answer.isCompleted) {
            shadowOf(Looper.getMainLooper()).idle()
            Thread.sleep(1)
        }
        return runBlocking { answer.await() }.getOrThrow()
    }

    private fun saved(of: Sent) = background { app.vault.readMetadata(key(of.workspace, of.session)) }

    private fun row(of: Sent) = saved(of).outbox.firstOrNull { it.messageId == of.id }

    private fun shows(of: Sent) = open == of.workspace to of.session

    /** I2, whenever anybody looks: a message on its way is never in the composer as well. */
    private fun neverBoth() {
        for ((label, message) in sent) {
            val held = saved(message)
            assertFalse(
                "$label is on its way and a draft at once: $held",
                held.outbox.any { it.messageId == message.id && it.refusal == null && it.body.isNotEmpty() } && message.text in held.draft,
            )
        }
    }

    /** The app gets on with its work; a message whose files are up is sent. */
    private fun turn() {
        shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(50))
        val ready = upload?.takeIf { it.done } ?: return
        upload = null
        send(ready.step, uploaded = true)
    }

    /** What the outbox logged last. */
    private fun said() = org.robolectric.shadows.ShadowLog.getLogsForTag("zuse-outbox").takeLast(30).map { it.msg }

    private fun until(what: String, seconds: Int = 10, condition: () -> Boolean) {
        val end = System.nanoTime() + seconds * 1_000_000_000L
        var turn = 0
        while (System.nanoTime() < end) {
            turn()
            if (condition()) return
            if (turn++ % 8 == 0) neverBoth()
            Thread.sleep(4)
        }
        fail("$name killed after step $killAfter: $what; draft=${model.draft} sending=${model.sendingMessages.map { it.text }} error=${model.error} outbox=${said()} log=${log()}")
    }

    private fun show(workspace: String, session: String) {
        if (open == workspace to session) return
        if (open?.first == workspace) model.selectSession(Session(session, "p", "Chat", providerId = "", model = ""))
        else model.openCloud(CloudChat(workspace, "p", "c-$workspace", session, title = "Chat", repositoryDisplayName = "acme/web", state = "paused", runtimeState = "paused"))
        open = workspace to session
        until("opens $workspace $session") { model.selectedSession?.id == session && model.inputsReady }
    }

    private fun launch() {
        model = WorkspaceViewModel(app)
        until("signs in") { model.signedIn }
        open?.let { (workspace, session) ->
            open = null
            show(workspace, session)
        }
        // What was on its way up when the app died starts again.
        upload?.let { upload = Upload(it.step) }
    }

    /** The app dies where it is, with no word of goodbye; what it saved is all the next one has. */
    private fun kill() {
        app.outbox.stop()
        model.viewModelScope.cancel()
        upload?.abandoned = true
    }

    private fun send(step: JsonElement, uploaded: Boolean = false) {
        val workspace = step.text("workspace") ?: "ws-1"
        val session = step.text("session") ?: "session-1"
        val text = step.text("text")!!
        if (!uploaded) network.holding += CloudMessages.path(workspace, session)
        show(workspace, session)
        if (!uploaded && step.array("files").isNotEmpty()) {
            upload = Upload(step)
            return
        }
        until("is ready to send") { !model.sending }
        assertEquals("the composer is empty before ${step.text("label")} is typed", "", model.draft)
        // A file is where a phone's files are by the time of Send: on the chat's computer.
        val files = step.array("files").map { obj("path" to "/home/zuse/uploads/${it.text("name")}".json(), "name" to it.text("name")!!.json()) }
        model.attachments.addAll(files)
        model.updateDraft(text)
        model.send()
        var id: String? = null
        until("saves ${step.text("label")} before anything is sent") {
            id =
                background { app.vault.readMetadata(key(workspace, session)) }.outbox.firstOrNull { it.text == text && it.body.isNotEmpty() }?.messageId
                    // Answered already, when nothing held it back.
                    ?: log().array("requests").firstOrNull { it.text("route") == "submit" && "\"text\":\"$text\"" in it.text("body").orEmpty() }?.text("messageId")
            id != null
        }
        val message = Sent(id!!, workspace, session, text, files)
        sent[step.text("label")!!] = message
        // Its text left the composer, or is back there because the server has already refused it.
        if (model.draft.isNotEmpty()) {
            assertEquals(text, model.draft)
            until("is a draft because it was refused") { row(message).let { it == null || it.refusal != null } }
            assertTrue("${step.text("label")} is a draft and at the server", log().array("accepted").none { it.text("messageId") == id })
            assertTrue("${step.text("label")} is a draft and nothing refused it", requests("submit") > 0)
        }
    }

    /** The draft a message became is changed and sent: a new message with the files the draft has, none uploaded again. */
    private fun sendDraft(step: JsonElement) {
        val of = sent.getValue(step.text("of")!!)
        show(of.workspace, of.session)
        if (step.text("label")!! !in sent) {
            until("has ${step.text("of")} back as a draft, text and files") {
                row(of) == null && of.text in model.draft && model.attachments.containsAll(of.files) && !model.sending
            }
            neverBoth()
            resent += step.text("of")!!
            model.updateDraft(step.text("text")!!)
            model.send()
        }
        var id: String? = null
        until("saves ${step.text("label")} before anything is sent") {
            id =
                saved(of).outbox.firstOrNull { it.text == step.text("text") && it.body.isNotEmpty() }?.messageId
                    ?: log().array("requests").firstOrNull { it.text("route") == "submit" && "\"text\":\"${step.text("text")}\"" in it.text("body").orEmpty() }?.text("messageId")
            id != null
        }
        sent[step.text("label")!!] = Sent(id!!, of.workspace, of.session, step.text("text")!!, of.files)
    }

    private fun act(step: JsonElement) {
        val message = sent.getValue(step.text("label")!!)
        when (step.text("verb")) {
            "cancel" -> {
                show(message.workspace, message.session)
                // Remove, or Edit: the same cancel at the server, and only Edit wants the message back.
                val discard = step.flag("discard")
                var onItsWay = false
                var asRecord = false
                until("saves the cancel") {
                    val now = row(message)
                    when {
                        now?.cancelling == true -> true
                        log().array("requests").any { it.text("route") == "act" && it.text("messageId") == message.id } -> true
                        // Still on its way: the outbox's own cancel.
                        now != null && !onItsWay -> {
                            onItsWay = true
                            if (discard) model.removeSending(now) else model.rewriteSending(now)
                            false
                        }
                        // The server's by now, maybe since the tap above, which then did nothing: the
                        // person sees it turn into a waiting message and acts on that.
                        now == null && !asRecord -> {
                            val waits = log().array("accepted").any { it.text("messageId") == message.id && it.text("state") == "held" }
                            // A waiting message is acted on as the app knows it, which it does a moment after the chat
                            // opens: its queue row when the server placed it in the queue, its record otherwise.
                            val known =
                                model.queue.rows.firstOrNull { it.messageId == message.id }
                                    ?: model.recordedMessages.firstOrNull { it.messageId == message.id }?.let { MessageQueue.Row(it.messageId, it.messageId, it.text, it.files, false, it.revision, attachments = it.attachments) }
                            if (known != null || !waits) {
                                asRecord = true
                                val row = known ?: MessageQueue.Row(message.id, message.id, message.text, 0, false, 0)
                                if (discard) model.actOnQueue(QueueAction.Remove, row) else model.rewrite(row)
                            }
                            false
                        }
                        else -> false
                    }
                }
            }
            "edit" -> {
                // The app has no editing of a waiting cloud message: this is its one way of acting on a record.
                val cloud = CloudClient(BuildConfig.API_URL, app.account::token, allowLoopbackHttp = true)
                val record = background { cloud.records(message.workspace, message.session, ids = listOf(message.id)) }.records.single()
                val revision = record.revision - if (step.flag("stale")) 1 else 0
                val verb = CloudMessages.Verb.Edit(CloudMessages.content(step.text("text")!!))
                val refused = runCatching { background { cloud.act(message.workspace, message.session, message.id, verb, revision) } }.exceptionOrNull()
                assertEquals(step.flag("stale"), (refused as? MessageRefused)?.refusal?.reason == "message-changed")
            }
            else -> fail("The suite has no ${step.text("verb")} for a phone yet")
        }
    }

    private fun run(step: JsonElement) {
        val kind = step.text("step")
        if (kind !in listOf("send", "kill", "restart")) network.holding = emptySet()
        when (kind) {
            "send" -> send(step)
            "act" -> act(step)
            "send-draft" -> sendDraft(step)
            "kill" -> kill()
            "restart" -> launch()
            "offline" -> network.offline = true
            "online" -> network.offline = false
            "open-workspace" -> show(step.text("workspace")!!, "session-1")
            "settle" -> until("settles") { upload == null && sent.values.none { message -> row(message).let { it != null && it.refusal == null } } }
            "wait-requests" -> until("sees ${step.long("count")} on ${step.text("route")}") { requests(step.text("route")!!) >= step.long("count")!! }
            "advance" -> {
                val message = sent.getValue(step.text("label")!!)
                control("POST", "/__fake/advance", obj("workspace" to message.workspace.json(), "session" to message.session.json(), "messageId" to message.id.json(), "state" to step.text("state")!!.json()).toString())
            }
            "script" -> script(step.array("server"))
            else -> fail("Unknown step $kind")
        }
    }

    /** Everything `expect` and the suite's standing rules ask, as what is wrong; nothing when all holds. */
    private fun wrong(expect: JsonElement): List<String> {
        val log = log()
        val wrong = ArrayList<String>()
        val accepted = log.array("accepted")
        fun ids(labels: List<JsonElement>) = labels.map { sent[it.jsonPrimitive.content]?.id ?: "never sent: $it" }
        fun state(id: String) = accepted.firstOrNull { it.text("messageId") == id }?.text("state")
        // I5: within a conversation, the order of sending is the order of accepting. I1: each id once.
        fun inOrder(all: List<String>) = all.groupBy { id -> sent.values.firstOrNull { it.id == id }?.let { it.workspace to it.session } }
        val taken = accepted.map { it.text("messageId").orEmpty() }
        if (inOrder(taken) != inOrder(ids(expect.array("accepted")))) wrong += "accepted $taken, not ${ids(expect.array("accepted"))}"
        if (log.array("cancelledUnseen").map { it.jsonPrimitive.content }.toSet() != ids(expect.array("cancelledUnseen")).toSet()) wrong += "cancelledUnseen ${log.field("cancelledUnseen")}"
        for ((label, wanted) in (expect.field("states") as? JsonObject).orEmpty())
            if (state(sent.getValue(label).id) != wanted.jsonPrimitive.content) wrong += "$label is ${state(sent.getValue(label).id)} at the server, not $wanted"
        for ((label, wanted) in expect.field("client").jsonObject) {
            if (label in resent) continue
            val message = sent.getValue(label)
            val held = saved(message)
            val row = held.outbox.firstOrNull { it.messageId == message.id }
            val drafted = message.text in held.draft && held.attachments.containsAll(message.files)
            val stands = state(message.id).let { it != null && it != "cancelled" }
            val composed = message.text in model.draft && model.attachments.containsAll(message.files)
            val shown =
                message.id in model.recordedMessages.map { it.messageId } || message.id in model.queue.rows.map { it.messageId } || state(message.id) == "finished"
            val right =
                when (wanted.jsonPrimitive.content) {
                    // The server's, read from its records; nothing of it left in the outbox or the composer.
                    "record" -> (row == null || row.refusal?.reason == OutboxRow.SENT) && !drafted && stands && (!shows(message) || (shown && !composed && model.sendingMessages.none { it.messageId == message.id }))
                    // Back in its chat's composer, text and files; nothing on its way, nothing at the server.
                    "draft" -> (row == null || row.refusal != null) && drafted && !stands && (!shows(message) || composed)
                    // Removed: nowhere at all.
                    "discarded" -> row == null && !drafted && !stands && (!shows(message) || (!composed && model.sendingMessages.none { it.messageId == message.id } && model.queue.rows.none { it.messageId == message.id }))
                    "sending" -> row != null && row.refusal == null && !drafted && (!shows(message) || model.sendingMessages.any { it.messageId == message.id } || shown)
                    else -> false
                }
            if (!right) wrong += "$label is not $wanted: row=$row draft=${held.draft} files=${held.attachments.size} server=${state(message.id)} composer=${model.draft} shown=$shown"
        }
        for ((file, count) in (expect.field("uploads") as? JsonObject).orEmpty())
            if (log.field("uploads").long(file) != count.jsonPrimitive.long) wrong += "$file was uploaded ${log.field("uploads").long(file)} times, not $count"
        for ((file, count) in (expect.field("uploadsAtMost") as? JsonObject).orEmpty())
            if ((log.field("uploads").long(file) ?: 0) > count.jsonPrimitive.long) wrong += "$file was uploaded ${log.field("uploads").long(file)} times, more than $count"
        for ((route, count) in (expect.field("requestsExactly") as? JsonObject).orEmpty())
            if (requests(route) != count.jsonPrimitive.int) wrong += "${requests(route)} requests on $route, not $count"
        for ((route, count) in (expect.field("requestsAtLeast") as? JsonObject).orEmpty())
            if (requests(route) < count.jsonPrimitive.int) wrong += "${requests(route)} requests on $route, fewer than $count"
        if (log.array("violations").isNotEmpty()) wrong += "violations ${log.field("violations")}"
        // Every resend of a message is the bytes of its first send.
        val bodies = log.array("requests").filter { it.text("route") == "submit" }.groupBy({ it.text("messageId") }, { it.text("body") })
        bodies.filterValues { it.toSet().size > 1 }.keys.forEach { wrong += "$it was sent as different bytes" }
        return wrong
    }

    @Test
    fun scenario() {
        val read = scenario(name)
        val steps = read.array("client").toMutableList()
        if (killAfter >= 0) steps.addAll(killAfter + 1, listOf(obj("step" to "kill".json()), obj("step" to "restart".json())))
        app.outbox.attemptMs = read.field("timing").long("attemptMs")!!
        app.outbox.backoffMs = read.field("timing").array("backoffMs").map { it.jsonPrimitive.long }
        control("POST", "/__fake/reset")
        script(read.array("server"))
        launch()
        steps.forEach(::run)
        network.holding = emptySet()
        val expect = read.field("expect")
        var last = listOf("not checked")
        val end = System.nanoTime() + 10_000_000_000L
        while (last.isNotEmpty() && System.nanoTime() < end) {
            turn()
            last = if (sent.keys.containsAll(expect.field("client").jsonObject.keys)) wrong(expect) else listOf("not everything was sent yet")
            Thread.sleep(10)
        }
        neverBoth()
        assertTrue("$name killed after step $killAfter: $last; outbox=${said()} log=${log()}", last.isEmpty())
    }
}
