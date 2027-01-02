import Foundation
import Testing

@testable import ZuseCore

private func json(_ text: String) throws -> JSONValue {
  try JSONDecoder().decode(JSONValue.self, from: Data(text.utf8))
}
private func message(_ id: String, text: String = "Hello") -> JSONValue {
  .object([
    "id": .string(id), "sessionId": .string("s"), "role": .string("assistant"),
    "content": .object(["_tag": .string("assistant"), "text": .string(text)]),
    "createdAt": .string("2026-10-18T00:00:00Z"),
  ])
}
private func snapshot(_ messages: [JSONValue] = [], version: Int = 0) -> JSONValue {
  .object([
    "kind": .string("snapshot"), "sessionId": .string("s"),
    "throughVersion": .number(Double(version)),
    "cursor": .object(["epoch": .string("epoch"), "version": .number(Double(version))]),
    "projection": .object(["messages": .array(messages), "status": .string("idle")]),
  ])
}
private func event(_ version: Int, _ value: JSONValue) -> JSONValue {
  .object([
    "kind": .string("event"), "sessionId": .string("s"), "streamVersion": .number(Double(version)),
    "event": value,
  ])
}
@Test func gapDoesNotAdvanceCursor() throws {
  var transcript = Transcript()
  try transcript.apply(snapshot(), sessionID: "s")
  #expect(throws: ClientError.self) {
    try transcript.apply(event(2, .object(["_tag": .string("Noop")])), sessionID: "s")
  }
  #expect(transcript.version == 0)
}
@Test func rejectsCrossSessionAndReset() throws {
  var transcript = Transcript()
  #expect(throws: ClientError.self) { try transcript.apply(snapshot(), sessionID: "another") }
  #expect(throws: ClientError.self) {
    try transcript.apply(json("{\"kind\":\"reset-required\",\"sessionId\":\"s\"}"), sessionID: "s")
  }
}
@Test func rollbackRemovesOnlySelectedMessages() throws {
  var transcript = Transcript()
  try transcript.apply(snapshot([message("a"), message("b")]), sessionID: "s")
  try transcript.apply(
    event(
      1,
      .object([
        "_tag": .string("TranscriptRolledBack"), "removedMessageIds": .array([.string("a")]),
      ])), sessionID: "s")
  #expect(transcript.messages.map(\.id) == ["b"])
}
@Test func malformedHunkDoesNotCrash() {
  let lines = DiffLine.parse("@@ - + @@\n+new")
  #expect(lines.count == 2)
}

@Suite struct CanonicalTranscriptTests {
  @Test func unicodeAppendAndInvalidDeltaAreTransactional() throws {
    var fold = CanonicalTranscript()
    let entry: JSONValue = .object([
      "id": .string("m"), "role": .string("assistant"),
      "parts": .array([
        .object(["id": .string("p"), "kind": .string("text"), "text": .string("hello")])
      ]),
    ])
    try fold.apply(.object(["reset": .array([entry])]))
    try fold.apply(
      .object([
        "append": .array([
          .object([
            "entry": .string("m"), "part": .string("p"), "text": .string("🌍"), "len": .number(9),
          ])
        ]), "count": .number(1),
      ]))
    #expect(fold.messages(sessionID: "chat").first?.text == "hello🌍")
    #expect(throws: ClientError.self) {
      try fold.apply(.object(["remove": .array([.string("m")]), "count": .number(1)]))
    }
    #expect(fold.messages(sessionID: "chat").first?.text == "hello🌍")
    #expect(fold.messages(sessionID: "other").first?.sessionId == "other")
  }
}

@Suite struct GitPatchTests {
}

@Suite struct CanonicalRuntimeTests {
}

@Test func agentsStartedTogetherShareACardApartFromOtherWork() throws {
  func tool(_ id: String, _ name: String, _ status: String? = nil, resolved: Bool = true) -> String
  {
    let call =
      name.hasPrefix("Agent")
      ? #"{"kind":"unknown","name":"\#(name)","input":{"model":"opus"}}"#
      : #"{"kind":"exec","command":"\#(name)"}"#
    let agent = status.map { #","subagentStatus":"\#($0)","subagentRef":"c--sub--\#(id)""# } ?? ""
    return
      #"{"id":"\#(id)","kind":"tool","call":\#(call),"resolved":\#(resolved),"isError":false\#(agent)}"#
  }
  func items(_ parts: [String]) throws -> [TimelineItem] {
    var fold = CanonicalTranscript()
    try fold.apply(
      json(
        #"{"reset":[{"id":"e","role":"assistant","status":"streaming","createdAt":1,"parts":[\#(parts.joined(separator: ","))]}]}"#
      ))
    return ChatTimeline.project(fold.messages(sessionID: "c"))
  }
  let working = try items([
    tool("x", "ls"), tool("a", "Agent: Look at the server", "done"),
    #"{"id":"t","kind":"reasoning","text":"And the app."}"#,
    tool("b", "Agent: Look at the app", "running"), tool("y", "pwd", resolved: false),
  ])
  #expect(InternMotion.current(in: working)?.action == .command)
  #expect(InternMotion.current(in: working)?.label == "Running command")
  #expect(InternMotion.current(in: Array(working.prefix(2)))?.action == .delegating)
  // An Intern's chat says what is finished, not what is still running.
  guard case .activity(let before) = working[0], case .activity(let now) = working[2] else {
    throw ClientError("No work")
  }
  #expect(before.finished == "Ran 1 command" && now.finished == nil)
  let asking = try items([
    #"{"id":"q","kind":"tool","call":{"kind":"unknown","name":"AskUserQuestion"},"resolved":false}"#
  ])
  #expect(InternMotion.current(in: asking)?.label == "Working")
  #expect(working.map(\.id) == ["e:x:activity", "e:a:agents", "e:t:activity"])
  guard case .agents(let card) = working[1] else { throw ClientError("No card") }
  #expect(card.agents.map(\.title) == ["Look at the server", "Look at the app"])
  #expect(card.agents.map(\.status) == [.done, .running])
  #expect(card.agents[1].reference == "c--sub--b")
  #expect(card.title == "1 of 2 agents finished")

  // Once they are all done, the chat's agent is thinking again.
  let done = try items([tool("a", "Agent", "done")])
  guard case .agents(let only) = done[0], case .waiting = done[1] else {
    throw ClientError("Expected a card, then waiting")
  }
  #expect(InternMotion.current(in: done)?.action == .thinking)
  #expect(only.agents.map(\.title) == ["Agent"])
}

@Test func aRunningWorkflowListsItsAgents() throws {
  var fold = CanonicalTranscript()
  try fold.apply(
    json(
      #"""
      {"reset":[{"id":"e","role":"assistant","status":"streaming","createdAt":1,"parts":[
      {"id":"w","kind":"tool","resolved":true,"isError":false,"subagentStatus":"running","call":
      {"kind":"unknown","name":"Workflow","input":{"workflow_name":"review","workflow_progress":
      {"phases":[],"agents":[{"index":1,"label":"bugs","state":"done"},
      {"index":2,"label":"speed","state":"queued"}]}}}}]}]}
      """#))
  guard case .agents(let card) = ChatTimeline.project(fold.messages(sessionID: "c")).first else {
    throw ClientError("No card")
  }
  #expect(card.agents.map(\.title) == ["bugs", "speed"])
  #expect(card.agents.map(\.status) == [.done, .queued])
  #expect(card.title == "review · 1 of 2 agents finished")
}

@Test func internStopsWritingWhenTheReplySettles() throws {
  for status in ["streaming", "complete"] {
    var fold = CanonicalTranscript()
    try fold.apply(
      json(
        #"{"reset":[{"id":"e","role":"assistant","status":"\#(status)","createdAt":1,"parts":[{"id":"p","kind":"text","text":"Hi"}]}]}"#
      ))
    let items = ChatTimeline.project(fold.messages(sessionID: "c"))
    #expect(InternMotion.current(in: items)?.action == (status == "streaming" ? .replying : nil))
  }
}
