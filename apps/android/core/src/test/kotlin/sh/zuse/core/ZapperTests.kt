package sh.zuse.core

import java.time.Instant
import kotlin.test.*
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*

// A `WatchZappers` item exactly as the Rust engine serializes it: explicit nulls for plain `Option`
// fields, omitted `avatar`/`avatarImage`/`queuePosition`/`owner`/`parent`/`replyTo`.
class ZapperTests {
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
          "status": "active", "coordinatorChatId": "zapper-release-7",
          "previousCoordinatorChats": ["zapper-release-0"],
          "workers": [
            {"chatId": "zapper-worker-a1", "deviceId": "mac-studio", "spaceId": "space-zuse",
             "objective": "Fix flaky sync test", "followups": 1},
            {"chatId": "zapper-worker-b2", "deviceId": "mac-studio", "spaceId": "space-zuse",
             "objective": "Draft release notes", "followups": 0, "queuePosition": 1}
          ],
          "decisions": [
            {"id": "d1", "workerChatId": null, "question": "Cut the release today?", "answer": null},
            {"id": "d2", "workerChatId": "zapper-worker-a1", "question": "Skip the slow suite?", "answer": "No"}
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
            "threads": ["zapper-worker-a1"],
            "pullRequests": [{"url": "https://github.com/acme/zuse/pull/41", "title": "Retry sync"}],
            "activity": [
              {"actor": null, "id": "act-1", "createdAt": 1764100000000, "kind": "created", "text": "Created the issue"},
              {"actor": "zapper-release-7", "id": "act-2", "createdAt": 1764103600000,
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

    private fun snapshot() = Zapper.snapshot(Json.parseToJsonElement(snapshotJson))

    @Test
    fun snapshotDecodesEveryReadableZapperAndSkipsTheRest() {
        val zappers = snapshot()
        assertEquals(listOf("release", "legacy"), zappers.map { it.id })
        val release = zappers[0]
        assertEquals(12, release.revision)
        assertEquals(4, release.activityRevision)
        assertNull(release.config.coordinatorModel.model)
        assertEquals(ZapperAvatar("hex", "pink"), release.avatar)
        assertEquals(listOf(false, true), release.workers.map { it.queued })
        val issue = release.issues.single()
        assertEquals("ZAP-3", issue.code)
        assertEquals(ZapperIssueStatus.NeedsYou, issue.details.status)
        assertEquals(ZapperIssuePriority.Urgent, issue.details.priority)
        assertEquals(ZapperIssueOwner.User, issue.details.owner)
        assertNull(issue.activity[0].actor)
        val legacy = zappers[1]
        assertEquals(0, legacy.activityRevision)
        assertTrue(legacy.issues.isEmpty())
        assertEquals(ZapperStatus.Paused, legacy.status)
    }

    @Test
    fun issueDetailsFillRustDefaultsAndTolerateNewValues() {
        val details =
            ZapperIssueDetails.from(
                Json.parseToJsonElement(
                    """{"title":"T","description":"","status":"someday","priority":"critical","dueDate":null,"owner":{"type":"thread","chatId":"zapper-worker-x"}}"""
                )
            )!!
        assertEquals(ZapperIssueStatus.Backlog, details.status)
        assertEquals(ZapperIssuePriority.Normal, details.priority)
        assertTrue(details.labels.isEmpty() && details.relations.isEmpty() && details.doneCriteria.isEmpty())
        assertEquals(ZapperIssueOwner.Thread("zapper-worker-x"), details.owner)
        val legacy =
            ZapperIssueDetails.from(
                Json.parseToJsonElement("""{"title":"T","description":"","assigned":true,"dueDate":null}""")
            )!!
        assertNull(legacy.owner)
        assertEquals(ZapperIssueOwner.Zapper, legacy.currentOwner)
    }

    @Test
    fun commandEnvelopesMatchTheRustCommandShape() {
        val decision = ZapperDecision("d1", question = "Cut the release today?", answer = "Yes")
        val payload = ZapperCommand("release", 12, ZapperAction.Decide(decision), "cmd-1").payload
        assertEquals("cmd-1", payload.text("commandId"))
        assertEquals("release", payload.text("zapperId"))
        assertEquals(12L, payload.long("expectedRevision"))
        assertEquals("decide", payload.field("action").text("type"))
        assertEquals("Yes", payload.field("action").field("decision").text("answer"))
        assertFalse("workerChatId" in payload.field("action").field("decision") as JsonObject)

        assertEquals(
            obj("type" to "setStatus".json(), "status" to "paused".json()),
            ZapperAction.SetStatus(ZapperStatus.Paused).json,
        )
        assertEquals(
            setOf("type", "issueId", "text"),
            ZapperAction.CommentIssue("i", "Keep fixing", null).json.keys,
        )
        assertEquals(obj("type" to "freshConversation".json()), ZapperAction.FreshConversation.json)
        assertEquals(2L, ZapperAction.WriteFile("NOTES.md", "x", 2).json.long("expectedVersion"))
        assertFalse("expectedRevision" in ZapperCommand("z", null, ZapperAction.Delete).payload)
        assertEquals(36, ZapperCommand("z", 1, ZapperAction.Delete).commandId.length)
    }

    @Test
    fun configRoundTripsWithoutOptionalFields() {
        val config = snapshot()[1].config
        val again = ZapperConfig.from(config.json)
        assertEquals(config, again)
        assertFalse("avatar" in config.json)
        assertFalse("model" in ZapperModel("codex").json)
        val details = snapshot()[0].issues[0].details
        assertEquals(details, ZapperIssueDetails.from(details.json))
    }

    @Test
    fun sharingWithTheModelFollowsTheAction() {
        assertTrue(ZapperAction.CommentIssue("i", "x", null).sharesWithAI)
        assertTrue(ZapperAction.SetStatus(ZapperStatus.Active).sharesWithAI)
        assertFalse(ZapperAction.SetStatus(ZapperStatus.Paused).sharesWithAI)
        assertFalse(ZapperAction.Delete.sharesWithAI)
        assertFalse(ZapperAction.StopWorker("c").sharesWithAI)
    }

    private val zapperJson =
        Json.parseToJsonElement(
            """
            {"id":"z","revision":8,"config":{"name":"Ops","purpose":"","homeDeviceId":"d","repositories":[],
             "coordinatorModel":{"harness":"codex","model":null},"workerDeviceId":"d","maxConcurrentWorkers":1,
             "maxFollowups":0},"status":"paused","coordinatorChatId":"zapper-z-0","previousCoordinatorChats":[],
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
                    { zapperJson },
                )
            )
        val result =
            ZapperCommands.send(ZapperCommand("z", 7, ZapperAction.SetStatus(ZapperStatus.Paused)), backoff = { 0 }) {
                method,
                payload ->
                assertEquals("ZapperCommand", method)
                sent += payload
                replies.removeFirst()()
            }
        assertEquals(ZapperStatus.Paused, result?.status)
        assertEquals(8, result?.revision)
        assertEquals(3, sent.size)
        assertTrue(sent.all { it == sent[0] })
        assertEquals(7L, sent[0].long("expectedRevision"))
    }

    @Test
    fun definiteRefusalsAreNotRetried() = runTest {
        var calls = 0
        val failure =
            assertFailsWith<ZapperCommandError.StaleRevision> {
                ZapperCommands.send(ZapperCommand("z", 7, ZapperAction.Delete), backoff = { 0 }) { _, _ ->
                    calls += 1
                    throw ClientException("revision conflict: expected 7, found 9")
                }
            }
        assertEquals(1, calls)
        assertTrue(failure.message!!.startsWith("This Zapper changed"))
        val rejected = ZapperCommands.classify(ClientException("issue not found: issue-9"))
        assertIs<ZapperCommandError.Rejected>(rejected)
        assertEquals("Issue not found.", rejected.message)
        assertNull(runCatching { null }.getOrNull())
    }

    @Test
    fun engineErrorRepliesAreNotRetried() = runTest {
        var calls = 0
        assertFailsWith<ZapperCommandError.StaleRevision> {
            ZapperCommands.send(ZapperCommand("z", 7, ZapperAction.Delete), backoff = { 0 }) { _, _ ->
                calls += 1
                throw RpcRequestFailure("ZapperError", "revision conflict: expected 7, found 9")
            }
        }
        assertEquals(1, calls)
        assertIs<ZapperCommandError.Rejected>(ZapperCommands.classify(RpcRequestFailure("ZapperError", "issue not found: issue-9")))
        assertIs<ZapperCommandError.Unconfirmed>(
            ZapperCommands.classify(RpcRequestFailure(null, "transport closed before the reply"))
        )
    }

    @Test
    fun unreadableRepliesStillCountAsApplied() = runTest {
        assertNull(ZapperCommands.send(ZapperCommand("z", 1, ZapperAction.Delete)) { _, _ -> JsonNull })
        assertNull(ZapperCommands.send(ZapperCommand("z", 1, ZapperAction.Delete)) { _, _ -> obj("odd" to true.json()) })
    }

    @Test
    fun presentationRanksThreadsAndCollectsWhatNeedsYou() {
        val release = snapshot()[0]
        assertEquals(setOf("zapper-release-7", "zapper-release-0", "zapper-worker-a1", "zapper-worker-b2"), release.memberChatIDs)
        assertEquals(2, release.needsYouCount)
        val items = release.needsYouItems
        assertEquals(listOf("issue:issue-1", "decision:d1"), items.map { it.id })
        assertEquals("ZAP-3 · Quarantine the test or keep fixing?", items[0].label)
        val ordered = release.orderedThreads { ZapperThreadRank.Idle }
        assertEquals(listOf("zapper-worker-b2", "zapper-worker-a1"), ordered.map { it.chatId })
        val working = release.orderedThreads { ZapperThreadRank.Working }
        assertEquals("zapper-worker-a1", working[0].chatId)
        assertEquals("issue-1", release.issue("zapper-worker-a1")?.id)
        assertTrue(release.finishedThreads.isEmpty())
        val board = release.issueBoard()
        assertEquals(ZapperIssueStatus.NeedsYou, board.single().first)
        assertTrue(ZapperMembership.keepsChat("side", "zapper-release-7", ZapperMembership.members(listOf(release))))
        assertTrue(ZapperMembership.keepsChat("zot-worker-q", members = emptySet()))
        assertFalse(ZapperMembership.keepsChat("plain", members = emptySet()))
        assertEquals(ZapperThreadRank.NeedsYou, ZapperMembership.rank(ZapperRunStatus.Errored))
    }

    @Test
    fun driveListsLatestDocumentsInReadingOrder() {
        val files =
            listOf(
                ZapperFile("NOTES.md", 1, "old"),
                ZapperFile("NOTES.md", 3, "# Notes\n\n- **Ship** `it`"),
                ZapperFile("INSTRUCTIONS.md", 1, "default"),
                ZapperFile("plan_b.md", 1, "x"),
                ZapperFile("DIGEST.md", 2, "d"),
            )
        val latest = ZapperDrive.latest(files)
        assertEquals(listOf("INSTRUCTIONS.md", "DIGEST.md", "NOTES.md", "plan_b.md"), latest.map { it.path })
        assertEquals(3, latest[2].version)
        assertEquals(listOf("DIGEST.md", "NOTES.md", "plan_b.md"), latest.filter(ZapperDrive::isDocument).map { it.path })
        assertEquals("plan b", ZapperDrive.title("plan_b.md"))
        assertEquals("Thread rules", ZapperDrive.title("WORKERS.md"))
        assertEquals("Ship it", ZapperDrive.preview(latest[2].content))
        assertEquals("Notes", ZapperDrive.preview("# Notes"))
    }

    @Test
    fun eventsNameTheirIssue() {
        val event = ZapperEvent.from(
            Json.parseToJsonElement(
                """{"id":"e","zotId":"z","workerChatId":"","kind":"issueChanged","summary":"ZAP-12: moved to done","acknowledged":false}"""
            )
        )!!
        assertEquals("z", event.zapperId)
        assertEquals("ZAP-12", event.issueCode)
        assertEquals("Issue updated", event.title)
        assertNull(event.copy(summary = "ZAP-x: nope").issueCode)
    }

    @Test
    fun mascotsAreStableAndDrawEyes() {
        assertEquals(ZapperMascots.defaultAvatar("release"), ZapperMascots.defaultAvatar("release"))
        // FNV-1a of the empty string is the offset basis.
        assertEquals(0x811c9dc5u, ZapperMascots.hash(""))
        val basis = 0x811c9dc5u
        assertEquals(ZapperMascots.mascots[(basis % 9u).toInt()].id, ZapperMascots.defaultAvatar("").mascot)
        assertEquals(ZapperMascots.colors[((basis shr 8) % 8u).toInt()].id, ZapperMascots.defaultAvatar("").color)
        val (mascot, color) = ZapperMascots.resolve(ZapperAvatar("unknown", "nope"))
        assertEquals("bolt", mascot.id)
        assertEquals("coral", color.id)
        assertEquals(16, ZapperMascots.grid(10.0))
        assertEquals(44, ZapperMascots.grid(200.0))
        assertEquals(18, ZapperMascots.grid(28.0))
        for (m in ZapperMascots.mascots) {
            val cells = ZapperMascots.raster(m, 24)
            assertEquals(24 * 24, cells.size)
            assertTrue(cells.count { it == ZapperMascots.Cell.Body } > 100, m.id)
            assertTrue(cells.any { it == ZapperMascots.Cell.Eye }, m.id)
            // Left-right symmetric bodies.
            for (y in 0 until 24) for (x in 0 until 12) {
                assertEquals(cells[y * 24 + x] != null, cells[y * 24 + 23 - x] != null, "${m.id} $x,$y")
            }
        }
    }

    @Test
    fun draftsBecomeCreateCommandsOnlyWhenValid() {
        var draft = ZapperDraft(zapperID = "zid", commandID = "cid", name = "  Ops ")
        assertFalse(draft.isValid)
        draft = draft.copy(projectID = CanonicalWorkspace.PROJECTLESS, harness = "codex")
        assertFalse(draft.isValid)
        draft = draft.copy(projectID = "space-1", model = " ")
        assertTrue(draft.isValid)
        assertEquals(ZapperMascots.defaultAvatar("zid"), draft.avatar)
        val command = draft.command("home", "")!!
        assertEquals("cid", command.commandId)
        assertNull(command.expectedRevision)
        val config = (command.action as ZapperAction.Create).config
        assertEquals("Ops", config.name)
        assertEquals(listOf(ZapperRepository("home", "space-1")), config.repositories)
        assertNull(config.coordinatorModel.model)
        assertNull(draft.command("", "x"))
        assertNotEquals(draft.avatar, draft.nextLook().avatar)
        assertFalse(draft.copy(maxConcurrentWorkers = 0).isValid)
    }

    private fun issue(number: Int, status: ZapperIssueStatus, priority: ZapperIssuePriority, updated: Long, owner: ZapperIssueOwner? = null) =
        ZapperIssue("i$number", number, ZapperIssueDetails("T$number", status = status, priority = priority, owner = owner), 0, updated)

    @Test
    fun issueBoardScopesFiltersAndOrders() {
        val zapper = snapshot()[1].copy(
            issues =
                listOf(
                    issue(1, ZapperIssueStatus.Todo, ZapperIssuePriority.Low, 5),
                    issue(2, ZapperIssueStatus.Todo, ZapperIssuePriority.High, 1),
                    issue(3, ZapperIssueStatus.Todo, ZapperIssuePriority.High, 9),
                    issue(4, ZapperIssueStatus.Done, ZapperIssuePriority.Normal, 1, ZapperIssueOwner.User),
                    issue(5, ZapperIssueStatus.NeedsYou, ZapperIssuePriority.Normal, 1),
                )
        )
        val entries = IssueBoard.entries(listOf(zapper))
        val sections = IssueBoard.sections(entries)
        assertEquals(listOf(ZapperIssueStatus.NeedsYou, ZapperIssueStatus.Todo, ZapperIssueStatus.Done), sections.map { it.status })
        assertEquals(listOf(3, 2, 1), sections[1].entries.map { it.issue.number })
        assertTrue(sections[2].collapsedByDefault)
        assertEquals(listOf(5, 4), IssueBoard.sections(entries, IssueScope.ForYou).flatMap { it.entries }.map { it.issue.number })
        val counts = IssueBoard.counts(entries)
        assertEquals(1, counts[IssueScope.ForYou])
        assertEquals(0, counts[IssueScope.AssignedToMe])
        assertEquals(4, counts[IssueScope.All])
        val filter = IssueFilter(priorities = setOf(ZapperIssuePriority.High))
        assertEquals(1, filter.activeCount)
        assertEquals(listOf(3, 2), IssueBoard.sections(entries, filter = filter).flatMap { it.entries }.map { it.issue.number })
        assertTrue(IssueBoard.sections(entries, filter = IssueFilter(zappers = setOf("other"))).isEmpty())
        assertEquals(ZapperIssueStatus.NeedsYou, IssueBoard.choosableStatuses(ZapperIssueStatus.NeedsYou).first())
        assertEquals(6, IssueBoard.choosableStatuses(ZapperIssueStatus.Todo).size)
        val asked = ZapperIssueDetails("T", status = ZapperIssueStatus.NeedsYou, owner = ZapperIssueOwner.User)
        assertEquals(ZapperIssueOwner.Zapper, IssueBoard.movingTo(asked, ZapperIssueStatus.Todo).owner)
        assertEquals(ZapperIssueOwner.User, IssueBoard.movingTo(asked.copy(status = ZapperIssueStatus.Todo), ZapperIssueStatus.Done).owner)
        assertTrue(IssueBoard.owner(asked, ZapperIssueOwner.Zapper).assigned)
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
