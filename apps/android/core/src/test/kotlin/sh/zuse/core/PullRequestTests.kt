package sh.zuse.core

import java.time.Instant
import kotlin.test.*
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*

// Payloads shaped exactly like the engine's serde output (`crates/protocol/src/entities.rs`): a
// `ChangeRequestPage` from `ListChangeRequestPage`, and a `ChangeRequestDetail` from
// `GetChangeRequest`, which re-serializes every field with its default.
class PullRequestTests {
    private val head = "a".repeat(40)
    private val base = "b".repeat(40)

    private val pageJson =
        """
        {"items":[
          {"provider":"github","author":{"login":"maya","avatarUrl":"https://avatars.githubusercontent.com/u/1"},
           "repository":"acme/widgets","headRefOid":"$head","ci":{"state":"passed","totalCount":8},
           "viewerDidAuthor":true,"viewerReviewRequested":false,"number":370,
           "title":"Preview HTML files from the remote computer","url":"https://github.com/acme/widgets/pull/370",
           "state":"open","isDraft":false,"reviewDecision":"approved","additions":815,"deletions":120,
           "mergeability":"mergeable","createdAt":"2026-11-26T10:00:00Z","updatedAt":"2026-11-26T10:30:12.123456789Z"},
          {"provider":"github","author":{"login":"app/release-bot"},"repository":"acme/widgets",
           "number":12,"title":"Old row","url":"https://github.com/acme/widgets/pull/12","state":"merged",
           "isDraft":false,"additions":1,"deletions":0,"mergeability":"unknown",
           "createdAt":"2026-08-10T09:30:00Z","updatedAt":"2026-08-19T12:00:00Z"}
        ],"nextCursor":"Y3Vyc29yOjUw","totalCount":31,"fetchedAt":"2026-11-26T10:31:00Z"}
        """

    private val detailJson =
        """
        {"title":"Preview HTML files from the remote computer","body":"Fixes the **preview**.",
         "url":"https://github.com/acme/widgets/pull/370","number":370,
         "author":{"login":"maya","avatarUrl":"https://avatars.githubusercontent.com/u/1"},
         "baseRefName":"main","baseRefOid":"$base","headRefName":"maya/html-preview","headRefOid":"$head",
         "headRepository":{"nameWithOwner":"acme/widgets"},"ci":{"state":"passed","totalCount":2},
         "viewerDidAuthor":true,"viewerReviewRequested":false,"state":"OPEN","isDraft":false,
         "reviewDecision":"APPROVED","mergeable":"MERGEABLE","additions":815,"deletions":120,
         "comments":[{"id":"IC_1","url":"https://github.com/acme/widgets/pull/370#issuecomment-1","replyTo":null,
           "viewerDidAuthor":false,"author":{"login":"review-helper[bot]","avatarUrl":null},"body":"## Walkthrough",
           "state":"","createdAt":"2026-11-26T10:05:00Z","submittedAt":"","diffHunk":""}],
         "reviews":[
           {"id":"PRR_1","url":"","replyTo":null,"viewerDidAuthor":false,"author":{"login":"sam","avatarUrl":null},
            "body":"","state":"COMMENTED","createdAt":"","submittedAt":"2026-11-26T10:10:00Z","diffHunk":""},
           {"id":"PRR_2","url":"","replyTo":null,"viewerDidAuthor":false,"author":{"login":"sam","avatarUrl":null},
            "body":"Looks good","state":"APPROVED","createdAt":"","submittedAt":"2026-11-26T10:20:00Z","diffHunk":""},
           {"id":"PRR_3","url":"","replyTo":null,"viewerDidAuthor":true,"author":{"login":"maya","avatarUrl":null},
            "body":"","state":"COMMENTED","createdAt":"","submittedAt":"2026-11-26T10:21:00Z","diffHunk":""}],
         "reviewThreads":[{"id":"PRRT_1","isResolved":true,"isOutdated":false,"path":"src/preview.rs","line":463,
           "startLine":null,"originalLine":463,"originalStartLine":null,"diffSide":"RIGHT","startDiffSide":null,
           "comments":[{"id":"PRRC_1","url":"","replyTo":null,"viewerDidAuthor":false,
             "author":{"login":"sam","avatarUrl":null},"body":"Report a missing asset on timeout.","state":"",
             "createdAt":"2026-11-26T10:09:00Z","submittedAt":"",
             "diffHunk":"@@ -458,3 +458,6 @@ impl Preview {\n     let a = 1;\n     let b = 2;\n+    let fetch = 3;\n+    let reply = 4;\n+    send();\n     done();"},
            {"id":"PRRC_2","url":"","replyTo":{"id":"PRRC_1"},"viewerDidAuthor":true,
             "author":{"login":"maya","avatarUrl":null},"body":"Fixed.","state":"","createdAt":"2026-11-26T10:15:00Z",
             "submittedAt":"","diffHunk":""}]}],
         "files":[{"path":"src/preview.rs","additions":800,"deletions":120},{"path":"README.md","additions":15,"deletions":0}],
         "statusCheckRollup":[
           {"databaseId":11,"startedAt":"2026-11-26T10:01:00Z","completedAt":"2026-11-26T10:04:00Z","name":"test",
            "context":"","status":"COMPLETED","conclusion":"SUCCESS","state":"","detailsUrl":"https://github.com/acme/widgets/actions/runs/1",
            "targetUrl":""},
           {"databaseId":null,"startedAt":"","completedAt":"","name":"","context":"deploy/preview","status":"",
            "conclusion":"","state":"SUCCESS","detailsUrl":"","targetUrl":"https://preview.example.com/370"}],
         "commits":[{"oid":"$head","messageHeadline":"Serve UTF-8","authoredDate":"2026-11-26T10:12:00Z",
           "committedDate":"2026-11-26T10:12:00Z","authors":[{"login":"maya","name":"Maya"}],"additions":10,"deletions":2}],
         "viewerLogin":"maya"}
        """

    private fun parse(text: String) = Json.parseToJsonElement(text)

    private fun detail() = assertNotNull(PullRequestDetail.from(parse(detailJson)))

    private val link = PullRequestLink.parse("https://github.com/acme/widgets/pull/370")!!

    @Test
    fun `pages decode leniently with fractional timestamps`() {
        val page = PullRequestPage.from(parse(pageJson))
        assertEquals(2, page.items.size)
        assertEquals("Y3Vyc29yOjUw", page.nextCursor)
        assertEquals(31, page.totalCount)
        val first = page.items[0]
        assertEquals(PullRequestCIState.Passed, first.ci.state)
        assertEquals(PullRequestReviewDecision.Approved, first.reviewDecision)
        assertEquals(Instant.parse("2026-11-26T10:30:12.123456789Z"), first.updatedAt)
        val bot = page.items[1]
        assertTrue(bot.author.isBot)
        assertEquals("release-bot[bot]", bot.author.displayName)
        assertEquals(PullRequestState.Merged, bot.state)
        assertEquals(PullRequestCIState.Unknown, bot.ci.state)
        assertEquals(PullRequestSection.Ready, PullRequestSection.of(first))
        assertEquals(PullRequestSection.Merged, PullRequestSection.of(bot))
        assertEquals(
            listOf(PullRequestSection.Ready, PullRequestSection.Merged),
            PullRequestSection.group(page.items).map { it.first },
        )
    }

    @Test
    fun `detail decodes and presents`() {
        val detail = detail()
        assertEquals("acme/widgets", detail.repository)
        assertEquals("acme/widgets", detail.headRepository)
        assertEquals(PullRequestMergeability.Mergeable, detail.mergeability)
        assertNull(detail.autoMergeMethod)
        assertEquals("PRRC_1", detail.reviewThreads!![0].comments[1].replyTo)
        assertEquals(PullRequestMergeGate.Ready, PullRequestMergeGate.of(detail))
        assertEquals("Ready to merge", PullRequestStatusLabel.of(detail))
        assertEquals("2 passed", PullRequestChecks.summary(detail))
        assertEquals("https://preview.example.com/370", detail.checks[1].link)
        assertEquals("deploy/preview", detail.checks[1].title)
        assertEquals("3m", PullRequestChecks.duration(detail.checks[0]))
        // The author's own review is left out; a later approval wins over a comment.
        val reviewers = PullRequestReviewer.from(detail)
        assertEquals(listOf("sam"), reviewers.map { it.actor.login })
        assertEquals(PullRequestReviewer.Verdict.Approved, reviewers[0].verdict)
        val timeline = PullRequestActivity.timeline(detail)
        assertEquals(
            listOf("comment:IC_1", "thread:PRRT_1", "review:PRR_1", "commit:$head", "review:PRR_2", "review:PRR_3"),
            timeline.map { it.id },
        )
        assertFalse(PullRequestActivity.timeline(detail, commits = false).any { it is PullRequestActivity.Commit })
        val snippet = PullRequestHunkSnippet.lines(detail.reviewThreads!![0].comments[0].diffHunk)
        assertEquals(listOf("    let fetch = 3;", "    let reply = 4;", "    send();", "    done();"), snippet.map { it.text })
        assertEquals(463, snippet.last().newLine)
    }

    @Test
    fun `merge gate explains what blocks a merge`() {
        val ready = detail()
        assertEquals(PullRequestMergeGate.Draft, PullRequestMergeGate.of(ready.copy(isDraft = true)))
        assertEquals(
            PullRequestMergeGate.Blocked(PullRequestBlocker.Conflicts),
            PullRequestMergeGate.of(ready.copy(mergeability = PullRequestMergeability.Conflicting)),
        )
        val pending = ready.copy(ci = PullRequestCI(PullRequestCIState.Pending, 2))
        assertEquals(PullRequestMergeGate.Blocked(PullRequestBlocker.PendingChecks), PullRequestMergeGate.of(pending))
        assertTrue(PullRequestMergeGate.offersAutoMerge(pending))
        assertFalse(PullRequestMergeGate.offersAutoMerge(pending.copy(autoMergeMethod = "SQUASH")))
        // Unknown CI with no checks never reads as ready.
        val unknown = ready.copy(ci = PullRequestCI(), checks = emptyList())
        assertEquals(PullRequestMergeGate.Blocked(PullRequestBlocker.UnknownStatus), PullRequestMergeGate.of(unknown))
        // Unknown CI with checks rolls them up.
        assertEquals(PullRequestCIState.Passed, ready.copy(ci = PullRequestCI()).effectiveCI.state)
        assertEquals(PullRequestMergeGate.Merged, PullRequestMergeGate.of(ready.copy(state = PullRequestState.Merged)))
        assertFalse(PullRequestMergeGate.offersAutoMerge(ready))
    }

    @Test
    fun `links resolve to the canonical pull request`() {
        assertEquals(link, PullRequestLink.parse("https://github.com/acme/widgets/pull/370/files#diff"))
        assertEquals("widgets#370", link.shortLabel)
        assertNull(PullRequestLink.parse("http://github.com/acme/widgets/pull/370"))
        assertNull(PullRequestLink.parse("https://user@github.com/acme/widgets/pull/370"))
        assertNull(PullRequestLink.parse("https://github.com/acme/widgets/issues/370"))
        assertNull(PullRequestLink.parse("https://github.com/../widgets/pull/1"))
        assertNull(PullRequestLink.parse("https://github.com/acme/widgets/pull/0"))
        assertTrue(PullRequestLink.validRepository("acme/widgets"))
        assertFalse(PullRequestLink.validRepository("acme/widgets/extra"))
        assertFalse(PullRequestLink.validRepository("acme"))
    }

    @Test
    fun `checkout summary needs a valid link`() {
        val status =
            parse(
                """{"changeRequest":{"number":370,"title":"T","url":"https://github.com/acme/widgets/pull/370","state":"OPEN","isDraft":false,"baseRef":"main","headRef":"x"}}"""
            )
        assertEquals(370, PullRequestCheckoutSummary.from(status)?.number)
        assertNull(PullRequestCheckoutSummary.from(parse("""{"changeRequest":null}""")))
        assertNull(PullRequestCheckoutSummary.from(parse("""{"changeRequest":{"number":1,"url":"nope"}}""")))
    }

    @Test
    fun `merges are pinned to the head on screen`() = runTest {
        val request = PullRequestCommands.update(link, PullRequestUpdate.Merge(PullRequestMergeMethod.Squash), head)
        assertEquals("UpdateChangeRequestAtHead", request.method)
        assertEquals(
            obj(
                "url" to link.url.json(),
                "update" to obj("kind" to "merge".json(), "method" to "squash".json()),
                "headRefOid" to head.json(),
            ),
            request.payload,
        )
        assertFailsWith<ClientException> {
            PullRequestCommands.update(link, PullRequestUpdate.Merge(PullRequestMergeMethod.Rebase), "")
        }
        val auto = PullRequestCommands.update(link, PullRequestUpdate.EnableAutoMerge(PullRequestMergeMethod.Merge), head)
        assertEquals("UpdateChangeRequestAtHead", auto.method)
        assertEquals("enableAutoMerge", auto.payload["update"]!!.text("kind"))
        val ready = PullRequestCommands.update(link, PullRequestUpdate.MarkReady, "")
        assertEquals("UpdateChangeRequest", ready.method)
        assertNull(ready.payload["headRefOid"])

        val replies =
            ArrayDeque(
                listOf<JsonElement>(
                    obj("refusal" to JsonNull),
                    obj("refusal" to "Merge method squash is not allowed on this repository".json()),
                )
            )
        var calls = 0
        val call: suspend (String, JsonObject) -> JsonElement = { _, _ ->
            calls++
            replies.removeFirst()
        }
        assertNull(PullRequestCommands.send(request, call))
        assertEquals("Merge method squash is not allowed on this repository", PullRequestCommands.send(request, call))
        assertEquals(2, calls)
    }

    @Test
    fun `writes are never retried`() = runTest {
        var calls = 0
        val request = PullRequestCommands.update(link, PullRequestUpdate.Merge(PullRequestMergeMethod.Merge), head)
        assertFailsWith<ClientException> {
            PullRequestCommands.send(request) { _, _ ->
                calls++
                throw ClientException("The request timed out.")
            }
        }
        assertEquals(1, calls)
    }

    @Test
    fun `engine error replies are definite outcomes`() {
        // A merge GitHub refused came back from the engine: it didn't go through.
        assertFalse(CommandOutcome.unknown(RpcRequestFailure("GhError", "Pull request is not mergeable")))
        assertFalse(CommandOutcome.unknown(RpcRequestFailure(null, "Base branch was modified")))
        // Unless the engine itself says it couldn't tell.
        assertTrue(CommandOutcome.unknown(RpcRequestFailure("Timeout", "gh timed out; the outcome may be unknown")))
        assertTrue(CommandOutcome.unknown(RuntimeException("socket reset")))
    }

    @Test
    fun `comments are checked before sending`() {
        assertFailsWith<ClientException> { PullRequestCommands.comment(link, "  \n") }
        assertFailsWith<ClientException> { PullRequestCommands.comment(link, "x".repeat(60_001)) }
        assertEquals("PostChangeRequestComment", PullRequestCommands.comment(link, "Nice").method)
        val list = PullRequestCommands.listPage("acme/widgets", PullRequestFilter.Reviewing, after = "c")
        assertEquals("reviewing", list.payload.text("filter"))
        assertEquals("c", list.payload.text("after"))
        assertFailsWith<ClientException> { PullRequestCommands.listPage("nope", PullRequestFilter.All) }
        val unpinned = PullRequestCommands.diff(link, head, "short")
        assertNull(unpinned.payload["headRefOid"])
        assertEquals(head, PullRequestCommands.diff(link, head, base).payload.text("headRefOid"))
    }

    private val samplePatch =
        """
        diff --git a/crates/ui/src/open_in.rs b/crates/ui/src/open_in.rs
        index 1111111..2222222 100644
        --- a/crates/ui/src/open_in.rs
        +++ b/crates/ui/src/open_in.rs
        @@ -25,3 +25,3 @@ impl Surface {
             let a = 1;
        -    let b = 2;
        +    let b = 3;
             let c = 4;
        @@ -250,2 +250,3 @@ fn picker()
             first();
        +    second();
             third();
        \ No newline at end of file
        diff --git a/docs/new.md b/docs/new.md
        new file mode 100644
        index 0000000..3333333
        --- /dev/null
        +++ b/docs/new.md
        @@ -0,0 +1,2 @@
        +# New
        +Text
        diff --git a/old name.txt b/new name.txt
        similarity index 100%
        rename from old name.txt
        rename to new name.txt
        diff --git a/logo.png b/logo.png
        index 4444444..5555555 100644
        Binary files a/logo.png and b/logo.png differ
        diff --git a/gone.rs b/gone.rs
        deleted file mode 100644
        --- a/gone.rs
        +++ /dev/null
        @@ -1,1 +0,0 @@
        -fn gone() {}

        """
            .trimIndent()

    @Test
    fun `diffs split into files and hunks`() {
        val files = PullRequestDiff.parse(samplePatch)
        assertEquals(listOf("crates/ui/src/open_in.rs", "docs/new.md", "new name.txt", "logo.png", "gone.rs"), files.map { it.path })
        val first = files[0]
        assertEquals(2, first.hunks.size)
        assertEquals("impl Surface {", first.hunks[0].context)
        assertEquals(24, first.hunks[0].hiddenBefore)
        assertEquals(222, first.hunks[1].hiddenBefore)
        assertEquals(2, first.additions)
        assertEquals(1, first.deletions)
        assertEquals("    let b = 3;", first.hunks[0].lines[2].text)
        assertEquals(26, first.hunks[0].lines[2].newLine)
        assertEquals("open_in.rs", first.fileName)
        assertEquals("crates/ui/src", first.directory)
        assertEquals("rs", first.fileExtension)
        assertEquals(PullRequestDiffFile.Change.Added, files[1].change)
        assertEquals(2, files[1].additions)
        assertEquals(PullRequestDiffFile.Change.Renamed, files[2].change)
        assertEquals("old name.txt", files[2].oldPath)
        assertTrue(files[2].hunks.isEmpty())
        assertTrue(files[3].binary)
        assertEquals(PullRequestDiffFile.Change.Deleted, files[4].change)
        assertEquals(1, files[4].deletions)
        assertEquals("café.txt", PullRequestDiff.unquote("\"caf\\303\\251.txt\""))
    }

    @Test
    fun `markdown drops html and keeps code`() {
        val body =
            """
            <!-- state: 1 -->
            <details><summary>Walkthrough</summary>
            Uses <b>bold</b> and <a href="https://x.dev">a link</a>.<br>
            </details>
            ```html
            <b>kept</b>
            ```
            > [!WARNING]
            > Careful &amp; slow
            """
                .trimIndent()
        val clean = PullRequestMarkdown.clean(body)
        assertFalse(clean.contains("<!--"))
        assertTrue(clean.contains("**Walkthrough**"))
        assertTrue(clean.contains("Uses **bold** and [a link](https://x.dev)."))
        assertTrue(clean.contains("<b>kept</b>"))
        assertTrue(clean.contains("> **Warning**\\"))
        assertTrue(clean.contains("Careful & slow"))
        assertEquals("Walkthrough", PullRequestMarkdown.firstLine(body))
    }

    @Test
    fun `ages and errors read compactly`() {
        val now = Instant.parse("2026-11-26T12:00:00Z")
        assertEquals("now", PullRequestAge.short(now.minusSeconds(30), now))
        assertEquals("5m", PullRequestAge.short(now.minusSeconds(300), now))
        assertEquals("2d", PullRequestAge.short(now.minusSeconds(2 * 86_400), now))
        assertEquals("just now", PullRequestAge.ago(now, now))
        assertEquals("3h ago", PullRequestAge.ago(now.minusSeconds(3 * 3600), now))
        assertEquals("", PullRequestAge.short(null, now))
        assertEquals(
            "Run gh auth login on your computer, then refresh.",
            PullRequestErrorText.readable("pull_requests.authentication: token expired"),
        )
        assertEquals("Update Zuse on your computer to see pull requests here.", PullRequestErrorText.readable("Unknown method X"))
        val failing =
            detail().copy(
                checks =
                    listOf(
                        PullRequestCheck(name = "b", conclusion = "FAILURE"),
                        PullRequestCheck(name = "a", status = "IN_PROGRESS"),
                        PullRequestCheck(name = "c", conclusion = "SUCCESS"),
                    )
            )
        assertEquals("1 failing, 1 running, 1 passed", PullRequestChecks.summary(failing))
        assertEquals(listOf("b", "a", "c"), PullRequestChecks.ordered(failing.checks).map { it.title })
        assertEquals("Timed out", PullRequestChecks.label(PullRequestCheckOutcome.Failed, "TIMED_OUT"))
    }
}
