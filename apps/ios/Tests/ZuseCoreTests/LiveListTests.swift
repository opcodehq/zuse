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

  @Test func readsShareOneWatchAndStayCurrent() async throws {
    let host = ListHost()
    let client = RPCClient(transport: host.transport, canonical: true)
    try await client.connect()
    async let first = client.chats.rows()
    let watch = await host.nextWatch()
    #expect(watch["method"].string == "WatchChats")
    #expect(watch["params"]["delta"].bool)
    try host.send(#"{"reset":[{"id":"a","title":"One"}],"count":1}"#, to: watch)
    #expect(try await first.count == 1)
    #expect(try await client.chats.row("a")?["title"].string == "One")
    #expect(try await client.chats.row("b") == nil)
    try host.send(#"{"upsert":[{"id":"b","title":"Two"}],"count":2}"#, to: watch)
    #expect(await client.chats.wait { rows in rows.contains { $0["id"].string == "b" } })
    #expect(try await client.chats.row("b")?["title"].string == "Two")
    #expect(await host.opened.count == 1)
    await client.close()
  }

  @Test func aFrameThatDoesNotFitReadsTheListAgain() async throws {
    let host = ListHost()
    let client = RPCClient(transport: host.transport, canonical: true)
    try await client.connect()
    let updates = await client.chats.updates()
    let first = await host.nextWatch()
    try host.send(#"{"reset":[{"id":"a"}],"count":1}"#, to: first)
    var iterator = updates.makeAsyncIterator()
    #expect(try await iterator.next()?.count == 1)
    try host.send(#"{"count":9}"#, to: first)
    let second = await host.nextWatch()
    try host.send(#"{"reset":[{"id":"a"},{"id":"b"}],"count":2}"#, to: second)
    #expect(try await iterator.next()?.count == 2)
    await client.close()
  }

  @Test func aLostConnectionFailsReadersInsteadOfServingOldRows() async throws {
    let host = ListHost()
    let client = RPCClient(transport: host.transport, canonical: true)
    try await client.connect()
    async let first = client.chats.rows()
    let watch = await host.nextWatch()
    try host.send(#"{"reset":[{"id":"a"}],"count":1}"#, to: watch)
    _ = try await first
    let updates = await client.chats.updates()
    host.drop()
    await #expect(throws: (any Error).self) { for try await _ in updates {} }
    await #expect(throws: (any Error).self) { _ = try await client.chats.rows() }
  }

  @Test func waitingForAChangeThatNeverArrivesGivesUp() async throws {
    let host = ListHost()
    let client = RPCClient(transport: host.transport, canonical: true)
    try await client.connect()
    async let shown = client.chats.wait(within: .milliseconds(50)) { _ in false }
    let watch = await host.nextWatch()
    try host.send(#"{"reset":[],"count":0}"#, to: watch)
    #expect(await shown == false)
    await client.close()
  }

  @Test func jsonReadsTheSameAsTheDecoder() throws {
    let text =
      #"{"t":true,"f":false,"n":null,"i":1,"z":0,"d":1.5,"big":1765000000000,"s":"本🦀 \"q\"","a":[1,[],{}]}"#
    #expect(
      try JSONValue(json: Data(text.utf8))
        == JSONDecoder().decode(JSONValue.self, from: Data(text.utf8)))
    #expect(try JSONValue(json: Data("null".utf8)) == .null)
    #expect(throws: (any Error).self) { try JSONValue(json: Data("{oops".utf8)) }
  }
}

@Suite struct TranscriptWindowTests {
  private func entry(_ id: String, _ text: String = "hi", status: String = "complete") -> String {
    #"{"id":"\#(id)","role":"assistant","parts":[{"id":"t","kind":"text","text":"\#(text)"}],"createdAt":1765000000000,"deviceId":"host","status":"\#(status)"}"#
  }
  private func ids(_ transcript: CanonicalTranscript) -> [String] {
    transcript.messages(sessionID: "chat").map(\.id)
  }

  @Test func aChatOpensOnItsLatestMessagesAndLoadsEarlierOnes() throws {
    var chat = CanonicalTranscript()
    let opening = chat.watch("chat")
    #expect(opening["tailLimit"]?.int == 32)
    #expect(opening["tailBytes"]?.int == 65536)
    #expect(opening["tailAnchor"] == .null)
    #expect(opening["resume"] == .null)
    try chat.apply(
      json(
        #"{"reset":[\#(entry("c")),\#(entry("d"))],"historyHasMore":true,"historyNextAnchor":"a"}"#)
    )
    #expect(chat.hasEarlier)
    // Ordinary live updates leave paging alone.
    try chat.apply(
      json(#"{"upsert":[{"after":"d","entry":\#(entry("e"))}],"append":[],"remove":[],"count":3}"#))
    #expect(chat.hasEarlier)
    let earlier = chat.watch("chat", earlier: true, resume: .object(["first": .string("c")]))
    #expect(earlier["tailAnchor"]?.string == "a")
    // The host confirms the rest and sends only what comes before it.
    try chat.apply(
      json(
        #"{"upsert":[{"after":null,"entry":\#(entry("a"))},{"after":"a","entry":\#(entry("b"))}],"append":[],"remove":[],"count":5,"historyResumed":true,"historyHasMore":false,"historyNextAnchor":null}"#
      ))
    #expect(ids(chat) == ["a:t", "b:t", "c:t", "d:t", "e:t"])
    #expect(!chat.hasEarlier)
    // Coming back asks for the same stretch of the chat.
    #expect(chat.watch("chat")["tailAnchor"]?.string == "a")
  }

  @Test func comingBackReplacesOnlyAReplyThatMovedOn() throws {
    var chat = CanonicalTranscript()
    _ = chat.watch("chat")
    try chat.apply(
      json(#"{"reset":[\#(entry("a")),\#(entry("b", "par", status: "streaming"))]}"#))
    // The unfinished reply isn't offered, so it can't cost resending the rest.
    #expect(chat.resumableEntries?.compactMap { $0["id"].string } == ["a"])
    _ = chat.watch("chat", resume: .object(["first": .string("a")]))
    try chat.apply(
      json(
        #"{"upsert":[{"after":"a","entry":\#(entry("b", "partial, done"))},{"after":"b","entry":\#(entry("c"))}],"count":3,"historyResumed":true,"historyHasMore":true,"historyNextAnchor":"z"}"#
      ))
    let messages = chat.messages(sessionID: "chat")
    #expect(messages.map(\.id) == ["a:t", "b:t", "c:t"])
    #expect(messages[1].text == "partial, done")
    #expect(chat.hasEarlier)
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
    @Test func theHintCoversWhatTheHostWillCheck() async throws {
      let entries = [json(entry("a")), json(entry("b", "本🦀"))]
      let hint = await TranscriptResume.hint(for: entries)
      #expect(hint?["first"].string == "a")
      #expect(hint?["count"].int == 2)
      #expect(hint?["sha256"].string?.count == 64)
      #expect(await TranscriptResume.hint(for: [json(#"{"id":"unreadable"}"#)]) == nil)
    }
  #endif
}
