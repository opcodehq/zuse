import Foundation
import Testing

@testable import ZuseCore

private func json(_ text: String) -> JSONValue {
  try! JSONValue(json: Data(text.utf8))
}

/// A host that answers list watches by hand and counts how often each was opened.
private actor ListHost {
  nonisolated let incoming = AsyncThrowingStream<Data, Error>.makeStream()
  private(set) var opened: [JSONValue] = []
  private var waiting: [CheckedContinuation<JSONValue, Never>] = []
  private var unclaimed: [JSONValue] = []

  nonisolated var transport: RPCTransport {
    let incoming = incoming
    return RPCTransport(
      start: {},
      receive: {
        var iterator = incoming.stream.makeAsyncIterator()
        guard let bytes = try await iterator.next() else { throw ClientError("gone") }
        return bytes
      },
      send: { [weak self] bytes in
        let frame = try JSONValue(json: bytes)
        if frame["method"].string == "EngineInfo" {
          incoming.continuation.yield(
            try JSONEncoder().encode(
              JSONValue.object(["id": frame["id"], "ok": .object(["deviceId": .string("host")])])))
        } else if frame["method"].string != nil {
          await self?.record(frame)
        }
      },
      close: { incoming.continuation.finish() })
  }
  private func record(_ frame: JSONValue) {
    opened.append(frame)
    if waiting.isEmpty {
      unclaimed.append(frame)
    } else {
      waiting.removeFirst().resume(returning: frame)
    }
  }
  /// The next watch the client opens.
  func nextWatch() async -> JSONValue {
    if !unclaimed.isEmpty { return unclaimed.removeFirst() }
    return await withCheckedContinuation { waiting.append($0) }
  }
  nonisolated func send(_ item: String, to watch: JSONValue) throws {
    incoming.continuation.yield(
      try JSONEncoder().encode(JSONValue.object(["id": watch["id"], "item": json(item)])))
  }
  nonisolated func drop() { incoming.continuation.finish(throwing: ClientError("socket lost")) }
}

@Suite(.timeLimit(.minutes(1)))
struct LiveListTests {
  @Test func rowsFoldUpdatesOrderAndRemovalAndRejectFramesThatDoNotFit() throws {
    var list = KeyedRows(key: "id")
    try list.apply(json(#"{"reset":[{"id":"a","text":"keep"},{"id":"b"}],"count":2}"#))
    try list.apply(
      json(
        #"{"upsert":[{"id":"c"},{"id":"b","status":"running"}],"order":["c","a","b"],"count":3}"#))
    #expect(list.rows.map { $0["id"].string } == ["c", "a", "b"])
    #expect(list.rows[1]["text"].string == "keep")
    #expect(list.rows[2]["status"].string == "running")
    try list.apply(json(#"{"remove":["b"],"count":2}"#))
    let before = list
    #expect(throws: ClientError.self) { try list.apply(json(#"{"order":["c","c"],"count":2}"#)) }
    #expect(throws: ClientError.self) { try list.apply(json(#"{"count":500}"#)) }
    #expect(throws: ClientError.self) { try list.apply(json(#"{"upsert":[{}],"count":3}"#)) }
    #expect(list == before)
    // Hosts without keyed updates send the whole list each time.
    try list.apply(json(#"[{"id":"legacy"}]"#))
    #expect(list.rows.count == 1)
  }

}

@Suite struct TranscriptWindowTests {
  private func entry(_ id: String, _ text: String = "hi", status: String = "complete") -> String {
    #"{"id":"\#(id)","role":"assistant","parts":[{"id":"t","kind":"text","text":"\#(text)"}],"createdAt":1765000000000,"deviceId":"host","status":"\#(status)"}"#
  }
  private func ids(_ transcript: CanonicalTranscript) -> [String] {
    transcript.messages(sessionID: "chat").map(\.id)
  }

  @Test func anMCPServersViewLeavesItsToolCallAndNoEmptyRow() throws {
    var chat = CanonicalTranscript()
    try chat.apply(
      json(
        #"{"reset":[{"id":"a","role":"assistant","parts":[{"id":"t","kind":"tool","call":{"kind":"mcp"}},{"id":"v","kind":"mcpApp","toolId":"t"}]}]}"#
      ))
    #expect(ids(chat) == ["a:t"])
  }
  @Test func aHostThatCannotResumeStartsAfreshAndUnaskedDeltasAreRefused() throws {
    var chat = CanonicalTranscript()
    _ = chat.watch("chat")
    #expect(throws: ClientError.self) {
      try chat.apply(json(#"{"upsert":[],"count":0,"historyResumed":true}"#))
    }
    try chat.apply(
      json(#"{"reset":[\#(entry("a"))],"historyHasMore":true,"historyNextAnchor":"z"}"#))
    _ = chat.watch("chat", resume: .object([:]))
    #expect(throws: ClientError.self) { try chat.apply(json(#"{"upsert":[],"count":1}"#)) }
    // An older host: the whole chat, with nothing left to page through.
    try chat.apply(json(#"{"reset":[\#(entry("x")),\#(entry("y"))]}"#))
    #expect(ids(chat) == ["x:t", "y:t"])
    #expect(!chat.hasEarlier)
  }

  #if canImport(ZusePairing)
  #endif
}
