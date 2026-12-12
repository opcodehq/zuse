import Foundation
import Testing

@testable import ZuseCore

// Payloads shaped exactly like the engine's serde output (`crates/protocol/src/entities.rs`):
// a `ChangeRequestPage` from `ListChangeRequestPage`, and a `ChangeRequestDetail` from
// `GetChangeRequest`, which re-serializes every field with its default.

private let head = String(repeating: "a", count: 40)
private let base = String(repeating: "b", count: 40)

private let pageJSON = """
  {"items":[
    {"provider":"github","author":{"login":"maya","avatarUrl":"https://avatars.githubusercontent.com/u/1"},
     "repository":"acme/widgets","headRefOid":"\(head)","ci":{"state":"passed","totalCount":8},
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

private let detailJSON = """
  {"title":"Preview HTML files from the remote computer","body":"Fixes the **preview**.",
   "url":"https://github.com/acme/widgets/pull/370","number":370,
   "author":{"login":"maya","avatarUrl":"https://avatars.githubusercontent.com/u/1"},
   "baseRefName":"main","baseRefOid":"\(base)","headRefName":"maya/html-preview","headRefOid":"\(head)",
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
       "diffHunk":"@@ -458,3 +458,6 @@ impl Preview {\\n     let a = 1;\\n     let b = 2;\\n+    let fetch = 3;\\n+    let reply = 4;\\n+    send();\\n     done();"},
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
   "commits":[{"oid":"\(head)","messageHeadline":"Serve UTF-8","authoredDate":"2026-11-26T10:12:00Z",
     "committedDate":"2026-11-26T10:12:00Z","authors":[{"login":"maya","name":"Maya"}],"additions":10,"deletions":2}],
   "viewerLogin":"maya"}
  """

private func decode<T: Decodable>(_ type: T.Type, _ json: String) throws -> T {
  try JSONDecoder().decode(type, from: Data(json.utf8))
}

/// Records writes and replays scripted replies, like the engine would.
private actor FakeEngine {
  var calls: [(String, [String: JSONValue])] = []
  var replies: [Result<JSONValue, ClientError>]
  init(_ replies: [Result<JSONValue, ClientError>]) { self.replies = replies }
  func call(_ method: String, _ payload: [String: JSONValue]) throws -> JSONValue {
    calls.append((method, payload))
    return try replies.removeFirst().get()
  }
}

@Test func mergesArePinnedToTheHeadOnScreen() async throws {
  let link = try #require(PullRequestLink("https://github.com/acme/widgets/pull/370"))
  let request = try PullRequestCommands.update(link, .merge(.squash), head: head)
  #expect(request.method == "UpdateChangeRequestAtHead")
  #expect(
    request.payload == [
      "url": .string(link.url), "headRefOid": .string(head),
      "update": .object(["kind": .string("merge"), "method": .string("squash")]),
    ])
  #expect(throws: ClientError.self) {
    try PullRequestCommands.update(link, .merge(.rebase), head: "")
  }
  let auto = try PullRequestCommands.update(link, .enableAutoMerge(.merge), head: head)
  #expect(auto.method == "UpdateChangeRequestAtHead")
  #expect(auto.payload["update"]?["kind"] == .string("enableAutoMerge"))
  let ready = try PullRequestCommands.update(link, .markReady, head: "")
  #expect(ready.method == "UpdateChangeRequest" && ready.payload["headRefOid"] == nil)
  #expect(ready.payload["update"] == .object(["kind": .string("markReady")]))

  let engine = FakeEngine([
    .success(.object(["refusal": .null])),
    .success(
      .object(["refusal": .string("Merge method squash is not allowed on this repository")])),
  ])
  let done = try await PullRequestCommands.send(request) { try await engine.call($0, $1) }
  #expect(done == nil)
  let refused = try await PullRequestCommands.send(request) { try await engine.call($0, $1) }
  #expect(refused == "Merge method squash is not allowed on this repository")
  #expect(await engine.calls.count == 2)
}

@Test func githubFallbackOnlyForPortableReads() throws {
  let link = try #require(PullRequestLink("https://github.com/acme/widgets/pull/370"))
  let page = try PullRequestCommands.listPage(
    repository: link.repository, filter: .reviewing, after: "cursor")
  let diff = PullRequestCommands.diff(link, head: head, base: base)
  for read in [page, PullRequestCommands.detail(link), diff] {
    let body = try #require(read.githubReadBody)
    #expect(body["method"].string == read.method)
    #expect(body["payload"] == .object(read.payload))
  }
  let comment = try PullRequestCommands.comment(link, body: "Looks good")
  let merge = try PullRequestCommands.update(link, .merge(.merge), head: head)
  for local in [
    comment, merge, PullRequestCommands.diff(link), PullRequestCommands.watch(link),
    PullRequestCommands.repository(cwd: "/private/path"),
  ] {
    #expect(local.githubReadBody == nil)
  }
}

@Test func writesAreNeverRetried() async throws {
  let link = try #require(PullRequestLink("https://github.com/acme/widgets/pull/370"))
  let engine = FakeEngine([.failure(ClientError("The request timed out."))])
  let request = try PullRequestCommands.update(link, .merge(.merge), head: head)
  await #expect(throws: ClientError.self) {
    _ = try await PullRequestCommands.send(request) { try await engine.call($0, $1) }
  }
  #expect(await engine.calls.count == 1)
}

private let samplePatch = """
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
  \\ No newline at end of file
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
