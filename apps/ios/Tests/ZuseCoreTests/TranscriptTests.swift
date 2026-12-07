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
