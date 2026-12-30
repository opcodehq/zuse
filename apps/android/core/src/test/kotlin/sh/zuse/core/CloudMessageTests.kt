package sh.zuse.core

import kotlin.test.*
import kotlinx.serialization.json.*

/** The wire shapes of the three message routes (crates/protocol/src/messages.rs), all of which CloudMessages owns. */
class CloudMessageTests {
    private fun json(text: String) = WireJson.parseToJsonElement(text)

    private fun record(vararg fields: Pair<String, JsonElement?>): MessageRecord =
        assertNotNull(
            MessageRecord.parse(
                JsonObject(obj("messageId" to "m".json(), "sessionId" to "s".json(), "input" to obj("text" to "Hi".json())) + obj(*fields))
            )
        )

    private fun held(reason: String) = record("state" to "held".json(), "heldReason" to reason.json())

    /** The contract's own examples: crates/protocol/fixtures/messages. */
    private fun fixture(name: String): Map<String, JsonElement> {
        val directory = java.io.File("../../../crates/protocol/fixtures/messages")
        return json(directory.resolve("$name.json").readText()).jsonObject.filterKeys { it != "_about" }
    }

    private val settings =
        obj(
            "harness" to "codex".json(),
            "model" to "gpt-6.3-astra".json(),
            "reasoning" to "high".json(),
            "sandbox" to "workspace-write".json(),
            "plan" to true.json(),
            // Not a setting: never sent.
            "title" to "x".json(),
        )

    @Test
    fun `every request is the contract's own example of it`() {
        val requests = fixture("requests")
        fun body(name: String) = requests.getValue(name).field("body")
        fun path(name: String) = requests.getValue(name).text("path")
        val content = CloudMessages.content("Fix the build")
        for ((name, intent) in mapOf("submit-run" to CloudMessages.Intent.Run, "submit-queue" to CloudMessages.Intent.Queue, "submit-join-turn" to CloudMessages.Intent.JoinTurn)) {
            assertEquals(body(name), json(CloudMessages.submit("message-1", content, settings, intent)), name)
            assertEquals(path(name), CloudMessages.path("ws-1", "session-1"), name)
        }
        assertEquals(body("submit-on-conversation-settings"), json(CloudMessages.submit("message-1", content, null, CloudMessages.Intent.Run)))
        // A phone's files are on the computer already: it names their paths and uploads nothing to the server.
        val files = body("submit-with-files")
        val paths = files.field("content").array("computerFiles").map { it.jsonPrimitive.content }
        val ours = json(CloudMessages.submit("message-1", CloudMessages.content("Look at this", paths), settings, CloudMessages.Intent.Run))
        assertEquals(JsonObject(files.jsonObject + ("content" to JsonObject(files.field("content").jsonObject + ("attachments" to JsonArray(emptyList()))))), ours)
        assertEquals("Please review the attached files.", CloudMessages.content("", paths).text("text"))

        val edited = CloudMessages.Verb.Edit(CloudMessages.content("Fix the build and the tests"))
        val acts =
            mapOf(
                "act-cancel" to CloudMessages.Verb.Cancel,
                "act-retry" to CloudMessages.Verb.Retry,
                "act-dismiss" to CloudMessages.Verb.Dismiss,
                "act-edit" to edited,
                "act-move" to CloudMessages.Verb.Move(0),
                "act-send-now" to CloudMessages.Verb.SendNow,
                "act-join-turn" to CloudMessages.Verb.JoinTurn,
            )
        assertEquals(requests.keys.filter { it.startsWith("act-") }.toSet(), acts.keys)
        for ((name, verb) in acts) {
            // Only an edit and a move name the revision they saw.
            assertEquals(body(name), json(CloudMessages.act(verb, 3)), name)
            assertEquals(path(name), CloudMessages.actPath("ws-1", "session-1", "message-1"), name)
        }

        assertEquals(path("read-first"), CloudMessages.readPath("ws-1", "session-1"))
        assertEquals(path("read-since"), CloudMessages.readPath("ws-1", "session-1", 41))
        assertEquals(path("read-ids")!!.substringBefore("&limit"), CloudMessages.readPath("ws-1", "session-1", ids = listOf("message-1", "message-2")))
        assertEquals("/v1/cloud/workspaces/w%201/conversations/s/messages/m%2F1/act", CloudMessages.actPath("w 1", "s", "m/1"))
    }

    @Test
    fun `only a receipt or a refusal is an answer`() {
        val replies = fixture("replies")
        assertTrue(replies.values.map { it.text("answer") }.toSet().containsAll(listOf("receipt", "refused", "none")))
        for ((name, reply) in replies) {
            val status = reply.long("status")!!.toInt()
            val body = when (val sent = reply.field("body")) { JsonNull -> ""; is JsonPrimitive -> sent.content; else -> sent.toString() }
            val receipt = CloudMessages.receipt(status, body)
            val refusal = CloudMessages.refusal(status, body)
            when (reply.text("answer")) {
                "receipt" -> {
                    assertNull(refusal, name)
                    assertEquals(reply.field("body").text("messageId"), assertNotNull(receipt, name).messageId)
                    assertEquals(reply.field("body").long("revision"), receipt.revision, name)
                    assertEquals(reply.field("body").long("attempt"), receipt.attempt, name)
                    assertEquals(reply.field("body").text("heldReason"), receipt.heldReason, name)
                    val state = reply.field("body").text("state")
                    assertEquals(if (name == "from-a-newer-server") "" else state, receipt.state.raw, name)
                }
                "refused" -> {
                    assertNull(receipt, name)
                    assertEquals(reply.field("body").text("reason"), assertNotNull(refusal, name).reason)
                }
                // Everything else is no answer: the same bytes go again.
                else -> assertTrue(receipt == null && refusal == null, name)
            }
        }
        // A receipt says all four of these, or it is none.
        for (body in listOf("""{"state":"accepted","attempt":1,"revision":1}""", """{"messageId":"m","attempt":1,"revision":1}""", """{"messageId":"m","state":"accepted","revision":1}""", """{"messageId":"m","state":"accepted","attempt":1}"""))
            assertNull(CloudMessages.receipt(200, body), body)
        for (body in listOf("""{"reason":"invalid"}""", """{"code":"x"}""")) assertNull(CloudMessages.refusal(402, body), body)
        assertNull(CloudMessages.refusal(200, """{"reason":"invalid","code":"x"}"""))
    }

    @Test
    fun `every refusal is final and says why`() {
        val words = HashSet<String>()
        for ((name, refused) in fixture("refusals")) {
            val refusal = assertNotNull(CloudMessages.refusal(refused.long("status")!!.toInt(), refused.field("body").toString()), name)
            assertEquals(refused.field("body").text("code"), refusal.code, name)
            words += refusal.words
        }
        // Each reason has its own sentence; one this app doesn't know has the general one.
        // (A key may name its case after a `/`: the reason is the part before it.)
        assertEquals(fixture("refusals").keys.map { it.substringBefore('/') }.toSet().size, words.size)
        // Where the code says more than the reason, the person reads the code's sentence.
        val old = fixture("refusals").getValue("conversation-unavailable/too-old-to-bring-back").field("body")
        assertTrue(
            OutboxRow("m", "w", "s", "{}", "Hi", refusal = OutboxRow.Refusal(old.text("reason")!!, old.text("code")!!)).detail
                .startsWith("This computer is too old to bring back. Create a new computer to continue. (cloud_computer_recreate_required)")
        )
        assertTrue("The cloud refused this message" in words)
    }

    @Test
    fun `every read of the records is taken in as the contract writes it`() {
        var known = CloudConversation()
        for ((name, sent) in fixture("records")) {
            val page = CloudRecords.parse(sent)
            assertEquals(sent.long("revision"), page.revision, name)
            assertEquals(sent.flag("more"), page.more, name)
            assertEquals(sent.field("settings").long("revision"), page.settings?.revision, name)
            // The account the server lists beside the settings is one of them here.
            val account = sent.field("settings").text("account")
            val settings = sent.field("settings").field("settings").takeIf { it != JsonNull }
            assertEquals(settings?.let { kept -> account?.let(kept::settingAccount) ?: kept }, page.settings?.settings, name)
            assertEquals(sent.array("records").size, page.records.size, name)
            for ((wire, record) in sent.array("records").zip(page.records)) {
                assertEquals(wire.text("messageId"), record.messageId, name)
                assertEquals(wire.text("state"), record.state.raw, name)
                assertEquals(wire.text("heldReason"), record.heldReason, name)
                assertEquals(wire.text("outcomeCode"), record.outcomeCode, name)
                assertEquals(wire.long("position"), record.position, name)
                assertEquals(wire.long("revision"), record.revision, name)
                assertEquals(wire.field("input").text("text"), record.text, name)
                assertEquals(wire.flag("noticeOpen") to wire.flag("canRetry"), record.noticeOpen to record.canRetry, name)
            }
            if (name == "first" || name == "since") known = known.merged(page)
        }
        // What the first read and the one since it leave to show: nothing finished or cancelled that nobody has to deal with.
        assertEquals(46L, known.revision)
        assertEquals(listOf("access"), known.settings?.fixed)
        assertTrue(known.records.none { !it.noticeOpen && it.state in listOf(MessageRecord.State.Finished, MessageRecord.State.Cancelled) })
        assertEquals(listOf("interrupted"), known.notices.map { it.messageId })
    }

    /** The codes and references every part of Zuse shares: crates/message-trace/fixtures. */
    private fun trace(name: String) =
        json(java.io.File("../../../crates/message-trace/fixtures").resolve("$name.json").readText()).jsonArray

    @Test
    fun `a message's reference is the one every log names it by`() {
        val references = trace("references")
        assertTrue(references.size >= 7)
        for (vector in references) assertEquals(vector.text("ref"), CloudMessages.reference(vector.text("messageId")!!), vector.toString())
    }

    @Test
    fun `every code reads as the shared table says, with its code and reference`() {
        assertEquals(trace("codes").associate { it.text("code")!! to it.text("text")!! }, MessageCodes.texts)
        assertEquals(trace("codes").filter { it.text("class") == "waiting" }.map { it.text("code")!! }.toSet(), MessageCodes.waiting)
        val reference = CloudMessages.reference("m-1")
        val refused = OutboxRow("m-1", "w", "s", "{}", "Hi", refusal = OutboxRow.Refusal("file-missing", "cloud_asset_not_found"))
        assertEquals("An attached file is no longer available. Attach it again. (file-missing) Reference: $reference", refused.detail)
        // A reason nobody worded yet keeps the server's own code.
        assertEquals("Something went wrong (cloud_new_code) Reference: $reference", refused.copy(refusal = OutboxRow.Refusal("moon-phase", "cloud_new_code")).detail)
        assertEquals("The server has not answered yet. Still sending. (no-answer) Reference: $reference", refused.copy(refusal = null).detail)
        // Text that is not a code is never shown as one.
        assertEquals("Something went wrong. Reference: $reference", MessageCodes.text("connection refused: http://10.0.0.1/?token=abc", "m-1"))
        val interrupted = assertNotNull(MessageRecord.parse(json("""{"messageId":"m-1","state":"interrupted","outcomeCode":"runtime_lost"}""")))
        assertEquals("The computer was lost while working on this. (runtime_lost) Reference: $reference", interrupted.detail)
        assertEquals("A plan or more credits are needed to run this. (plan-or-credits-needed) Reference: $reference", held("plan-or-credits-needed").copy(messageId = "m-1").detail)
    }

    @Test
    fun `unknown strings and missing fields never crash`() {
        val receipt = assertNotNull(CloudMessages.receipt(200, """{"messageId":"m","state":"teleporting","heldReason":"solar-flare","mood":"calm","attempt":2,"revision":9}"""))
        assertEquals(MessageRecord.State.Other, receipt.state)
        assertEquals("The cloud refused this message", assertNotNull(CloudMessages.refusal(418, """{"reason":"mercury-retrograde","code":"x"}""")).words)
        val bare = assertNotNull(MessageRecord.parse(json("""{"messageId":"m"}""")))
        assertEquals(MessageRecord.State.Other, bare.state)
        assertFalse(bare.onItsWay)
        assertEquals("", bare.text)
        assertNull(MessageRecord.parse(json("""{"state":"accepted"}""")))
        // A held reason or an origin nobody here knows is a record like any other.
        assertTrue(held("solar-flare").onItsWay)
        assertEquals("moon-base", record("origin" to "moon-base".json()).origin)
        val empty = CloudRecords.parse(json("{}"))
        assertTrue(empty.records.isEmpty() && !empty.more)
        assertNull(empty.revision)
        assertNull(empty.settings)
        val odd = CloudRecords.parse(json("""{"records":[{"messageId":"a","state":"new-state"},{"nothing":1},7],"revision":2,"more":true,"settings":{"fixed":["access"]}}"""))
        assertEquals(listOf("a"), odd.records.map { it.messageId })
        assertNull(odd.settings)
        assertEquals("Not sent · The cloud refused this message", OutboxRow("m", "w", "s", "{}", "Hi", refusal = OutboxRow.Refusal("new-reason", "c")).notSent)
    }

    @Test
    fun `what a message waits for decides where it shows`() {
        // Where the server placed it, never what holds it: about to run shows as on its way, queued doesn't.
        assertTrue(held("computer-asleep").onItsWay && held("turn-running").onItsWay)
        assertFalse(record("state" to "held".json(), "heldReason" to "computer-asleep".json(), "intent" to "queue".json()).onItsWay)
        assertNotNull(held("plan-or-credits-needed").personNotice)
        assertNotNull(held("solar-flare").personNotice)
        assertNull(held("turn-running").personNotice)
        assertNull(held("being-edited").personNotice ?: held("paused-by-person").personNotice)
        assertTrue(record("state" to "accepted".json()).onItsWay)
        assertFalse(record("state" to "finished".json()).onItsWay)
    }

    private fun page(text: String) = CloudRecords.parse(json(text))

    @Test
    fun `a record keeps its files as a draft of it is sent with them again`() {
        val wire = fixture("records").values.flatMap { it.array("records") }.first { it.text("messageId") == "removed" }
        val asset = wire.field("input").array("attachments").single()
        val record = MessageRecord.parse(wire)!!
        assertEquals(listOf<JsonElement>(obj("asset" to asset, "name" to "shot.png".json())), record.attachments)
        // Sent again, the server's file is named as the server gave it, and nothing is uploaded.
        assertEquals(listOf(asset), CloudMessages.content("Again", assets = listOf(asset)).array("attachments"))
        val own =
            MessageRecord.parse(
                WireJson.parseToJsonElement("""{"messageId":"m","state":"held","heldReason":"turn-running","input":{"text":"Look","computerFiles":["/home/zuse/uploads/a b.png"]}}""")
            )!!
        assertEquals(listOf<JsonElement>(obj("path" to "/home/zuse/uploads/a b.png".json(), "name" to "a b.png".json())), own.attachments)
        assertEquals(own.attachments, CloudConversation().merged(CloudRecords.parse(WireJson.parseToJsonElement("""{"records":[{"messageId":"m","state":"held","heldReason":"turn-running","intent":"queue","input":{"text":"Look","computerFiles":["/home/zuse/uploads/a b.png"]}}],"revision":1,"more":false}"""))).queue.rows.single().attachments)
    }

    @Test
    fun `the queue is what the server placed in it, and paused when the server says so`() {
        for ((name, sent) in fixture("records")) {
            val known = CloudConversation().merged(CloudRecords.parse(sent))
            val placed = sent.array("records").filter { it.text("state") == "held" && it.text("intent") == "queue" }
            assertEquals(placed.map { it.text("messageId") }.toSet(), known.queue.rows.map { it.messageId }.toSet(), name)
            assertEquals("paused" in sent.jsonObject, known.queue.paused, name)
            for ((wire, record) in sent.array("records").zip(CloudRecords.parse(sent).records)) assertEquals(wire.text("origin"), record.origin, name)
        }
        // Waiting for its computer, or about to run: no row, whatever holds it. Placed in the queue: a row, whatever holds it.
        fun rows(record: String, more: String = "") = CloudConversation().merged(page("""{"records":[$record],"revision":1$more}""")).queue
        assertTrue(rows("""{"messageId":"m","state":"held","heldReason":"turn-running","intent":"run"}""").rows.isEmpty())
        assertTrue(rows("""{"messageId":"m","state":"held","heldReason":"computer-asleep","intent":"run"}""").rows.isEmpty())
        assertEquals(1, rows("""{"messageId":"m","state":"held","heldReason":"computer-asleep","intent":"queue"}""").rows.size)
        assertTrue(rows("""{"messageId":"m","state":"started","intent":"queue"}""").rows.isEmpty())
        // A released app rewriting it holds nobody here back: it is acted on like any other.
        val rewritten = rows("""{"messageId":"m","state":"held","heldReason":"being-edited","intent":"queue","origin":"moon-base"}""").rows.single()
        assertEquals(false, rewritten.editing)
        // A held reason alone never pauses the queue; the reply's own word does, also with nothing waiting.
        assertEquals(false, rows("""{"messageId":"m","state":"held","heldReason":"paused-by-person","intent":"queue"}""").paused)
        assertEquals(true, rows("", ""","paused":{}""").paused)
        // Each read says it anew.
        assertEquals(false, CloudConversation().merged(page("""{"records":[],"revision":1,"paused":{}}""")).merged(page("""{"records":[],"revision":2}""")).queue.paused)
    }

    @Test
    fun `a refusal for missing files names them`() {
        val body = fixture("refusals").values.first { it.field("body").array("missing").isNotEmpty() }
        val refusal = assertNotNull(CloudMessages.refusal(body.long("status")!!.toInt(), body.field("body").toString()))
        assertEquals(listOf("asset-1"), refusal.missing)
        assertTrue(assertNotNull(CloudMessages.refusal(409, """{"reason":"invalid","code":"x"}""")).missing.isEmpty())
    }

    @Test
    fun `records come read by read, each changing only what it names`() {
        var known =
            CloudConversation()
                .merged(
                    page(
                        """{"records":[{"messageId":"a","state":"started","acceptedAt":1},{"messageId":"b","state":"held","heldReason":"turn-running","intent":"queue","queueId":"q-b","acceptedAt":2},{"messageId":"old","state":"finished"}],"revision":5,"more":false,"settings":{"settings":{"model":"opus"},"revision":41,"fixed":["access"]}}"""
                    )
                )
        assertEquals(listOf("a", "b"), known.records.map { it.messageId })
        assertEquals(listOf("q-b"), known.queue.rows.map { it.id })
        assertEquals(5L, known.revision)
        assertEquals(listOf("access"), known.settings?.fixed)
        known =
            known.merged(
                page(
                    """{"records":[{"messageId":"a","state":"interrupted","noticeOpen":true,"canRetry":true,"acceptedAt":1},{"messageId":"c","state":"accepted","acceptedAt":3}],"revision":9,"settings":{"settings":{"model":"haiku"},"revision":40}}"""
                )
            )
        assertEquals(listOf("a", "b", "c"), known.records.map { it.messageId })
        assertEquals(listOf("a"), known.notices.map { it.messageId })
        assertTrue(known.notices.single().canRetry)
        assertEquals(9L, known.revision)
        // An older view of the settings never replaces a newer one.
        assertEquals(41L, known.settings?.revision)
        known = known.merged(page("""{"records":[{"messageId":"b","state":"cancelled"},{"messageId":"a","state":"finished"}],"revision":12}"""))
        assertEquals(listOf("c"), known.records.map { it.messageId })
        assertTrue(known.queue.rows.isEmpty())
        // A read that says nothing changes nothing.
        assertEquals(known, known.merged(page("""{"records":[]}""")))
    }

    @Test
    fun `an unknown or oddly typed optional field never makes a message unreadable`() {
        val odd = listOf(JsonNull, true.json(), JsonPrimitive(7), "phase-of-the-moon".json(), JsonArray(listOf(JsonPrimitive(1))), obj("why" to "x".json()))
        val optional = listOf("sessionId", "heldReason", "outcomeCode", "noticeOpen", "canRetry", "position", "queueId", "acceptedAt", "input", "origin", "intent", "settingsKept", "new-field")
        for (field in optional) for (value in odd) {
            val sent = obj("messageId" to "m".json(), "state" to "delivered".json(), "attempt" to JsonPrimitive(1), "revision" to JsonPrimitive(1), field to value)
            val read = CloudConversation().merged(CloudRecords.parse(obj("records" to JsonArray(listOf(sent)), "revision" to JsonPrimitive(1))))
            assertEquals(MessageRecord.State.Delivered, read.records.singleOrNull()?.state, "$field $value")
            assertEquals(MessageRecord.State.Delivered, CloudMessages.receipt(200, sent.toString())?.state, "$field $value")
        }
    }

    @Test
    fun `a message that ran on the chat's own settings keeps saying so`() {
        // The contract's own examples say it, in the receipt and in the record.
        val replies = fixture("replies").values.filter { it.field("body").field("settingsKept") != JsonNull }
        assertEquals(listOf<String?>("model-not-offered"), replies.map { CloudMessages.receipt(200, it.field("body").toString())?.settingsKept })
        val contract = fixture("records").values.fold(CloudConversation()) { known, read -> known.merged(CloudRecords.parse(read)) }
        assertEquals(setOf("steered-keeping-the-settings"), contract.settingsKept)
        // Whatever the word, also once it finished; a finished message with nothing to say goes.
        for (word in listOf("model-not-offered", "phase-of-the-moon")) {
            val read = page("""{"records":[{"messageId":"a","state":"finished","revision":1},{"messageId":"b","state":"finished","revision":2,"settingsKept":"$word"}],"revision":2}""")
            val chat = CloudConversation().merged(read)
            assertEquals(setOf("b"), chat.settingsKept)
            assertEquals(listOf("b"), chat.records.map { it.messageId })
            assertFalse(chat.records.single().onItsWay)
        }
        assertEquals("That model isn't available. This message ran on the chat's current one.", MessageCodes.settingsKept)
    }

    @Test
    fun `what was picked for a message goes when the chat kept its own settings`() {
        val saved = json("""{"harness":"claude-code","model":"opus"}""")
        val sent = json("""{"harness":"claude-code","model":"gone"}""")
        val picked = CloudChatChoices().pick(CloudChatChoices.Field.Model, "gone", "s", "opus")
        assertEquals("gone", picked.applied(saved, "s").text("model"))
        assertEquals(picked, picked.drop("other", sent))
        assertEquals(saved, picked.drop("s", sent).applied(saved, "s"))
        // Another model picked since stays picked.
        val since = picked.pick(CloudChatChoices.Field.Model, "haiku", "s", "opus")
        assertEquals(since, since.drop("s", sent))
    }

    @Test
    fun `a message taken back stays off the screen whatever a late read says`() {
        val read = page("""{"records":[{"messageId":"a","state":"held","intent":"queue","revision":3},{"messageId":"b","state":"held","intent":"queue","revision":3}],"revision":3}""")
        val chat = CloudConversation().merged(read).takingBack("a")
        assertEquals(listOf("b"), chat.queue.rows.map { it.messageId })
        assertEquals(listOf("b"), chat.merged(read).records.map { it.messageId })
    }

    @Test
    fun `an answer is what was typed or the chosen options and never empty`() {
        // As every built-in agent question is sent: marked multiline, with options.
        val questions = listOf(json("""{"id":"q","question":"Which?","options":["Red","Blue"],"multiline":true}"""))
        fun labels(answer: String) =
            CanonicalWorkspace.answerCommand("r", questions, JsonArray(listOf(json(answer)))).array("answers").flatMap { it.array("labels") }.map { it.jsonPrimitive.content }
        assertEquals(listOf("Blue"), labels("""{"questionIndex":0,"selected":[1]}"""))
        assertEquals(listOf("Blue"), labels("""{"questionIndex":0,"selected":[1],"other":"  "}"""))
        assertEquals(listOf("Green"), labels("""{"questionIndex":0,"selected":[1],"other":" Green "}"""))
        assertEquals(listOf("Green"), labels("""{"questionIndex":0,"selected":[],"other":"Green"}"""))
        // A choose-all question takes the ticked options and what was typed as one more.
        val all = listOf(json("""{"id":"q","question":"Which?","options":["Red","Blue"],"multiSelect":true}"""))
        fun ticked(answer: String) =
            CanonicalWorkspace.answerCommand("r", all, JsonArray(listOf(json(answer)))).array("answers").flatMap { it.array("labels") }.map { it.jsonPrimitive.content }
        assertEquals(listOf("Red", "Blue", "Green"), ticked("""{"questionIndex":0,"selected":[0,1],"other":" Green "}"""))
        assertEquals(listOf("Green"), ticked("""{"questionIndex":0,"selected":[],"other":"Green"}"""))
        assertFailsWith<ClientException> { ticked("""{"questionIndex":0,"selected":[]}""") }
        assertFailsWith<ClientException> { labels("""{"questionIndex":0,"selected":[]}""") }
        assertFailsWith<ClientException> { labels("""{"questionIndex":0,"selected":[],"other":" "}""") }
        assertFailsWith<ClientException> { CanonicalWorkspace.answerCommand("r", questions, JsonArray(emptyList())) }
    }

    @Test
    fun `every message that never ran is kept and shown where it was sent`() {
        fun row(id: String, role: String, at: Long) =
            Message("$id:t0", "s", role, obj("_tag" to "text".json(), "text" to id.json(), "_entryId" to id.json(), "_createdAt" to JsonPrimitive(at)))
        val read =
            page(
                """{"records":[{"messageId":"c","state":"interrupted","outcomeCode":"runtime_lost","noticeOpen":true,"canRetry":true,"revision":3,"acceptedAt":60,"input":{"text":"C","computerFiles":["/home/zuse/uploads/1a2b3c4d-trace.log"]}},{"messageId":"a","state":"failed","revision":1,"acceptedAt":15,"input":{"text":"","attachments":[{"assetId":"x","originalName":"shot.png"}]}},{"messageId":"b","state":"failed","outcomeCode":"model_capacity","noticeOpen":true,"revision":2,"acceptedAt":50,"input":{"text":"B"}},{"messageId":"ran","state":"failed","noticeOpen":true,"startedAt":21,"revision":2,"acceptedAt":20,"input":{"text":"Ran"}}],"revision":4}"""
            )
        val chat = CloudConversation().merged(read)
        val transcript = listOf(row("one", "user", 10), row("answer", "assistant", 20), row("two", "user", 30), row("reply", "assistant", 40))
        val ended = chat.endedUnrun(transcript)
        assertEquals(listOf("a", "b", "c"), ended.map { it.messageId })
        assertEquals(listOf("trace.log"), ended.last().fileNames)
        // One is where it was sent, and never inside the turn that ran then; the others follow all.
        val (shown, after) = TranscriptTimeline.placing(ended.map { it.endedMessage() }, transcript)
        assertEquals(listOf("one", "answer", "shot.png", "two", "reply"), shown.map { it.text })
        assertEquals(listOf("B", "C"), after.map { it.text })
        assertEquals("The computer was lost while working on this. (runtime_lost) Reference: ${CloudMessages.reference("c")}", ended.last().detail)
        // Once: a transcript that has one shows it itself.
        assertEquals(listOf("a", "c"), chat.endedUnrun(transcript + row("b", "user", 50)).map { it.messageId })
        // Later reads keep them, also once dismissed.
        val later = chat.merged(page("""{"records":[{"messageId":"b","state":"failed","revision":5,"acceptedAt":50,"input":{"text":"B"}}],"revision":5}"""))
        assertEquals(listOf("a", "b", "c"), later.endedUnrun(transcript).map { it.messageId })
        assertEquals(listOf("ran", "c"), later.notices.map { it.messageId })
    }

    @Test
    fun `what an Intern delivers by itself is never the person's`() {
        // The table every app is held to; no text is read, so each says the header a report carries.
        val internal = listOf("report", "own-thread", "self-started")
        val others = listOf("app", "chat", "launch", "thread", "automation", "pull-request", "a-new-word", null)
        fun read(state: String, more: String) =
            page(
                (internal + others).mapIndexed { index, origin ->
                    val word = origin?.let { ""","origin":"$it"""" }.orEmpty()
                    """{"messageId":"$origin","state":"$state","intent":"queue","position":$index,"revision":1,"acceptedAt":${index + 1}$word$more,"input":{"text":"[Message from Zapper {}]\n\nDone"}}"""
                }.joinToString(",", """{"records":[""", """],"revision":1}""")
            )
        val waiting = CloudConversation().merged(read("held", ""","heldReason":"turn-running""""))
        assertEquals(others.map { "$it" }, waiting.queue.rows.map { it.messageId })
        for (state in listOf("failed", "interrupted")) {
            val ended = CloudConversation().merged(read(state, ""","noticeOpen":true,"canRetry":true"""))
            assertEquals(others.map { "$it" }, ended.endedUnrun(emptyList()).map { it.messageId })
            assertEquals(others.map { "$it" }, ended.notices.map { it.messageId })
        }
        // Held for a person, or on its way: why is said, and its words never are.
        val held = CloudConversation().merged(read("held", ""","heldReason":"plan-or-credits-needed""""))
        assertTrue(held.records.all { it.personNotice != null })
        assertEquals(others.map { "$it" }, held.records.filter { it.shownWords != null }.map { it.messageId })
    }

    @Test
    fun `a chat's models are listed as the desktop lists them`() {
        val cases = fixture("chat-models").filterKeys { !it.startsWith("_") }
        assertTrue(cases.size >= 7)
        for ((name, case) in cases) {
            val listed = case.field("answer").decode<CloudChatModels>().listed()
            val shown =
                listed.providers.map { agent ->
                    obj(
                        "id" to agent.id.json(),
                        "name" to agent.name.json(),
                        "defaultModel" to agent.defaultModel.json(),
                        "models" to JsonArray(agent.models.map { it.id.json() }),
                    )
                }
            assertEquals(case.field("shown"), JsonArray(shown), name)
        }
    }

    @Test
    fun `a header shows as its sender and words, in the cases every app is held to`() {
        val cases = fixture("sender-headers")
        assertTrue(cases.size >= 25)
        for ((name, case) in cases) {
            val shown = case.field("shown") as? JsonObject
            val sent = SentMessage.of(case.text("text")!!)
            assertEquals(shown?.text("name"), sent?.name, name)
            assertEquals(shown?.text("text"), sent?.text, name)
            assertEquals(shown?.text("report"), sent?.report, name)
            // The transcript's row is read the same way.
            val row = Message("m", "s", "user", obj("_tag" to "text".json(), "text" to case.field("text")))
            val user = TranscriptTimeline.userText(row)
            assertEquals(shown?.text("text") ?: case.text("text"), user.text, name)
            assertEquals(shown?.text("name"), user.sender, name)
            assertEquals(shown?.text("report"), user.report, name)
        }
    }

    @Test
    fun `what asked an Intern to speak first draws nothing`() {
        fun row(id: String) = Message("$id:t0", "s", "user", obj("_tag" to "text".json(), "text" to "Introduce yourself".json(), "_entryId" to id.json()))
        for (id in listOf("zapper-introduction-c", "intern-introduction-c")) assertTrue(TranscriptTimeline.isHiddenUserMessage(row(id)))
        assertFalse(TranscriptTimeline.isHiddenUserMessage(row("m-1")))
    }

    @Test
    fun `what the lead was told draws nothing, unlike what its owner wrote or it sent to a chat`() {
        fun row(vararg source: Pair<String, JsonElement>) =
            Message("m:t0", "s", "user", obj("_tag" to "text".json(), "text" to "2 chats stopped".json(), *source))
        fun from(id: String, typed: Boolean) =
            "_source" to obj("_tag" to "zapper".json(), "text" to "2 chats stopped".json(), "typed" to typed.json(), "sender" to obj("zapperId" to id.json()))
        assertTrue(TranscriptTimeline.isHiddenUserMessage(row(from("lead", typed = false))))
        assertFalse(TranscriptTimeline.isHiddenUserMessage(row(from("lead", typed = true))))
        assertFalse(TranscriptTimeline.isHiddenUserMessage(row(from("release", typed = false))))
        assertFalse(TranscriptTimeline.isHiddenUserMessage(row()))
    }

    @Test
    fun `a message says its files wherever it is`() {
        val files = listOf(obj("path" to "/u/trace.log".json(), "name" to "1a2b3c4d-trace.log".json()))
        for (state in listOf("accepted", "started", "interrupted")) {
            val sent = record("state" to state.json()).copy(attachments = files)
            assertEquals("Hi" to "trace.log", sent.shownWords to sent.filesNote)
            // With no words, its names are the bubble.
            val wordless = sent.copy(text = "Please review the attached files.")
            assertEquals("trace.log" to null, wordless.shownWords to wordless.filesNote)
        }
    }

    @Test
    fun `why a message ended is said once`() {
        fun ended(code: String?) = record("state" to "interrupted".json()).copy(outcomeCode = code)
        assertEquals("Model at capacity", ended("model_capacity").endText)
        assertEquals("The computer stopped while working on this.", ended("runtime-process-lost").endText)
        assertEquals("This message was interrupted", ended("solar_flare").endText)
        assertEquals("(solar_flare) Reference: ${CloudMessages.reference("m")}", MessageCodes.reference("solar_flare", "m"))
        assertEquals("Reference: ${CloudMessages.reference("m")}", MessageCodes.reference(null, "m"))
    }

    @Test
    fun `a message stopped before the agent read it says so and can be retried`() {
        val stopped =
            record("state" to "interrupted".json(), "outcomeCode" to "stopped".json(), "canRetry" to true.json(), "noticeOpen" to true.json())
        assertEquals("Message stopped\nIt was stopped before the agent read it. Retry to send it again.", stopped.endText)
        assertTrue(stopped.canRetry && stopped.noticeOpen)
    }
}
