import Foundation
import Testing

@testable import ZuseCore

// MARK: - Legacy records

private func legacy(
  _ id: String, _ kind: String, role: String = "assistant", item: String? = nil,
  parent: String? = nil, text: String = ""
) -> ChatMessage {
  var content: [String: JSONValue] = ["_tag": .string(kind), "text": .string(text)]
  if let item { content["itemId"] = .string(item) }
  if let parent { content["parentItemId"] = .string(parent) }
  return ChatMessage(
    id: id, sessionId: "session", role: role, content: .object(content),
    createdAt: "2026-10-18T00:00:00Z")
}

private func activity(_ items: [TimelineItem]) -> TimelineActivity? {
  for item in items { if case .activity(let value) = item { return value } }
  return nil
}
private func reply(_ items: [TimelineItem]) -> TimelineReply? {
  for item in items.reversed() { if case .reply(let value) = item { return value } }
  return nil
}
private func footer(_ items: [TimelineItem]) -> TimelineFooter? {
  for item in items { if case .footer(let value) = item { return value } }
  return nil
}
private func users(_ items: [TimelineItem]) -> [TimelineUser] {
  items.compactMap { if case .user(let value) = $0 { value } else { nil } }
}

@Test func legacyToolOutputPairsByItemAndKeepsProgressOutsideActivity() {
  let items = ChatTimeline.project([
    legacy("ask", "user", role: "user", text: "Check it"),
    legacy("intro", "assistant", text: "Looking."),
    legacy("read", "tool_use", item: "a"), legacy("run", "tool_use", item: "b"),
    legacy("out-b", "tool_result", item: "b"), legacy("out-a", "tool_result", item: "a"),
    legacy("answer", "assistant", text: "All good."),
    legacy("usage", "usage"),
  ])
  #expect(items.map(\.id) == ["ask", "intro:reply", "ask:activity", "answer:reply", "ask:footer"])
  let work = activity(items)
  #expect(work?.steps.map(\.id) == ["read", "run"])
  #expect(work?.steps.map(\.kind) == [.tool, .tool])
  #expect(work?.steps[0].result?.id == "out-a")
  #expect(work?.steps[1].result?.id == "out-b")
  #expect(reply(items)?.text == "All good.")
}

@Test func windowStartsAtATurnSoRowsKeepTheirIdentityAsItGrows() {
  let messages = [
    legacy("ask-1", "user", role: "user", text: "First"),
    legacy("a", "assistant", text: "One."),
    legacy("ask-2", "user", role: "user", text: "Second"),
    legacy("call", "tool_use", item: "x"), legacy("out", "tool_result", item: "x"),
    legacy("b", "assistant", text: "Two."), legacy("c", "assistant", text: "Three."),
  ]
  // The newest messages are mid-turn; the page reaches back to that turn's question.
  let start = ChatTimeline.pageStart(messages, before: messages.count, size: 150)
  #expect(start == 2)
  let windowed = ChatTimeline.project(Array(messages[start...]))
  let full = ChatTimeline.project(messages)
  #expect(windowed.map(\.id) == Array(full.map(\.id).suffix(windowed.count)))
  #expect(activity(windowed)?.steps.first?.result?.id == "out")
  // The page before it, and everything when it all fits.
  #expect(ChatTimeline.pageStart(messages, before: start, size: 150) == 0)
  #expect(ChatTimeline.pageStart(messages, before: messages.count, size: 10_000) == 0)
}

@Test func legacyOutputScopedToAnotherParentStaysUnpaired() {
  let items = ChatTimeline.project([
    legacy("call", "tool_use", item: "a", parent: "one"),
    legacy("other", "tool_result", item: "a", parent: "two"),
  ])
  let work = activity(items)
  #expect(work?.steps.map(\.id) == ["call", "other"])
  #expect(work?.steps[0].result == nil)
}

@Test func streamedOutputKeepsTheRowIdentity() {
  let ask = legacy("ask", "user", role: "user", text: "Go")
  let call = legacy("call", "tool_use", item: "a")
  let before = ChatTimeline.project([ask, call], running: true)
  let after = ChatTimeline.project(
    [ask, call, legacy("out", "tool_result", item: "a", text: "done")], running: true)
  #expect(before.map(\.id) == after.map(\.id))
  #expect(before != after)
  #expect(activity(before)?.steps[0].running == true)
  #expect(activity(after)?.steps[0].running == false)
}

@Test func legacyUserAttachmentsAndGeneratedUISurvive() {
  var rich = legacy("rich", "user_rich", role: "user", text: "Look")
  rich.content = rich.content.setting(
    "attachments",
    to: .array([
      .object([
        "id": .string("att-1"), "mimeType": .string("image/png"),
        "originalName": .string("screen.png"),
      ])
    ]))
  let items = ChatTimeline.project([rich, legacy("spec", "ui_spec")])
  #expect(users(items).first?.attachments.first?.isImage == true)
  #expect(items.last == .detail(legacy("spec", "ui_spec")))
}

// MARK: - Canonical entries

private func entry(
  _ id: String, _ role: String, _ parts: [JSONValue], status: String = "complete",
  duration: Int? = nil, created: Int = 1_795_765_131_000
) -> JSONValue {
  var value: [String: JSONValue] = [
    "id": .string(id), "role": .string(role), "parts": .array(parts),
    "createdAt": .number(Double(created)), "deviceId": .string("device"),
    "status": .string(status),
  ]
  if let duration { value["durationMs"] = .number(Double(duration)) }
  return .object(value)
}
private func part(_ id: String, _ kind: String, _ fields: [String: JSONValue] = [:]) -> JSONValue {
  var value = fields
  value["id"] = .string(id)
  value["kind"] = .string(kind)
  return .object(value)
}
private func exec(_ id: String, _ command: String, resolved: Bool = true, error: Bool = false)
  -> JSONValue
{
  part(
    id, "tool",
    [
      "call": .object(["kind": .string("exec"), "command": .string(command)]),
      "resolved": .bool(resolved), "isError": .bool(error),
      "outputRef": .string("chat/\(id)"), "outputBytes": .number(440),
    ])
}
private func project(_ entries: [JSONValue], running: Bool = false) throws -> [TimelineItem] {
  var fold = CanonicalTranscript()
  try fold.apply(.object(["reset": .array(entries)]))
  return ChatTimeline.project(fold.messages(sessionID: "chat"), running: running)
}

/// The shape a real Claude Code run produced through `WatchDocMessages` (anonymized).
@Test func canonicalRunBecomesBubbleActivityAndReply() throws {
  let items = try project([
    entry(
      "u1", "user",
      [
        part("t0", "text", ["text": .string("List the files and add a line to README.md.")]),
        part(
          "agent-context", "agentContext",
          [
            "agent": .object(["harness": .string("claude-code"), "model": .string("claude-x-5")]),
            "previousAgent": .null,
          ]),
      ]),
    entry(
      "a1", "assistant",
      [
        exec("tool-1", "ls -la; cat README.md"),
        exec("tool-2", "printf 'line' >> README.md"),
        part("t2", "text", ["text": .string("Done.\n\n| File | Change |\n|---|---|\n| a | b |")]),
      ], duration: 13_229),
  ])
  #expect(items.map(\.id) == ["u1:t0", "u1:t0:activity", "a1:t2:reply", "u1:t0:footer"])
  #expect(users(items).first?.text == "List the files and add a line to README.md.")
  let work = try #require(activity(items))
  #expect(!work.live)
  #expect(work.title == "Ran 2 commands")
  let end = try #require(footer(items))
  #expect(end.worked == "Worked for 13s")
  #expect(end.text.hasPrefix("Done."))
  #expect(end.changes.isEmpty)
  #expect(work.steps.map(\.tool.label) == ["Ran", "Ran"])
  #expect(work.steps[0].outputRef == "chat/tool-1")
  #expect(work.steps[0].outputBytes == 440)
  #expect(reply(items)?.text.hasPrefix("Done.") == true)
  #expect(reply(items)?.streaming == false)
}

@Test func reasoningAndToolsFormSeparateGroupsAroundMarkdownProgress() throws {
  let items = try project([
    entry("u1", "user", [part("t", "text", ["text": .string("Fix it")])]),
    entry(
      "a1", "assistant",
      [
        part("r1", "reasoning", ["text": .string("Consider the parser.")]),
        part("r-empty", "reasoning", ["text": .string("  ")]),
        part("n1", "text", ["text": .string("Let me look.")]),
        part(
          "e1", "tool",
          [
            "call": .object(["kind": .string("editFile"), "path": .string("src/a.rs")]),
            "resolved": .bool(true), "isError": .bool(false),
            "diffStats": .array([
              .object([
                "path": .string("src/a.rs"), "additions": .number(3), "deletions": .number(1),
              ])
            ]),
          ]),
        part("t2", "text", ["text": .string("Fixed the parser.")]),
        part("err", "error", ["message": .string("Rate limited")]),
      ], duration: 65_000),
  ])
  let work = try #require(activity(items))
  #expect(work.steps.map(\.kind) == [.thinking])
  let groups = items.compactMap { if case .activity(let group) = $0 { group } else { nil } }
  #expect(groups.count == 2)
  #expect(groups[1].steps.map(\.kind) == [.tool])
  #expect(groups[1].steps[0].additions == 3 && groups[1].steps[0].deletions == 1)
  #expect(groups[1].title == "Edited a.rs")
  #expect(
    items.map(\.id) == [
      "u1:t", "u1:t:activity", "a1:n1:reply", "a1:e1:activity", "a1:t2:reply", "a1:err",
      "u1:t:footer",
    ])
  #expect(reply(items)?.text == "Fixed the parser.")
  guard case .notice(let notice) = items[items.count - 2] else {
    Issue.record("Expected the error after the reply")
    return
  }
  #expect(notice.kind == .error && notice.title == "Rate limited")
  // The turn closes with its timing and the files it changed.
  let end = try #require(footer(items))
  #expect(items.last?.id == end.id)
  #expect(end.worked == "Worked for 1m 5s")
  #expect(end.changes == [TimelineDiffStat(path: "src/a.rs", additions: 3, deletions: 1)])
}

@Test func interruptedTurnDoesNotLeaveItsToolRunning() throws {
  let items = try project(
    [
      entry("u1", "user", [part("t", "text", ["text": .string("Test it")])]),
      entry("a1", "assistant", [exec("cut", "swift test", resolved: false)], status: "done"),
    ])
  let work = try #require(activity(items))
  #expect(!work.live)
  #expect(work.steps.last?.running == false)
  #expect(work.steps.last?.tool.label != "Running")
}

@Test func runningTurnStreamsTheReplyAndNamesTheCurrentStep() throws {
  let user = entry("u1", "user", [part("t", "text", ["text": .string("Test it")])])
  let waiting = try project([user], running: true)
  #expect(waiting.map(\.id) == ["u1:t", "u1:t:waiting"])

  let items = try project(
    [
      user,
      entry(
        "a1", "assistant",
        [
          exec("done", "swift build"),
          exec("live", "swift test", resolved: false),
        ], status: "streaming"),
    ])
  let work = try #require(activity(items))
  #expect(work.live)
  #expect(work.title == "Running swift test")
  #expect(work.steps.last?.running == true)
  #expect(work.steps.last?.tool.label == "Running")
  #expect(footer(items) == nil)

  let streaming = try project(
    [
      user,
      entry(
        "a1", "assistant",
        [exec("done", "swift build"), part("t", "text", ["text": .string("All tests")])],
        status: "streaming"),
    ])
  #expect(reply(streaming)?.streaming == true)
  #expect(reply(streaming)?.text == "All tests")
}

@Test func userAttachmentsComeFromTheTrailerAndImageParts() throws {
  let items = try project([
    entry(
      "u1", "user",
      [
        part(
          "t", "text",
          [
            "text": .string(
              "What is this?\n\nAttached images (local files — open them to view):\n- /uploads/0a1b2c3d-cat photo.png\n- /uploads/notes.md"
            )
          ]),
        part(
          "i", "image",
          [
            "path": .string("/uploads/shot.jpg"), "name": .string("shot.jpg"),
            "mimeType": .string("image/jpeg"),
          ]),
      ])
  ])
  let user = try #require(users(items).first)
  #expect(users(items).count == 1)
  #expect(user.text == "What is this?")
  #expect(user.attachments.map(\.name) == ["cat photo.png", "notes.md", "shot.jpg"])
  #expect(user.attachments.map(\.isImage) == [true, false, true])
  #expect(user.attachments[0].id == "/uploads/0a1b2c3d-cat photo.png")
}

@Test func transportOnlyPromptsHideAndProseTrailersStay() {
  let (hidden, files) = TimelineAttachment.split(
    "Please review the attached files.\n\nAttached images (local files — open them to view):\n- /u/a.png"
  )
  #expect(hidden.isEmpty && files.count == 1)
  let prose = "Notes\n\nAttached images (local files — see):\nnot a list"
  #expect(TimelineAttachment.split(prose).0 == prose)
}

@Test func savedCLIImageNotesDrawNoUserBubble() {
  let note =
    "[Image: original 1290x2796, displayed at 923x2000. Multiply coordinates by 1.40 to map to original image.]"
  let items = ChatTimeline.project([
    legacy("ask", "user", role: "user", text: "Check the screen"),
    legacy("note", "user", role: "user", text: note),
    legacy("source", "user", role: "user", text: "[Image source: /tmp/a.png]"),
    legacy("steer", "user", role: "user", text: "[Image: source: /tmp/a.png]\n\nfix the header"),
  ])
  #expect(users(items).map(\.id) == ["ask", "steer"])
  #expect(ChatTimeline.isImageNote("[Image: the logo]") == false)
}

@Test func agentChangesForksAndSubagentsAreNamed() throws {
  let items = try project([
    entry(
      "f", "system",
      [part("fork", "fork", ["sourceChatId": .string("c"), "sourceTitle": .string("Old chat")])]),
    entry(
      "u1", "user",
      [
        part(
          "ctx", "agentContext",
          [
            "agent": .object([
              "harness": .string("codex"), "model": .string("gpt-5-codex"),
            ]),
            "previousAgent": .object([
              "harness": .string("claude-code"), "model": .string("claude-sonnet-4-5-20250929"),
            ]),
          ]),
        part("t", "text", ["text": .string("Continue")]),
      ]),
    entry(
      "a1", "assistant",
      [
        part(
          "spawn", "tool",
          [
            "call": .object(["kind": .string("unknown"), "name": .string("Agent: scan repo")]),
            "resolved": .bool(true), "isError": .bool(false),
            "subagentStatus": .string("running"), "subagentTail": .string("Reading\n files"),
            "subagentRef": .string("doc-1"),
          ])
      ], status: "streaming"),
  ])
  let notices = items.compactMap { if case .notice(let n) = $0 { n } else { nil } }
  #expect(notices.map(\.kind) == [.fork, .modelSwitch])
  #expect(notices[0].detail == "Old chat")
  #expect(notices[1].title == "Switched from Sonnet 4.5 to GPT-5 Codex")
  let step = try #require(activity(items)?.steps.first)
  #expect(
    step.subagent == TimelineSubagent(status: .running, tail: "Reading files", reference: "doc-1"))
  #expect(step.running)
  #expect(step.tool.detail == "scan repo")
}

@Test func timedTextOnlyTurnStillShowsHowLongItWorked() throws {
  let items = try project([
    entry("u1", "user", [part("t", "text", ["text": .string("Hi")])]),
    entry("a1", "assistant", [part("t", "text", ["text": .string("Hello")])], duration: 900),
  ])
  #expect(activity(items) == nil)
  #expect(footer(items)?.worked == "Worked for 1s")
  #expect(footer(items)?.text == "Hello")
}

@Test func textDiffShowsChangesWithContext() {
  let lines = TextDiff.lines(
    old: "a\nb\nc\nd\ne\nf\ng", new: "a\nb\nc\nD\ne\nf\ng", context: 1)
  #expect(lines.map(\.kind) == [.context, .deletion, .addition, .context])
  #expect(lines.filter { $0.kind == .addition }.map(\.text) == ["D"])
  #expect(TextDiff.lines(old: "", new: "x\ny").map(\.kind) == [.addition, .addition])
}

@Test func legacyProgressInterleavesGroupsWithoutDuplicatingDelayedResults() {
  let items = ChatTimeline.project([
    legacy("ask", "user", role: "user", text: "Inspect"),
    legacy("intro", "assistant", text: "**First**, inspect."),
    legacy("a", "tool_use", item: "a"),
    legacy("middle", "assistant", text: "Now run the check."),
    legacy("out-a", "tool_result", item: "a"),
    legacy("b", "tool_use", item: "b"),
    legacy("out-b", "tool_result", item: "b"),
    legacy("answer", "assistant", text: "Finished."),
    legacy("answer-more", "assistant", text: "Everything passed."),
  ])
  #expect(
    items.map(\.id) == [
      "ask", "intro:reply", "ask:activity", "middle:reply", "b:activity", "answer:reply",
      "ask:footer",
    ])
  let groups = items.compactMap { if case .activity(let group) = $0 { group } else { nil } }
  #expect(groups.map { $0.steps.map(\.id) } == [["a"], ["b"]])
  #expect(groups.map { $0.steps.first?.result?.id } == ["out-a", "out-b"])
  #expect(groups.allSatisfy { !$0.live && !$0.steps.contains { $0.kind == .narration } })
  #expect(footer(items)?.text == "Finished.\n\nEverything passed.")
  #expect(Set(items.map(\.id)).count == items.count)
}

@Test func legacyStreamingProgressKeepsIdentityWhenToolsAndAnswerArrive() {
  let intro = legacy("intro", "assistant", text: "Starting **here**.")
  let call = legacy("call", "tool_use", item: "call")
  let middle = legacy("middle", "assistant", text: "Next check.")
  let next = legacy("next", "tool_use", item: "next")
  let before = ChatTimeline.project([intro], running: true)
  let during = ChatTimeline.project([intro, call], running: true)
  let between = ChatTimeline.project([intro, call, middle], running: true)
  let after = ChatTimeline.project([intro, call, middle, next], running: true)
  #expect(before.first?.id == during.first?.id)
  #expect(before.first?.id == after.first?.id)
  #expect(reply(before)?.streaming == true)
  #expect(reply(during)?.streaming == false)
  #expect(reply(between)?.id == "middle:reply")
  #expect(reply(between)?.streaming == true)
  #expect(activity(between)?.replying == true)
  let groups = after.compactMap { if case .activity(let group) = $0 { group } else { nil } }
  #expect(groups.map(\.live) == [true, true])
  #expect(groups[0].steps[0].running == true)
  #expect(groups[1].steps[0].running == true)
  #expect(groups[0].id == activity(during)?.id)
  #expect(after.map(\.id) == ["intro:reply", "intro:activity", "middle:reply", "next:activity"])
  #expect(footer(after) == nil)

  let settled = ChatTimeline.project([intro, call, middle, next])
  // A progress-only turn has no answer to copy.
  #expect(footer(settled) == nil)
}

@Test func canonicalStreamingProgressStaysVisibleAcrossToolAndTextUpdates() throws {
  let user = entry("u", "user", [part("prompt", "text", ["text": .string("Check")])])
  let intro = part("intro", "text", ["text": .string("I'll inspect **both** paths.")])
  let middle = part("middle", "text", ["text": .string("The first check passed.")])
  let first = try project([
    user, entry("a", "assistant", [intro], status: "streaming"),
  ])
  let tools = try project([
    user, entry("a", "assistant", [intro, exec("one", "ls")], status: "streaming"),
  ])
  let between = try project([
    user, entry("a", "assistant", [intro, exec("one", "ls"), middle], status: "streaming"),
  ])
  let working = try project([
    user,
    entry(
      "a", "assistant",
      [
        intro, exec("one", "ls"), middle,
        exec("two", "pwd", resolved: false),
      ], status: "streaming"),
  ])
  let answer = part("answer", "text", ["text": .string("All done.")])
  let completed = try project([
    user,
    entry(
      "a", "assistant",
      [
        intro, exec("one", "ls"), middle,
        exec("two", "pwd"), answer,
      ], duration: 2400),
  ])
  #expect(reply(first)?.id == "a:intro:reply")
  #expect(reply(tools)?.id == reply(first)?.id)
  #expect(reply(tools)?.streaming == false)
  #expect(reply(between)?.streaming == true)
  #expect(activity(between)?.liveTitle == "Writing…")
  #expect(working.map(\.id) == Array(completed.map(\.id).prefix(working.count)))
  let groups = completed.compactMap { if case .activity(let group) = $0 { group } else { nil } }
  #expect(groups.map(\.toolCount) == [1, 1])
  #expect(groups.last?.durationMs == 2400)
  #expect(footer(completed)?.durationMs == 2400)
  #expect(footer(completed)?.text == "All done.")
  #expect(reply(completed)?.streaming == false)
  #expect(Set(completed.map(\.id)).count == completed.count)
}

@Test func footerCombinesChangesAndTimingAcrossActivityGroups() throws {
  func edit(_ id: String, added: Int) -> JSONValue {
    part(
      id, "tool",
      [
        "call": .object(["kind": .string("editFile"), "path": .string("file.txt")]),
        "resolved": .bool(true),
        "diffStats": .array([
          .object([
            "path": .string("file.txt"), "additions": .number(Double(added)),
            "deletions": .number(1),
          ])
        ]),
      ])
  }
  let items = try project([
    entry("u", "user", [part("prompt", "text", ["text": .string("Edit")])]),
    entry(
      "a", "assistant",
      [
        edit("one", added: 2),
        part("progress", "text", ["text": .string("One more change.")]),
      ], duration: 1000),
    entry(
      "b", "assistant",
      [
        edit("two", added: 3),
        part("answer", "text", ["text": .string("Done.")]),
      ], duration: 2000),
  ])
  #expect(footer(items)?.text == "Done.")
  #expect(footer(items)?.durationMs == 3000)
  #expect(
    footer(items)?.changes == [TimelineDiffStat(path: "file.txt", additions: 5, deletions: 2)])
}

@Test func delayedToolResultSettlesOnlyItsActivityGroup() {
  let first = legacy("first", "tool_use", item: "first")
  let progress = legacy("progress", "assistant", text: "Another check is running.")
  let second = legacy("second", "tool_use", item: "second")
  let result = legacy("first-result", "tool_result", item: "first")
  let items = ChatTimeline.project([first, progress, second, result], running: true)
  let groups = items.compactMap { if case .activity(let group) = $0 { group } else { nil } }
  #expect(groups.map(\.live) == [false, true])
  #expect(groups[0].steps[0].running == false)
  #expect(groups[0].steps[0].result?.id == "first-result")
  #expect(groups[1].steps[0].running == true)
}

@Test func stepsLoadedInShortReadTheSameAndOpenInFull() throws {
  var transcript = CanonicalTranscript()
  let parameters = transcript.watch("chat")
  #expect(parameters["summarizeSteps"]?.bool == true)
  func tool(_ extra: String) -> String {
    #"{"kind":"tool","id":"run","resolved":true,"isError":false,"call":{"kind":"exec","command":"make"}\#(extra)}"#
  }
  func frame(_ flag: String) throws -> JSONValue {
    try JSONDecoder().decode(
      JSONValue.self,
      from: Data(
        #"{"reset":[{"id":"u","role":"user","createdAt":1,"parts":[{"kind":"text","id":"t0","text":"Build"}]},{"id":"a","role":"assistant","createdAt":2,"status":"complete","parts":[\#(tool("")),{"kind":"tool","id":"edit","resolved":true,"diffRef":"chat/edit.diff","diffStats":[{"path":"/a.rs","additions":2,"deletions":1}],"call":{"kind":"editFile","path":"/a.rs"}},{"kind":"text","id":"t","text":"Built."}]}]\#(flag)}"#
          .utf8))
  }
  try transcript.apply(frame(#","stepsSummarized":true"#))
  let items = ChatTimeline.project(transcript.messages(sessionID: "chat"))
  let work = try #require(activity(items))
  #expect(work.title == "Ran 1 command · edited a.rs")
  #expect(footer(items)?.additions == 2)
  let step = work.steps[0]
  #expect(step.summarized && step.output == nil)
  let part = try JSONDecoder().decode(
    JSONValue.self, from: Data(tool(#","output":"ok","outputRef":"chat/run""#).utf8))
  let full = step.detailed(part)
  #expect(!full.summarized && full.id == step.id)
  #expect(full.output?.string == "ok" && full.outputRef == "chat/run")
  #expect(full.invocation == "make")

  // A host that sends steps whole has nothing more to read.
  _ = transcript.watch("chat")
  try transcript.apply(frame(""))
  let whole = activity(ChatTimeline.project(transcript.messages(sessionID: "chat")))
  #expect(whole?.steps.contains(where: \.summarized) == false)
}

@Test func aMessageBeingSentShowsWithoutEndingTheTurnAndThenBecomesTheRealOne() throws {
  let ask = legacy("ask", "user", role: "user", text: "Check it")
  let working = legacy("read", "tool_use", item: "a")
  let pending = PendingMessage(sessionID: "session", text: "Also this")
  let preview = try #require(pending.preview)
  let items = ChatTimeline.project([ask, working], running: true, sending: [preview])
  #expect(activity(items)?.live == true)
  #expect(footer(items) == nil)
  #expect(users(items).map(\.text) == ["Check it", "Also this"])

  var transcript = CanonicalTranscript()
  _ = transcript.watch("session")
  try transcript.apply(
    JSONDecoder().decode(
      JSONValue.self,
      from: Data(
        #"{"reset":[{"id":"\#(pending.messageID)","role":"user","createdAt":1,"parts":[{"kind":"text","id":"t0","text":"Also this"}]}]}"#
          .utf8)))
  let arrived = users(ChatTimeline.project(transcript.messages(sessionID: "session")))
  #expect(arrived.map(\.id) == [preview.id])
  #expect(arrived.map(\.sending) == [false] && users(items).map(\.sending) == [false, true])
  #expect(PendingMessage(sessionID: "session", text: "").preview == nil)
}

@Test func aVeryLongTurnIsShownInPages() {
  let long = String(repeating: "word ", count: 40)
  let messages =
    [legacy("ask", "user", role: "user", text: "Go")]
    + (0..<50).map { legacy("part-\($0)", "assistant", text: long) }
  let start = ChatTimeline.pageStart(messages, before: messages.count, size: 900)
  #expect(start > 0 && messages.count - start < 12)
  #expect(ChatTimeline.pageStart(messages, before: start, size: 900) < start)
}
