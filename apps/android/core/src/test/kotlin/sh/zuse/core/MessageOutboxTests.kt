package sh.zuse.core

import java.util.concurrent.CopyOnWriteArrayList
import kotlin.test.*
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.*

/**
 * The outbox against a server that answers from this file: what it asks, in which order, and what
 * is left on the phone afterwards. The shared sender suite (crates/protocol/fixtures/messages/
 * sender-suite, against the `fake-messages` binary) is driven through the app in SenderSuiteTests.
 */
class MessageOutboxTests {
    /** The three message routes, with a log of what was accepted. Each request takes the next of [script]. */
    private class Server {
        /** Every request seen, as "POST m1", "CANCEL m1" or "GET". */
        val asked = CopyOnWriteArrayList<String>()
        val bodies = CopyOnWriteArrayList<String>()
        /** Every id accepted, in order; an id is in it once however often it was sent. */
        val accepted = CopyOnWriteArrayList<String>()
        val states = java.util.concurrent.ConcurrentHashMap<String, String>()
        /** "lose": nothing arrives. "drop": it arrives and the reply is lost. A status, "garbage", or "refuse:reason", with "/asset id" for a file it no longer has. */
        val script = java.util.concurrent.ConcurrentLinkedQueue<String>()
        @Volatile var down = false
        /** The chat's settings as a read of its records has them; null while that read fails. */
        @Volatile var settings: String? = "null"

        fun answer(method: String, path: String, body: String?): CloudAnswer? {
            if (method == "GET") {
                asked += "GET"
                if (down) return null
                val settings = settings ?: return CloudAnswer(503, "{}")
                val ids = path.substringAfter("ids=", "").substringBefore("&").split(",")
                val records = states.filterKeys { it in ids }.map { """{"messageId":"${it.key}","sessionId":"s","state":"${it.value}"}""" }
                return CloudAnswer(200, """{"records":[${records.joinToString(",")}],"revision":1,"more":false,"settings":{"sessionId":"s","settings":$settings,"revision":1}}""")
            }
            val cancel = path.endsWith("/act")
            val id = if (cancel) path.removeSuffix("/act").substringAfterLast("/") else WireJson.parseToJsonElement(body!!).text("messageId")!!
            asked += (if (cancel) "CANCEL " else "POST ") + id
            if (!cancel) bodies += body!!
            if (down) return null
            val step = script.poll() ?: "ok"
            when {
                step == "lose" -> return null
                step == "garbage" -> return CloudAnswer(200, "<html>busy</html>")
                step == "404" -> return CloudAnswer(404, "Not Found")
                step.startsWith("refuse:") -> {
                    val (reason, gone) = (step.removePrefix("refuse:") + "/").split("/")
                    val missing = if (gone.isEmpty()) "" else ""","missing":["$gone"]"""
                    return CloudAnswer(422, """{"reason":"$reason","code":"refused_for_test"$missing}""")
                }
                step.toIntOrNull() != null -> return CloudAnswer(step.toInt(), "{}")
            }
            // A cancel of what hasn't started stops it for good; a message that started stands.
            if (cancel && states[id] != "started") states[id] = "cancelled"
            if (!cancel && states.putIfAbsent(id, "accepted") == null) accepted += id
            return if (step == "drop") null else CloudAnswer(200, """{"messageId":"$id","state":"${states[id]}","attempt":1,"revision":1}""")
        }

        /** What the server will run. */
        val records
            get() = accepted.filter { states[it] != "cancelled" }
    }

    private class Store : OutboxStore {
        private val lock = Mutex()
        private val known = HashSet<String>()
        private val saved = HashMap<String, SessionMetadata>()

        override suspend fun conversations() = lock.withLock { known.toSet() }

        override suspend fun remember(conversation: String) = lock.withLock { known += conversation; Unit }

        override suspend fun read(conversation: String) = lock.withLock { saved[conversation] ?: SessionMetadata() }

        override suspend fun update(conversation: String, change: (SessionMetadata) -> SessionMetadata) =
            lock.withLock { change(saved[conversation] ?: SessionMetadata()).also { saved[conversation] = it } }

        /** This store as a process that can die has it: once [dead], it writes nothing more. */
        fun of(dead: () -> Boolean): OutboxStore =
            object : OutboxStore by this {
                override suspend fun update(conversation: String, change: (SessionMetadata) -> SessionMetadata) =
                    lock.withLock {
                        if (dead()) throw CancellationException("killed")
                        change(saved[conversation] ?: SessionMetadata()).also { saved[conversation] = it }
                    }
            }
    }

    private val server = Server()
    private val store = Store()
    private val key = "account|workspace:w|s"

    private fun outbox(transport: suspend (OutboxRow, String, String, String?) -> CloudAnswer? = { _, method, path, body -> server.answer(method, path, body) }) =
        MessageOutbox(store, transport, pause = { delay(1) })

    private fun row(id: String, text: String = "Text of $id", files: List<JsonElement> = emptyList()) =
        OutboxRow(id, "w", "s", CloudMessages.submit(id, CloudMessages.content(text), null, CloudMessages.Intent.Run), text, files)

    /** A message the server has, as a person sees it listed. */
    private fun record(id: String, files: List<JsonElement> = emptyList()) = OutboxRow(id, "w", "s", "", "Text of $id", files)

    private suspend fun until(what: String, condition: suspend () -> Boolean) {
        try {
            withTimeout(10_000) { while (!condition()) delay(2) }
        } catch (_: TimeoutCancellationException) {
            fail("$what; asked=${server.asked} accepted=${server.accepted} saved=${store.read(key)}")
        }
    }

    private suspend fun rows() = store.read(key).outbox

    private suspend fun draft() = store.read(key).draft

    @Test
    fun `a message is sent again as the very same bytes until a receipt`() = runBlocking {
        server.script += listOf("lose", "500", "404", "garbage", "401", "drop")
        val sent = row("m1")
        store.update(key) { it.copy(draft = sent.text) }
        outbox().send(key, sent)
        assertEquals("", draft(), "the row and the cleared draft are one write")
        until("is answered") { rows().isEmpty() }
        assertEquals(7, server.bodies.size)
        assertEquals(setOf(sent.body), server.bodies.toSet())
        assertEquals(listOf("m1"), server.accepted)
        assertEquals("", draft())
    }

    @Test
    fun `the next message never goes before the one ahead is answered`() = runBlocking {
        server.script += listOf("lose", "503", "drop", "ok", "lose", "ok")
        val outbox = outbox()
        for (id in listOf("m1", "m2", "m3")) outbox.send(key, row(id))
        until("all are answered") { rows().isEmpty() }
        assertEquals(listOf("m1", "m2", "m3"), server.accepted)
        val order = server.asked.map { it.removePrefix("POST ") }
        assertEquals(order.sorted(), order, "each id is finished with before the next is asked")
    }

    @Test
    fun `nothing but an answer gives a message back`() = runBlocking {
        server.down = true
        val outbox = outbox()
        outbox.send(key, row("m1"))
        until("keeps asking") { server.asked.size > 6 }
        assertEquals("", draft())
        assertEquals(listOf("m1"), rows().map { it.messageId })
        assertNull(rows().single().refusal)
        server.down = false
        until("is answered") { rows().isEmpty() }
        assertEquals(listOf("m1"), server.records)
    }

    @Test
    fun `a refusal gives the message back once and stays to say why`() = runBlocking {
        server.script += listOf("503", "refuse:plan-or-credits-needed")
        server.down = true
        val outbox = outbox()
        val file = obj("path" to "/up/a.png".json())
        store.update(key) { it.copy(draft = "Text of m1", attachments = listOf(file)) }
        outbox.send(key, row("m1", files = listOf(file)))
        // Typed while it was on its way.
        store.update(key) { it.copy(draft = "typed since") }
        server.down = false
        until("is refused") { rows().singleOrNull()?.refusal != null }
        assertEquals("Text of m1\n\ntyped since", draft())
        assertEquals(listOf(file), store.read(key).attachments)
        assertEquals("Not sent · Needs a paid plan or credits", rows().single().notSent)
        assertTrue(server.accepted.isEmpty())
        // It is only a notice now: it is never sent again, and holds nobody.
        val asked = server.asked.size
        outbox.start("account")
        outbox.send(key, row("m2")) { it.copy(draft = "") }
        until("the next one goes") { server.accepted.toList() == listOf("m2") && rows().isEmpty() }
        assertEquals(asked + 1, server.asked.count { it != "GET" })
    }

    @Test
    fun `a message picked for before the settings were known waits for them and names the pick`() = runBlocking {
        server.settings = null
        server.script += listOf("lose", "drop")
        val pick = obj("harness" to "codex".json(), "model" to "sol".json(), "reasoning" to "high".json())
        var outbox = outbox()
        outbox.send(key, row("m1").copy(pick = pick))
        outbox.send(key, row("m2"))
        until("asks more than once") { server.asked.size > 3 }
        assertEquals(setOf("GET"), server.asked.toSet(), "nothing is sent without the pick, nor before it")
        // The app dies: the pick is saved with its message.
        outbox.stop()
        assertEquals(listOf(pick, null), rows().map { it.pick })
        server.settings = """{"harness":"claude-code","model":"opus","reasoning":"low","sandbox":"workspace-write","plan":true,"modelOptions":{"fast":"on"}}"""
        outbox = outbox()
        outbox.start("account")
        until("are sent") { rows().isEmpty() }
        assertEquals(listOf("m1", "m2"), server.accepted)
        val (first, second) = server.bodies.toSet().map { WireJson.parseToJsonElement(it) }
        assertEquals(4, server.bodies.size, "the same bytes until the answer")
        assertEquals(
            WireJson.parseToJsonElement("""{"harness":"codex","model":"sol","reasoning":"high","sandbox":"workspace-write","plan":true,"modelOptions":{}}"""),
            JsonObject((first.field("settings") as JsonObject).filterValues { it != JsonNull }),
        )
        assertNull(second.field("settings") as? JsonObject, "nothing was picked for the second")
    }

    @Test
    fun `a chat opened empty has no settings to add to a pick`() = runBlocking {
        outbox().send(key, row("m1").copy(pick = obj("harness" to "codex".json(), "model" to "sol".json())))
        until("is sent") { rows().isEmpty() }
        val settings = WireJson.parseToJsonElement(server.bodies.single()).field("settings")
        assertEquals("sol", settings.text("model"))
        assertEquals(AccessLevel.ASK, settings.text("sandbox"))
    }

    @Test
    fun `a dismissed refusal is gone`() = runBlocking {
        server.script += "refuse:model-not-offered"
        val outbox = outbox()
        outbox.send(key, row("m1"))
        until("is refused") { rows().singleOrNull()?.refusal != null }
        outbox.dismiss(key, "m1")
        assertTrue(rows().isEmpty())
        assertEquals("Text of m1", draft())
    }

    @Test
    fun `a cancelled receipt gives the message back`() = runBlocking {
        server.states["m1"] = "cancelled"
        outbox().send(key, row("m1"))
        until("is given back") { rows().isEmpty() }
        assertEquals("Text of m1", draft())
        assertTrue(server.records.isEmpty())
    }

    @Test
    fun `taking a message back is the server's cancel, landed or not`() = runBlocking {
        server.down = true
        val outbox = outbox()
        outbox.send(key, row("m1"))
        outbox.send(key, row("m2"))
        until("is asking") { server.asked.isNotEmpty() }
        outbox.cancel(key, row("m1"))
        assertEquals("", draft(), "not before the server says so")
        server.down = false
        until("both are answered") { rows().isEmpty() }
        assertTrue("CANCEL m1" in server.asked)
        assertEquals("Text of m1", draft())
        assertEquals(listOf("m2"), server.records)
    }

    @Test
    fun `removing a message is the server's cancel too, and then it is gone`() = runBlocking {
        server.down = true
        val outbox = outbox()
        store.update(key) { it.copy(draft = "typed") }
        outbox.send(key, row("m1")) { it }
        until("is asking") { server.asked.isNotEmpty() }
        outbox.cancel(key, row("m1"), discard = true)
        outbox.stop()
        // The app died meanwhile: what the person meant was saved.
        server.down = false
        outbox().start("account")
        until("is answered") { rows().isEmpty() }
        assertTrue("CANCEL m1" in server.asked)
        assertEquals("typed", draft())
        assertTrue(server.records.isEmpty())
    }

    @Test
    fun `a message that started before it was taken back stands`() = runBlocking {
        server.script += "drop"
        server.down = true
        val outbox = outbox()
        outbox.send(key, row("m1"))
        until("is asking") { server.asked.isNotEmpty() }
        server.down = false
        until("landed unanswered") { server.accepted.isNotEmpty() }
        server.states["m1"] = "started"
        outbox.cancel(key, row("m1"))
        until("says it was already sent") { rows().singleOrNull()?.refusal?.reason == OutboxRow.SENT }
        assertEquals("", draft())
        assertEquals(listOf("m1"), server.records)
        assertEquals("CANCEL m1", server.asked.last())
    }

    @Test
    fun `after a start what was saved goes again, and the server answers what it already has`() = runBlocking {
        store.remember(key)
        store.update(key) { it.copy(outbox = listOf(row("m1"), row("m2"))) }
        server.states["m1"] = "delivered"
        server.accepted += "m1"
        outbox().start("account")
        until("both are settled") { rows().isEmpty() }
        assertEquals(listOf("POST m1", "POST m2"), server.asked.toList())
        assertEquals(listOf("m1", "m2"), server.records)
    }

    @Test
    fun `another account's rows are not this one's to send`() = runBlocking {
        store.remember(key)
        store.update(key) { it.copy(outbox = listOf(row("m1"))) }
        outbox().start("somebody-else|")
        delay(50)
        assertTrue(server.asked.isEmpty())
    }

    @Test
    fun `a message the server has is taken back through the outbox, saved first`() = runBlocking {
        val outbox = outbox()
        // Waiting on the server: cancelled there, its text is a draft again.
        server.states["m1"] = "held"
        server.accepted += "m1"
        server.script += listOf("lose", "drop")
        server.down = true
        val file = obj("path" to "/home/zuse/uploads/shot.png".json(), "name" to "shot.png".json())
        outbox.cancel(key, record("m1", listOf(file)))
        assertEquals(listOf(true), rows().map { it.cancelling }, "saved before the server answers")
        server.down = false
        until("is given back") { rows().isEmpty() }
        assertEquals("Text of m1", draft())
        assertEquals(listOf<JsonElement>(file), store.read(key).attachments, "its files come back with its text")
        assertTrue(server.asked.none { it.startsWith("POST") })
        // Removed, not taken back to edit: cancelled, it is gone and the composer is left alone.
        server.states["m0"] = "held"
        server.down = true
        outbox.cancel(key, record("m0"), discard = true)
        assertEquals(listOf(true), rows().map { it.discard }, "which of the two is saved before the server answers")
        server.down = false
        until("is removed") { rows().isEmpty() }
        assertEquals("cancelled", server.states["m0"])
        assertEquals("Text of m1", draft())
        // Started by then: it stands, nothing comes back, and the row says it was already sent.
        server.states["m2"] = "started"
        outbox.cancel(key, record("m2"))
        until("says so") { rows().singleOrNull()?.refusal?.reason == OutboxRow.SENT }
        outbox.dismiss(key, "m2")
        assertEquals("Text of m1", draft())
        // Refused: what the server has stands, and nothing is sent in its place.
        server.script += "refuse:message-changed"
        outbox.cancel(key, record("m3"))
        until("is refused") { rows().isEmpty() }
        assertEquals("Text of m1", draft())
        assertTrue(server.asked.none { it.startsWith("POST") })
    }

    @Test
    fun `a reply that takes too long is not waited for, and each attempt is logged by reference`() = runBlocking {
        val said = CopyOnWriteArrayList<String>()
        val calls = java.util.concurrent.atomic.AtomicInteger()
        val outbox =
            MessageOutbox(
                store,
                { _, method, path, body ->
                    val answer = server.answer(method, path, body)
                    // The first reply never comes.
                    if (calls.incrementAndGet() == 1) awaitCancellation()
                    answer
                },
                log = { said += it },
            )
        outbox.attemptMs = 50
        outbox.backoffMs = listOf(1, 2)
        val sent = row("m1")
        outbox.send(key, sent)
        until("is answered") { rows().isEmpty() }
        assertEquals(listOf(sent.body, sent.body), server.bodies.toList())
        assertEquals(listOf("m1"), server.accepted.toList())
        val reference = CloudMessages.reference("m1")
        assertEquals(
            listOf("event=submit_sent message_id=m1 ref=$reference attempt=1", "event=submit_sent message_id=m1 ref=$reference attempt=2"),
            said.filter { it.startsWith("event=submit_sent") },
        )
    }

    @Test
    fun `a tap that comes just after the answer is still asked of the server, whose answer decides`() = runBlocking {
        val outbox = outbox()
        // Edit: cancelled, it is a draft again.
        outbox.send(key, row("m1"))
        until("is answered") { rows().isEmpty() }
        outbox.cancel(key, row("m1"))
        until("is given back") { rows().isEmpty() && draft() == "Text of m1" }
        assertEquals("cancelled", server.states["m1"])
        assertEquals(listOf("POST m1", "CANCEL m1"), server.asked.toList(), "never sent again")
        // Remove: cancelled, it is gone, and the composer is left alone.
        outbox.send(key, row("m2"), alongside = { it })
        until("is answered") { rows().isEmpty() }
        outbox.cancel(key, row("m2"), discard = true)
        until("is cancelled") { server.states["m2"] == "cancelled" && rows().isEmpty() }
        assertEquals("Text of m1", draft())
        // Started by then: it stands, and the row stays to say it was already sent.
        outbox.send(key, row("m3"), alongside = { it })
        until("is answered") { rows().isEmpty() }
        server.states["m3"] = "started"
        outbox.cancel(key, row("m3"))
        until("says so") { rows().singleOrNull()?.refusal?.reason == OutboxRow.SENT }
        assertEquals("Text of m1", draft())
        assertEquals(false, rows().single().cancelling)
        outbox.dismiss(key, "m3")
        assertTrue(rows().isEmpty())
    }

    @Test
    fun `a file the server no longer has does not come back with the draft`() = runBlocking {
        fun asset(id: String) = obj("asset" to obj("assetId" to id.json()), "name" to "$id.png".json())
        val here = obj("path" to "/home/zuse/uploads/shot.png".json(), "name" to "shot.png".json())
        server.script += "refuse:file-missing/asset-1"
        outbox().send(key, row("m1", files = listOf(asset("asset-1"), asset("asset-2"), here)))
        until("is refused") { rows().singleOrNull()?.refusal != null }
        assertEquals("Text of m1", draft())
        // Gone for good: sending it again would only be refused again.
        assertEquals(listOf<JsonElement>(asset("asset-2"), here), store.read(key).attachments)
    }

    @Test
    fun `a request cancelled under the outbox is one without an answer, not the end of sending`() = runBlocking {
        val calls = java.util.concurrent.atomic.AtomicInteger()
        val outbox =
            MessageOutbox(
                store,
                { _, method, path, body ->
                    if (calls.incrementAndGet() == 1) throw CancellationException("the sign-in it waited for was cancelled")
                    server.answer(method, path, body)
                },
                pause = { delay(1) },
            )
        outbox.send(key, row("m1"))
        until("is answered") { rows().isEmpty() }
        // And a stop followed by a start leaves one lane, not two.
        server.down = true
        outbox.send(key, row("m2"))
        until("is asking") { server.asked.size > 2 }
        outbox.stop()
        outbox.start("account")
        server.down = false
        until("is answered") { rows().isEmpty() }
        assertEquals(listOf("m1", "m2"), server.accepted.toList())
    }

    /**
     * An app that can die. Dead is dead: from that instant it asks the server nothing and writes
     * nothing, as a dead process doesn't. Stopping an outbox is not that: a send that was already
     * on its way still goes out. (Seen as a message accepted where a refusal was scripted: the
     * request of an app only stopped took the scripted answer meant for the app started after it.)
     */
    private inner class App(private val before: (App.(String, String, String?) -> Unit)? = null) {
        val dead = java.util.concurrent.atomic.AtomicBoolean()
        val outbox =
            MessageOutbox(
                store.of(dead::get),
                { _, method, path, body ->
                    synchronized(dead) {
                        if (dead.get()) throw CancellationException("killed")
                        before?.invoke(this, method, path, body)
                        server.answer(method, path, body)
                    }
                },
                pause = { delay(1) },
            )

        /** Only from inside a request: it dies there, and the request has no answer. */
        fun dieHere(): Nothing {
            dead.set(true)
            outbox.stop()
            throw CancellationException("killed")
        }

        fun kill() {
            synchronized(dead) { dead.set(true) }
            outbox.stop()
        }
    }

    /** Runs [act] with the app killed at request [at]: before it left (`false`) or after it arrived. */
    private suspend fun killedAt(at: Int, arrived: Boolean, act: suspend (MessageOutbox) -> Unit): Boolean {
        val count = java.util.concurrent.atomic.AtomicInteger()
        val first =
            App { method, path, body ->
                if (count.incrementAndGet() == at) {
                    if (arrived) server.answer(method, path, body)
                    dieHere()
                }
            }
        try {
            act(first.outbox)
        } catch (killed: CancellationException) {
            // It died under the person's hands.
            if (!first.dead.get()) throw killed
        }
        withTimeoutOrNull(2_000) { while (!first.dead.get() && store.read(key).outbox.any { it.refusal == null }) delay(2) }
        val inTime = first.dead.get()
        first.kill()
        return inTime
    }

    @Test
    fun `killed at any step and started again, a message is one record or one draft`() = runBlocking {
        for (arrived in listOf(false, true)) for (at in 1..4) {
            server.asked.clear(); server.bodies.clear(); server.accepted.clear(); server.states.clear(); server.script.clear()
            store.update(key) { SessionMetadata() }
            server.script += listOf("503", "lose")
            killedAt(at, arrived) { it.send(key, row("m1")) }
            val again = App()
            again.outbox.start("account")
            until("is settled at=$at arrived=$arrived") { rows().isEmpty() }
            assertEquals(listOf("m1"), server.accepted.toList(), "at=$at arrived=$arrived")
            assertEquals(1, server.bodies.toSet().size)
            assertEquals("", draft())
            again.kill()
        }
    }

    @Test
    fun `killed around a refusal or a cancel, the draft comes back exactly once`() = runBlocking {
        for (arrived in listOf(false, true)) for (at in 1..3) {
            server.asked.clear(); server.accepted.clear(); server.states.clear(); server.script.clear()
            store.update(key) { SessionMetadata() }
            server.script += listOf("503", "refuse:not-allowed", "refuse:not-allowed")
            killedAt(at, arrived) { it.send(key, row("m1")) }
            var again = App()
            again.outbox.start("account")
            until("is refused at=$at") { rows().any { it.refusal != null } }
            again.kill()
            assertEquals("Text of m1", draft(), "at=$at arrived=$arrived asked=${server.asked} script=${server.script}")
            assertTrue(server.records.isEmpty())

            server.asked.clear(); server.script.clear()
            store.update(key) { SessionMetadata() }
            server.script += listOf("drop")
            var tapped = false
            killedAt(at + 1, arrived) {
                it.send(key, row("m2"))
                it.cancel(key, row("m2"))
                tapped = true
            }
            again = App()
            // Dead before the tap was saved: the person taps in the app that came back.
            if (!tapped) again.outbox.cancel(key, row("m2"))
            again.outbox.start("account")
            until("is cancelled at=$at") { rows().isEmpty() }
            again.kill()
            assertEquals("Text of m2", draft(), "at=$at arrived=$arrived")
            assertTrue(server.records.isEmpty(), "asked=${server.asked}")
        }
    }
}
