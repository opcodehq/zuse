package sh.zuse.core

import java.time.Instant
import kotlin.test.*
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*

// A `WatchInterns` item exactly as the Rust engine serializes it: explicit nulls for plain `Option`
// fields, omitted `avatar`/`avatarImage`/`queuePosition`/`owner`/`parent`/`replyTo`.
class InternTests {
    private val snapshotJson =
        """
        [{
          "id": "release", "revision": 12, "activityRevision": 4,
          "config": {
            "name": "Release lead", "purpose": "Ship the 2.4 release and keep main green.",
            "homeDeviceId": "mac-studio",
            "repositories": [{"deviceId": "mac-studio", "spaceId": "space-zuse"}],
            "coordinatorModel": {"harness": "claude-code", "model": null},
            "workerDeviceId": "mac-studio", "maxConcurrentWorkers": 2, "maxFollowups": 3,
            "avatar": {"mascot": "hex", "color": "pink"}
          },
          "status": "active", "coordinatorChatId": "intern-release-7",
          "previousCoordinatorChats": ["intern-release-0"],
          "workers": [
            {"chatId": "intern-worker-a1", "deviceId": "mac-studio", "spaceId": "space-zuse",
             "objective": "Fix flaky sync test", "followups": 1},
            {"chatId": "intern-worker-b2", "deviceId": "mac-studio", "spaceId": "space-zuse",
             "objective": "Draft release notes", "followups": 0, "queuePosition": 1}
          ],
          "decisions": [
            {"id": "d1", "workerChatId": null, "question": "Cut the release today?", "answer": null},
            {"id": "d2", "workerChatId": "intern-worker-a1", "question": "Skip the slow suite?", "answer": "No"}
          ],
          "issues": [{
            "id": "issue-1", "number": 3,
            "details": {
              "title": "Sync test flakes on CI", "description": "Fails 1 in 5 runs.",
              "status": "needsYou", "priority": "urgent", "assigned": false, "dueDate": "2026-12-01",
              "labels": ["ci"], "relations": [], "owner": {"type": "user"},
              "doneCriteria": "Ten green runs in a row.", "outOfScope": ""
            },
            "createdAt": 1764100000000, "updatedAt": 1764103600000,
            "threads": ["intern-worker-a1"],
            "pullRequests": [{"url": "https://github.com/acme/zuse/pull/41", "title": "Retry sync"}],
            "activity": [
              {"actor": null, "id": "act-1", "createdAt": 1764100000000, "kind": "created", "text": "Created the issue"},
              {"actor": "intern-release-7", "id": "act-2", "createdAt": 1764103600000,
               "kind": "question", "text": "Quarantine the test or keep fixing?"}
            ]
          }]
        }, {
          "id": "legacy", "revision": 1,
          "config": {
            "name": "Older", "purpose": "", "homeDeviceId": "d", "repositories": [],
            "coordinatorModel": {"harness": "codex", "model": "gpt"}, "workerDeviceId": "d",
            "maxConcurrentWorkers": 1, "maxFollowups": 0
          },
          "status": "paused", "coordinatorChatId": "zot-legacy-0",
          "previousCoordinatorChats": [], "workers": [], "decisions": []
        }, {
          "id": "broken", "revision": "not a number"
        }]
        """

    private fun snapshot() = Intern.snapshot(Json.parseToJsonElement(snapshotJson))

    @Test
    fun snapshotDecodesEveryReadableInternAndSkipsTheRest() {
        val interns = snapshot()
        assertEquals(listOf("release", "legacy"), interns.map { it.id })
        val release = interns[0]
        assertEquals(12, release.revision)
        assertEquals(4, release.activityRevision)
        assertNull(release.config.coordinatorModel.model)
        assertEquals(InternAvatar("hex", "pink"), release.avatar)
        assertEquals(listOf(false, true), release.workers.map { it.queued })
        val issue = release.issues.single()
        assertEquals("ZAP-3", issue.code)
        assertEquals(InternIssueStatus.NeedsYou, issue.details.status)
        assertEquals(InternIssuePriority.Urgent, issue.details.priority)
        assertEquals(InternIssueOwner.User, issue.details.owner)
        assertNull(issue.activity[0].actor)
        val legacy = interns[1]
        assertEquals(0, legacy.activityRevision)
        assertTrue(legacy.issues.isEmpty())
        assertEquals(InternStatus.Paused, legacy.status)
    }

    @Test
    fun issueDetailsFillRustDefaultsAndTolerateNewValues() {
        val details =
            InternIssueDetails.from(
                Json.parseToJsonElement(
                    """{"title":"T","description":"","status":"someday","priority":"critical","dueDate":null,"owner":{"type":"thread","chatId":"intern-worker-x"}}"""
                )
            )!!
        assertEquals(InternIssueStatus.Backlog, details.status)
        assertEquals(InternIssuePriority.Normal, details.priority)
        assertTrue(details.labels.isEmpty() && details.relations.isEmpty() && details.doneCriteria.isEmpty())
        assertEquals(InternIssueOwner.Thread("intern-worker-x"), details.owner)
        val legacy =
            InternIssueDetails.from(
                Json.parseToJsonElement("""{"title":"T","description":"","assigned":true,"dueDate":null}""")
            )!!
        assertNull(legacy.owner)
        assertEquals(InternIssueOwner.Intern, legacy.currentOwner)
    }

    @Test
    fun commandEnvelopesMatchTheRustCommandShape() {
        val decision = InternDecision("d1", question = "Cut the release today?", answer = "Yes")
        val payload = InternCommand("release", 12, InternAction.Decide(decision), "cmd-1").payload
        assertEquals("cmd-1", payload.text("commandId"))
        // Sent under the pre-rename field so engines from before the rename read it too.
        assertEquals("release", payload.text("zapperId"))
        assertNull(payload["internId"])
        assertEquals(12L, payload.long("expectedRevision"))
        assertEquals("decide", payload.field("action").text("type"))
        assertEquals("Yes", payload.field("action").field("decision").text("answer"))
        assertFalse("workerChatId" in payload.field("action").field("decision") as JsonObject)

        assertEquals(
            obj("type" to "setStatus".json(), "status" to "paused".json()),
            InternAction.SetStatus(InternStatus.Paused).json,
        )
        assertEquals(
            setOf("type", "issueId", "text"),
            InternAction.CommentIssue("i", "Keep fixing", null).json.keys,
        )
        assertEquals(obj("type" to "freshConversation".json()), InternAction.FreshConversation.json)
        assertEquals(2L, InternAction.WriteFile("NOTES.md", "x", 2).json.long("expectedVersion"))
        assertFalse("expectedRevision" in InternCommand("z", null, InternAction.Delete).payload)
        assertEquals(36, InternCommand("z", 1, InternAction.Delete).commandId.length)
    }

    // As `lead::Lead` in crates/protocol serializes it: no `images` without pictures, no `reply` on a
    // picture that isn't a version to choose.
    @Test
    fun theLeadCarriesItsCardsLongestWaitingFirst() {
        val plain = internJson.jsonObject
        assertNull(Intern.from(plain)!!.lead)
        val cases =
            """
            {"mode":"ask","cases":[
             {"id":"b","chatId":"c2","title":"Fix login","ask":"Merge it?","reply":"yes, merge","stoppedAt":1764103600000},
             {"id":"a","chatId":"c1","title":"New logo","ask":"Which one?","reply":"the first","stoppedAt":1764100000000,
              "images":[{"name":"one","path":"uploads/lead/a/1.png","reply":"one"},{"name":"two","path":"uploads/lead/a/2.png"}]}]}
            """
        val lead = Intern.from(JsonObject(plain + ("lead" to Json.parseToJsonElement(cases))))!!.lead!!
        assertEquals(LeadMode.Ask, lead.mode)
        assertEquals(listOf("a", "b"), lead.cases.map { it.id })
        assertEquals(listOf("one", "the first"), listOf(0, 1).map(lead.cases[0]::suggestion))
        assertEquals("yes, merge", lead.cases[1].suggestion(0))
        assertEquals(
            Json.parseToJsonElement("""{"type":"lead","lead":{"kind":"send","caseId":"a","text":"one"}}"""),
            InternAction.ToLead(LeadCommand.Send("a", "one")).json,
        )
        assertEquals(
            Json.parseToJsonElement("""{"type":"lead","lead":{"kind":"setMode","mode":"auto"}}"""),
            InternAction.ToLead(LeadCommand.SetMode(LeadMode.Auto)).json,
        )
    }

    @Test
    fun configRoundTripsWithoutOptionalFields() {
        val config = snapshot()[1].config
        val again = InternConfig.from(config.json)
        assertEquals(config, again)
        assertFalse("avatar" in config.json)
        assertFalse("model" in InternModel("codex").json)
        val details = snapshot()[0].issues[0].details
        assertEquals(details, InternIssueDetails.from(details.json))
    }

    @Test
    fun sharingWithTheModelFollowsTheAction() {
        assertTrue(InternAction.CommentIssue("i", "x", null).sharesWithAI)
        assertTrue(InternAction.SetStatus(InternStatus.Active).sharesWithAI)
        assertFalse(InternAction.SetStatus(InternStatus.Paused).sharesWithAI)
        assertFalse(InternAction.Delete.sharesWithAI)
        assertFalse(InternAction.StopWorker("c").sharesWithAI)
    }

    private val internJson =
        Json.parseToJsonElement(
            """
            {"id":"z","revision":8,"config":{"name":"Ops","purpose":"","homeDeviceId":"d","repositories":[],
             "coordinatorModel":{"harness":"codex","model":null},"workerDeviceId":"d","maxConcurrentWorkers":1,
             "maxFollowups":0},"status":"paused","coordinatorChatId":"intern-z-0","previousCoordinatorChats":[],
             "workers":[],"decisions":[]}
            """
        )

    @Test
    fun ambiguousFailuresRetryTheIdenticalEnvelope() = runTest {
        val sent = mutableListOf<JsonObject>()
        val replies =
            ArrayDeque<() -> JsonElement>(
                listOf(
                    { throw ClientException("The request timed out. Its outcome may be unknown; reconnect before retrying.") },
                    { throw ClientException("transport closed") },
                    { internJson },
                )
            )
        val result =
            InternCommands.send(InternCommand("z", 7, InternAction.SetStatus(InternStatus.Paused)), backoff = { 0 }) {
                method,
                payload ->
                assertEquals("ZapperCommand", method)
                sent += payload
                replies.removeFirst()()
            }
        assertEquals(InternStatus.Paused, result?.status)
        assertEquals(8, result?.revision)
        assertEquals(3, sent.size)
        assertTrue(sent.all { it == sent[0] })
        assertEquals(7L, sent[0].long("expectedRevision"))
    }

    @Test
    fun definiteRefusalsAreNotRetried() = runTest {
        var calls = 0
        val failure =
            assertFailsWith<InternCommandError.StaleRevision> {
                InternCommands.send(InternCommand("z", 7, InternAction.Delete), backoff = { 0 }) { _, _ ->
                    calls += 1
                    throw ClientException("revision conflict: expected 7, found 9")
                }
            }
        assertEquals(1, calls)
        assertTrue(failure.message!!.startsWith("This Intern changed"))
        val rejected = InternCommands.classify(ClientException("issue not found: issue-9"))
        assertIs<InternCommandError.Rejected>(rejected)
        assertEquals("Issue not found.", rejected.message)
        assertNull(runCatching { null }.getOrNull())
    }

    @Test
    fun engineErrorRepliesAreNotRetried() = runTest {
        var calls = 0
        assertFailsWith<InternCommandError.StaleRevision> {
            InternCommands.send(InternCommand("z", 7, InternAction.Delete), backoff = { 0 }) { _, _ ->
                calls += 1
                throw RpcRequestFailure("InternError", "revision conflict: expected 7, found 9")
            }
        }
        assertEquals(1, calls)
        assertIs<InternCommandError.Rejected>(InternCommands.classify(RpcRequestFailure("InternError", "issue not found: issue-9")))
        assertIs<InternCommandError.Unconfirmed>(
            InternCommands.classify(RpcRequestFailure(null, "transport closed before the reply"))
        )
    }

    @Test
    fun unreadableRepliesStillCountAsApplied() = runTest {
        assertNull(InternCommands.send(InternCommand("z", 1, InternAction.Delete)) { _, _ -> JsonNull })
        assertNull(InternCommands.send(InternCommand("z", 1, InternAction.Delete)) { _, _ -> obj("odd" to true.json()) })
    }

    @Test
    fun presentationRanksThreadsAndCollectsWhatNeedsYou() {
        val release = snapshot()[0]
        assertEquals(setOf("intern-release-7", "intern-release-0", "intern-worker-a1", "intern-worker-b2"), release.memberChatIDs)
        assertEquals(2, release.needsYouCount)
        val items = release.needsYouItems
        assertEquals(listOf("issue:issue-1", "decision:d1"), items.map { it.id })
        assertEquals("ZAP-3 · Quarantine the test or keep fixing?", items[0].label)
        val ordered = release.orderedThreads { InternThreadRank.Idle }
        assertEquals(listOf("intern-worker-b2", "intern-worker-a1"), ordered.map { it.chatId })
        val working = release.orderedThreads { InternThreadRank.Working }
        assertEquals("intern-worker-a1", working[0].chatId)
        assertEquals("issue-1", release.issue("intern-worker-a1")?.id)
        assertTrue(release.finishedThreads.isEmpty())
        val board = release.issueBoard()
        assertEquals(InternIssueStatus.NeedsYou, board.single().first)
        assertTrue(InternMembership.keepsChat("side", "intern-release-7", InternMembership.members(listOf(release))))
        assertTrue(InternMembership.keepsChat("zot-worker-q", members = emptySet()))
        assertFalse(InternMembership.keepsChat("plain", members = emptySet()))
        assertEquals(InternThreadRank.NeedsYou, InternMembership.rank(InternRunStatus.Errored))
    }

    @Test
    fun driveListsLatestDocumentsInReadingOrder() {
        val files =
            listOf(
                InternFile("NOTES.md", 1, "old"),
                InternFile("NOTES.md", 3, "# Notes\n\n- **Ship** `it`"),
                InternFile("INSTRUCTIONS.md", 1, "default"),
                InternFile("plan_b.md", 1, "x"),
                InternFile("DIGEST.md", 2, "d"),
            )
        val latest = InternDrive.latest(files)
        assertEquals(listOf("INSTRUCTIONS.md", "DIGEST.md", "NOTES.md", "plan_b.md"), latest.map { it.path })
        assertEquals(3, latest[2].version)
        assertEquals(listOf("DIGEST.md", "NOTES.md", "plan_b.md"), latest.filter(InternDrive::isDocument).map { it.path })
        assertEquals("plan b", InternDrive.title("plan_b.md"))
        assertEquals("Thread rules", InternDrive.title("WORKERS.md"))
        assertEquals("Ship it", InternDrive.preview(latest[2].content))
        assertEquals("Notes", InternDrive.preview("# Notes"))
    }

    @Test
    fun readsAndWritesPreRenameWireNames() {
        assertEquals(InternIssueOwner.Intern, InternIssueOwner.from(Json.parseToJsonElement("""{"type":"zapper"}""")))
        assertEquals(InternIssueOwner.Intern, InternIssueOwner.from(Json.parseToJsonElement("""{"type":"intern"}""")))
        assertEquals("zapper", InternIssueOwner.Intern.json.text("type"))
        val event = InternEvent.from(
            Json.parseToJsonElement(
                """{"id":"e","zapperId":"z","workerChatId":"","kind":"settled","summary":"","acknowledged":false}"""
            )
        )!!
        assertEquals("z", event.internId)
        assertTrue("zappers.v1" in InternProtocol.capabilities)
        assertTrue("zapper-" in InternProtocol.coordinatorPrefixes)
        assertTrue("zapper-worker-" in InternProtocol.workerPrefixes)
    }

    @Test
    fun eventsNameTheirIssue() {
        val event = InternEvent.from(
            Json.parseToJsonElement(
                """{"id":"e","zotId":"z","workerChatId":"","kind":"issueChanged","summary":"ZAP-12: moved to done","acknowledged":false}"""
            )
        )!!
        assertEquals("z", event.internId)
        assertEquals("ZAP-12", event.issueCode)
        assertEquals("Issue updated", event.title)
        assertNull(event.copy(summary = "ZAP-x: nope").issueCode)
    }

    @Test
    fun mascotsAreStableAndDrawFaces() {
        assertEquals(InternMascots.defaultAvatar("release"), InternMascots.defaultAvatar("release"))
        // FNV-1a of the empty string is the offset basis.
        assertEquals(0x811c9dc5u, InternMascots.hash(""))
        val basis = 0x811c9dc5u
        assertEquals(InternMascots.mascots[(basis % 9u).toInt()].id, InternMascots.defaultAvatar("").mascot)
        assertEquals(InternMascots.colors[((basis shr 8) % 8u).toInt()].id, InternMascots.defaultAvatar("").color)
        val (mascot, color) = InternMascots.resolve(InternAvatar("unknown", "nope"))
        assertEquals("bolt", mascot.id)
        assertEquals("coral", color.id)
        val ids = InternMascots.mascots.map { it.id }
        assertEquals(ids.size, ids.toSet().size)
        for (m in InternMascots.mascots) {
            assertNotEquals(m.awake, m.resting, m.id)
            assertTrue(m.awake.any { it.color == null }, m.id)
            for (layer in m.awake + m.resting) assertTrue(Regex("M[-0-9. LCZM]+Z").matches(layer.path), m.id)
        }
    }

    @Test
    fun draftsBecomeCreateCommandsOnlyWhenValid() {
        var draft = InternDraft(internID = "zid", commandID = "cid", name = "  Ops ")
        assertFalse(draft.isValid)
        draft = draft.copy(projectID = CanonicalWorkspace.PROJECTLESS, harness = "codex")
        assertFalse(draft.isValid)
        draft = draft.copy(projectID = "space-1", model = " ")
        assertTrue(draft.isValid)
        assertEquals(InternMascots.defaultAvatar("zid"), draft.avatar)
        val command = draft.command("home", "")!!
        assertEquals("cid", command.commandId)
        assertNull(command.expectedRevision)
        // As the desktop asks, so a new Intern speaks first. No other command does.
        assertTrue(command.payload.flag("introduce"))
        assertFalse("introduce" in InternCommand("zid", 1, InternAction.Delete).payload)
        val config = (command.action as InternAction.Create).config
        assertEquals("Ops", config.name)
        assertEquals(listOf(InternRepository("home", "space-1")), config.repositories)
        assertNull(config.coordinatorModel.model)
        assertNull(draft.command("", "x"))
        assertNotEquals(draft.avatar, draft.nextLook().avatar)
        assertFalse(draft.copy(maxConcurrentWorkers = 0).isValid)
    }

    private fun issue(number: Int, status: InternIssueStatus, priority: InternIssuePriority, updated: Long, owner: InternIssueOwner? = null) =
        InternIssue("i$number", number, InternIssueDetails("T$number", status = status, priority = priority, owner = owner), 0, updated)

    @Test
    fun issueBoardScopesFiltersAndOrders() {
        val intern = snapshot()[1].copy(
            issues =
                listOf(
                    issue(1, InternIssueStatus.Todo, InternIssuePriority.Low, 5),
                    issue(2, InternIssueStatus.Todo, InternIssuePriority.High, 1),
                    issue(3, InternIssueStatus.Todo, InternIssuePriority.High, 9),
                    issue(4, InternIssueStatus.Done, InternIssuePriority.Normal, 1, InternIssueOwner.User),
                    issue(5, InternIssueStatus.NeedsYou, InternIssuePriority.Normal, 1),
                )
        )
        val entries = IssueBoard.entries(listOf(intern))
        val sections = IssueBoard.sections(entries)
        assertEquals(listOf(InternIssueStatus.NeedsYou, InternIssueStatus.Todo, InternIssueStatus.Done), sections.map { it.status })
        assertEquals(listOf(3, 2, 1), sections[1].entries.map { it.issue.number })
        assertTrue(sections[2].collapsedByDefault)
        assertEquals(listOf(5, 4), IssueBoard.sections(entries, IssueScope.ForYou).flatMap { it.entries }.map { it.issue.number })
        val counts = IssueBoard.counts(entries)
        assertEquals(1, counts[IssueScope.ForYou])
        assertEquals(0, counts[IssueScope.AssignedToMe])
        assertEquals(4, counts[IssueScope.All])
        val filter = IssueFilter(priorities = setOf(InternIssuePriority.High))
        assertEquals(1, filter.activeCount)
        assertEquals(listOf(3, 2), IssueBoard.sections(entries, filter = filter).flatMap { it.entries }.map { it.issue.number })
        assertTrue(IssueBoard.sections(entries, filter = IssueFilter(interns = setOf("other"))).isEmpty())
        assertEquals(InternIssueStatus.NeedsYou, IssueBoard.choosableStatuses(InternIssueStatus.NeedsYou).first())
        assertEquals(6, IssueBoard.choosableStatuses(InternIssueStatus.Todo).size)
        val asked = InternIssueDetails("T", status = InternIssueStatus.NeedsYou, owner = InternIssueOwner.User)
        assertEquals(InternIssueOwner.Intern, IssueBoard.movingTo(asked, InternIssueStatus.Todo).owner)
        assertEquals(InternIssueOwner.User, IssueBoard.movingTo(asked.copy(status = InternIssueStatus.Todo), InternIssueStatus.Done).owner)
        assertTrue(IssueBoard.owner(asked, InternIssueOwner.Intern).assigned)
        assertFalse(IssueBoard.owner(asked, null).assigned)
    }

    @Test
    fun compactTimesShortenLikeAMessageList() {
        val now = Instant.ofEpochSecond(1_000_000_000)
        assertEquals("now", CompactTime.label(now.minusSeconds(30), now))
        assertEquals("9m", CompactTime.label(now.minusSeconds(9 * 60), now))
        assertEquals("3h", CompactTime.label(now.minusSeconds(3 * 3600), now))
        assertEquals("2d", CompactTime.label(now.minusSeconds(2 * 86_400), now))
        assertEquals("1w", CompactTime.label(now.minusSeconds(8 * 86_400), now))
        assertEquals("4mo", CompactTime.label(now.minusSeconds(125L * 86_400), now))
        assertEquals("1y", CompactTime.label(now.minusSeconds(400L * 86_400), now))
        assertEquals("now", CompactTime.label(now.plusSeconds(100), now))
    }
}
