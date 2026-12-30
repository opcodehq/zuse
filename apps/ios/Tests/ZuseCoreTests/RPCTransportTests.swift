import Foundation
import Testing

@testable import ZuseCore

#if canImport(CryptoKit)
  import CryptoKit
#else
  import Crypto
#endif

/// Only socket I/O is replaced. Production serialization, request routing, cancellation,
/// timers, gateway handling, backpressure and attachment code all run unchanged.
private actor CanonicalUploadState {
  private var bytes = Data()
  private var sequence = 0
  /// How much the engine takes; engines before files of any size stopped at 32 MB.
  private var limit = Int.max
  private(set) var frames = 0
  func take(atMost bytes: Int) { limit = bytes }
  private var chats: [String: JSONValue] = [:]
  private var createdBranches = Set<String>()
  var failNextCreateChat = false
  var checkoutsMade: Int { createdBranches.count }
  func chat(_ id: String) -> JSONValue? { chats[id] }
  func failCreateChatOnce() { failNextCreateChat = true }
  private var watchingChats: JSONValue?
  /// The chat list as its open watch would next send it.
  func chatsUpdate() -> JSONValue? {
    watchingChats.map { id in .object(["id": id, "item": chatRows]) }
  }
  private var chatRows: JSONValue {
    .array(chats.values.sorted { ($0["id"].string ?? "") < ($1["id"].string ?? "") })
  }
  func respond(_ frame: JSONValue) throws -> JSONValue? {
    let params = frame["params"]
    switch frame["method"].string {
    case "UploadChunk":
      guard params["seq"].int == sequence, let encoded = params["data"].string,
        let data = Data(base64Encoded: encoded)
      else { throw ClientError("Invalid upload sequence") }
      guard bytes.count + data.count <= limit else { throw ClientError("Upload too large") }
      bytes.append(data)
      sequence += 1
      frames = max(frames, encoded.utf8.count)
      return .object(["ok": .bool(true)])
    case "UploadCommit": return .object(["path": .string("/host/uploads/test.bin")])
    case "ReadAttachmentChunk":
      let start = params["offset"].int ?? 0
      let end = min(start + 45 * 1024, bytes.count)
      return .object([
        "data": .string(bytes.subdata(in: start..<end).base64EncodedString()),
        "nextOffset": .number(Double(end)), "done": .bool(end == bytes.count),
        "mimeType": .string("application/octet-stream"), "name": .string("test.bin"),
      ])
    case "ReadWorkspaceFileChunk":
      guard params["chatId"].string == "chat", params["path"].string == "/host/Downloads/report.pdf"
      else {
        throw ClientError("Wrong preview target")
      }
      let hash = SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined()
      let start = params["offset"].int ?? 0
      if start > 0 {
        guard params["expectedContentHash"].string == hash,
          params["expectedCheckoutId"].string == ""
        else {
          throw ClientError("Unpinned preview")
        }
      }
      let end = min(start + FilePreviews.chunkBytes, bytes.count)
      return .object([
        "data": .string(bytes.subdata(in: start..<end).base64EncodedString()),
        "size": .number(Double(bytes.count)), "nextOffset": .number(Double(end)),
        "done": .bool(end == bytes.count), "contentHash": .string(hash), "checkoutId": .string(""),
      ])
    case "ListRefs":
      return .array([
        .object(["name": .string("main"), "current": .bool(true)]),
        .object([
          "name": .string("topic"), "current": .bool(false),
          "worktreePath": .string("/host/worktrees/topic"),
        ]),
      ])
    case "CreateWorktree":
      // `branch` is the base; like the engine, refuse one that doesn't name a real ref.
      guard params["branch"].string == "HEAD" else {
        throw ClientError("git: fatal: invalid reference: \(params["branch"].string ?? "")")
      }
      // The engine's reply: `CreateWorktreeOutcome` flattens the checkout into it.
      let name = "fresh-\(createdBranches.count)"
      createdBranches.insert(name)
      return .object([
        "repoPath": .string("/host/repo"), "path": .string("/host/worktrees/" + name),
        "branch": .string("zuse/" + name), "name": .string(name),
      ])
    case "WatchChats":
      watchingChats = frame["id"]
      return chatRows
    case "Mutate":
      if params["op"].string == "createChat", failNextCreateChat {
        failNextCreateChat = false
        throw ClientError("The connection dropped.")
      }
      if params["op"].string == "createChat", let id = params["chatId"].string {
        chats[id] = .object([
          "id": .string(id), "spaceId": params["spaceId"], "deviceId": params["deviceId"],
          "cwd": params["cwd"], "branch": params["branch"], "config": params["config"],
        ])
      }
      if params["op"].string == "setChatConfig", let id = params["chatId"].string {
        guard params["expectedConfig"]["config"] == chats[id]?["config"] else {
          throw ClientError("The chat changed")
        }
        chats[id] = chats[id]?.setting("config", to: params["config"])
      }
      return .object(["ok": .bool(true)])
    case "QueueCommand": return .object(["commandId": .string("queued")])
    default: return nil
    }
  }
}

private actor Heard {
  private(set) var parts: [Double] = []
  func append(_ part: Double) { parts.append(part) }
}

private struct MemoryRPC: Sendable {
  private let canonicalUploads = CanonicalUploadState()
  var host: CanonicalUploadState { canonicalUploads }
  let incoming = AsyncThrowingStream<Data, Error>.makeStream()
  let outgoing = AsyncStream<JSONValue>.makeStream()
  var supportsFilePreview = true
  var handshakeVersion = RPCClient.wireVersion
  var transport: RPCTransport {
    let incoming = incoming
    let outgoing = outgoing
    let version = handshakeVersion
    let canonicalUploads = canonicalUploads
    let supportsFilePreview = supportsFilePreview
    return RPCTransport(
      start: {},
      receive: {
        var iterator = incoming.stream.makeAsyncIterator()
        guard let bytes = try await iterator.next() else { throw CancellationError() }
        return bytes
      },
      send: { bytes in
        try Task.checkCancellation()
        let frame = try JSONDecoder().decode(JSONValue.self, from: bytes)
        outgoing.continuation.yield(frame)
        if frame["method"].string == "ReadWorkspaceFileChunk" && !supportsFilePreview {
          incoming.continuation.yield(
            try JSONEncoder().encode(
              JSONValue.object([
                "id": frame["id"], "err": .string("unknown method: ReadWorkspaceFileChunk"),
              ])))
          return
        }
        let result: JSONValue?
        do { result = try await canonicalUploads.respond(frame) } catch let refusal as ClientError
          where refusal.message == "Upload too large"
        {
          incoming.continuation.yield(
            try JSONEncoder().encode(
              JSONValue.object(["id": frame["id"], "err": .string(refusal.message)])))
          return
        }
        if let result {
          incoming.continuation.yield(
            try JSONEncoder().encode(
              JSONValue.object([
                "id": frame["id"], frame["method"].string == "WatchChats" ? "item" : "ok": result,
              ])))
        }
        if frame["method"].string == "Mutate", let update = await canonicalUploads.chatsUpdate() {
          incoming.continuation.yield(try JSONEncoder().encode(update))
        }
        if frame["method"].string == "EngineInfo" {
          incoming.continuation.yield(
            try JSONEncoder().encode(
              JSONValue.object(["id": frame["id"], "ok": .object(["deviceId": .string("host")])])))
        }
        if frame["method"].string == "WatchSpaces" {
          incoming.continuation.yield(
            try JSONEncoder().encode(
              JSONValue.object([
                "id": frame["id"],
                "item": .array([.object(["id": .string("p"), "path": .string("/host/project")])]),
              ])))
        }
        if frame["method"].string == "ListHarnesses" {
          incoming.continuation.yield(
            try JSONEncoder().encode(
              JSONValue.object([
                "id": frame["id"],
                "ok": .array([
                  .object([
                    "id": .string("codex"), "name": .string("Codex"), "installed": .bool(true),
                  ])
                ]),
              ])))
        }
        if frame["method"].string == "ListModels" {
          incoming.continuation.yield(
            try JSONEncoder().encode(
              JSONValue.object([
                "id": frame["id"],
                "ok": .array([.object(["id": .string("model"), "label": .string("Model")])]),
              ])))
        }
        if frame["tag"].string == "connect.handshake" {
          incoming.continuation.yield(
            try JSONEncoder().encode(
              Self.success(
                frame,
                value: .object([
                  "protocolVersion": .number(Double(version))
                ]))))
        }
      },
      close: {
        incoming.continuation.finish()
        outgoing.continuation.yield(.object(["_tag": .string("TransportClosed")]))
      })
  }
  static func success(_ request: JSONValue, value: JSONValue = .null) -> JSONValue {
    .object([
      "_tag": .string("Exit"), "requestId": request["id"],
      "exit": .object(["_tag": .string("Success"), "value": value]),
    ])
  }
  func push(_ frame: JSONValue) throws {
    incoming.continuation.yield(try JSONEncoder().encode(frame))
  }
  func next(tag: String) async throws -> JSONValue {
    for await frame in outgoing.stream {
      if frame["method"].string == tag || frame["tag"].string == tag || frame["_tag"].string == tag
      {
        return frame
      }
    }
    throw ClientError("The test socket ended before receiving " + tag)
  }
}

@Suite(.timeLimit(.minutes(1)))
struct RPCTransportTests {
  @Test func canonicalNullReplyUsesNumericRequestAndCanonicalHandshake() async throws {
    let fixture = MemoryRPC()
    let client = RPCClient(transport: fixture.transport, canonical: true)
    try await client.connect()
    let handshake = try await fixture.next(tag: "EngineInfo")
    #expect(handshake["id"].int == 1)
    let pending = Task { try await client.call("Null", ["value": .string("payload")]) }
    let request = try await fixture.next(tag: "Null")
    #expect(request["id"].int == 2)
    #expect(request["params"]["value"].string == "payload")
    try fixture.push(.object(["id": request["id"], "ok": .null]))
    #expect(try await pending.value == .null)
    await client.close()
  }

  @Test func socketFailureSettlesEveryOutstandingRequest() async throws {
    let fixture = MemoryRPC()
    let client = RPCClient(transport: fixture.transport)
    try await client.connect()
    let first = Task { try await client.call("first") }
    _ = try await fixture.next(tag: "first")
    let second = Task { try await client.call("second") }
    _ = try await fixture.next(tag: "second")
    fixture.incoming.continuation.finish(throwing: URLError(.networkConnectionLost))
    await #expect(throws: URLError.self) { _ = try await first.value }
    await #expect(throws: URLError.self) { _ = try await second.value }
    await #expect(throws: ClientError.self) { _ = try await client.call("next") }
  }

  @Test func concurrentRequestsRouteOutOfOrderRepliesWithoutMixingResults() async throws {
    let fixture = MemoryRPC()
    let client = RPCClient(transport: fixture.transport)
    try await client.connect()
    let first = Task { try await client.call("first", ["commandId": .string("one")]) }
    let firstRequest = try await fixture.next(tag: "first")
    let second = Task { try await client.call("second", ["commandId": .string("two")]) }
    let secondRequest = try await fixture.next(tag: "second")
    try fixture.push(
      .array([
        MemoryRPC.success(secondRequest, value: .string("second result")),
        MemoryRPC.success(firstRequest, value: .string("first result")),
      ]))
    #expect(try await first.value == .string("first result"))
    #expect(try await second.value == .string("second result"))
    await client.close()
  }

  @Test func timedOutMutationsAreInterruptedAndKeepTheirOutcomeUnknown() async throws {
    let fixture = MemoryRPC()
    let client = RPCClient(transport: fixture.transport, requestTimeout: .milliseconds(250))
    try await client.connect()
    let call = Task { try await client.call("messages.send", ["commandId": .string("original")]) }
    let request = try await fixture.next(tag: "messages.send")
    do {
      _ = try await call.value
      Issue.record("Expected the request to time out")
    } catch let error as ClientError {
      #expect(error.message.contains("outcome may be unknown"))
    }
    let interrupt = try await fixture.next(tag: "Interrupt")
    #expect(interrupt["requestId"] == request["id"])
    #expect(request["payload"]["commandId"].string == "original")
    await client.close()
  }

  @Test func sendNowOnAComputersQueueJoinsTheTurnAlsoWithAFile() async throws {
    let fixture = MemoryRPC()
    let client = RPCClient(transport: fixture.transport, canonical: true)
    try await client.connect()
    let queue = MessageQueue(
      .object([
        "items": .array([
          .object(["id": .string("a"), "text": .string("First")]),
          .object([
            "id": .string("b"), "text": .string("Second"),
            "attachments": .array([.string("/uploads/a.png")]),
          ]),
        ])
      ]))
    #expect(queue.rows.map(\.files) == [0, 1])
    for row in queue.rows {
      let act = Task { try await CanonicalWorkspace(client).act(.send, on: row, chatID: "c") }
      for await frame in fixture.outgoing.stream
      where frame["method"].string?.hasSuffix("QueuedMessageNow") == true {
        #expect(frame["method"].string == "SteerQueuedMessageNow")
        #expect(frame["params"]["id"].string == row.id)
        try fixture.push(.object(["id": frame["id"], "ok": .object(["sent": .bool(true)])]))
        break
      }
      #expect(try await act.value)
    }
    await client.close()
  }

  @Test func finalStreamValueCannotSilentlyOverflowTheTranscriptBuffer() async throws {
    let fixture = MemoryRPC()
    let client = RPCClient(transport: fixture.transport)
    try await client.connect()
    let stream = try await client.stream("events")
    let request = try await fixture.next(tag: "events")
    try fixture.push(
      .array([
        .object([
          "_tag": .string("Chunk"), "requestId": request["id"],
          "values": .array((0..<512).map { .number(Double($0)) }),
        ]),
        MemoryRPC.success(request, value: .number(512)),
      ]))
    _ = try await fixture.next(tag: "TransportClosed")
    var count = 0
    do {
      for try await _ in stream { count += 1 }
      Issue.record("Expected a buffer overflow error")
    } catch let error as ClientError {
      #expect(error.message.contains("exceeded the buffer"))
    }
    #expect(count == 512)
    await #expect(throws: ClientError.self) { _ = try await client.call("next") }
  }

  @Test func aChatRunsWithThePickedReasoningAndPermissions() async throws {
    let fixture = MemoryRPC()
    let client = RPCClient(transport: fixture.transport, canonical: true)
    try await client.connect()
    let workspace = CanonicalWorkspace(client)
    let creation = ChatCreation(
      projectID: "p", providerID: "codex", model: "model", runtimeMode: AccessLevel.standard,
      modelOptions: ["reasoning": "low", "speed": "fast"])
    let chat = try await workspace.create(creation)
    func request() async throws -> JSONValue {
      try await workspace.runCommand(PendingMessage(sessionID: chat.id, text: "Hi"))["request"]
    }
    // The level has its own field; other options stay options.
    let first = try await request()
    #expect(first["reasoning"].string == "low")
    #expect(first["modelOptions"] == .object(["speed": .string("fast")]))
    #expect(first["sandbox"].string == AccessLevel.full && first["autoApprove"].bool)

    try await workspace.setReasoning(chatID: chat.id, level: "high")
    try await workspace.setAccess(chatID: chat.id, level: AccessLevel.ask)
    let next = try await request()
    #expect(next["reasoning"].string == "high")
    #expect(next["sandbox"].string == AccessLevel.ask && !next["autoApprove"].bool)
    await client.close()
  }

  /// `CreateWorktree`'s `branch` is the base to start from: a made-up branch name there is
  /// an invalid git reference and every new-worktree chat from the phone failed to send.
  @Test func aFreshWorktreeChatStartsFromTheDefaultBranch() async throws {
    let fixture = MemoryRPC()
    let client = RPCClient(transport: fixture.transport, canonical: true)
    try await client.connect()
    let workspace = CanonicalWorkspace(client)
    let first = try await workspace.create(
      ChatCreation(projectID: "p", providerID: "codex", model: "model", freshWorktree: true))
    let second = try await workspace.create(
      ChatCreation(projectID: "p", providerID: "codex", model: "model", freshWorktree: true))
    #expect(first.id != second.id)
    // Each chat runs in the checkout the engine's (flattened) reply named.
    #expect(await fixture.host.chat(first.id)?["cwd"].string == "/host/worktrees/fresh-0")
    #expect(await fixture.host.chat(second.id)?["branch"].string == "zuse/fresh-1")
    await client.close()
  }

  /// A chat that failed to register after its checkout was made reuses that checkout on retry.
  @Test func retryingAFreshWorktreeChatReusesItsCheckout() async throws {
    let fixture = MemoryRPC()
    let client = RPCClient(transport: fixture.transport, canonical: true)
    try await client.connect()
    let workspace = CanonicalWorkspace(client)
    let creation = ChatCreation(
      projectID: "p", providerID: "codex", model: "model", freshWorktree: true)
    await fixture.host.failCreateChatOnce()
    await #expect(throws: ClientError.self) { _ = try await workspace.create(creation) }
    let chat = try await workspace.create(creation)
    #expect(await fixture.host.checkoutsMade == 1)
    #expect(await fixture.host.chat(chat.id)?["cwd"].string == "/host/worktrees/fresh-0")
    await client.close()
  }

  @Test func canonicalGatewayWaitsAndRejectsRuntimeReplacement() async throws {
    let fixture = MemoryRPC()
    let client = RPCClient(transport: fixture.transport, waitsForGateway: true, canonical: true)
    let connecting = Task { try await client.connect() }
    try fixture.push(
      .object(["_zuseGateway": .string("availability"), "state": .string("pending")]))
    try fixture.push(
      .object([
        "_zuseGateway": .string("availability"), "state": .string("available"),
        "reset": .bool(false),
      ]))
    try await connecting.value
    let pending = Task { try await client.call("pending") }
    _ = try await fixture.next(tag: "pending")
    try fixture.push(
      .object([
        "_zuseGateway": .string("availability"), "state": .string("available"),
        "reset": .bool(true),
      ]))
    await #expect(throws: ClientError.self) { _ = try await pending.value }
    await #expect(throws: ClientError.self) { _ = try await client.call("QueueCommand") }
    await client.close()
  }

  @Test func aLargeFileGoesToTheEngineInFramesTheRelayCarries() async throws {
    let fixture = MemoryRPC()
    let client = RPCClient(transport: fixture.transport, canonical: true)
    try await client.connect()
    let bytes = Data((0..<1_100_000).map { UInt8($0 % 251) })
    let heard = Heard()
    let reference = try await Attachments.upload(
      bytes, name: "movie.mov", mimeType: "video/quicktime", sessionID: "", rpc: client
    ) { await heard.append($0) }
    #expect(reference["path"].string == "/host/uploads/test.bin")
    #expect(await fixture.host.frames < 1024 * 1024)
    #expect(await heard.parts.count == 3)
    #expect(await heard.parts.last == 1)
    let back = try await Attachments.read("/host/uploads/test.bin", sessionID: "", rpc: client)
    #expect(back.0 == bytes)
    await client.close()
  }

  @Test func anEngineWithASizeLimitAsksForItsUpdate() async throws {
    let fixture = MemoryRPC()
    let client = RPCClient(transport: fixture.transport, canonical: true)
    try await client.connect()
    await fixture.host.take(atMost: 600_000)
    do {
      _ = try await Attachments.upload(
        Data(count: 1_100_000), name: "movie.mov", mimeType: "video/quicktime", sessionID: "",
        rpc: client)
      Issue.record("Expected the engine to refuse the file")
    } catch let error as ClientError {
      #expect(error.message == "Update Zuse on the computer to send it files over 32 MB.")
    }
    await client.close()
  }

  @Test func attachmentChunksRoundTripThroughTheRealWireClient() async throws {
    let fixture = MemoryRPC()
    let client = RPCClient(transport: fixture.transport)
    try await client.connect()
    let bytes = Data((0..<(Attachments.chunkBytes + 37)).map { UInt8($0 % 251) })
    let upload = Task {
      try await Attachments.upload(
        bytes, name: "example.bin", mimeType: "application/octet-stream", sessionID: "session",
        rpc: client)
    }
    var uploaded = Data()
    var uploadID: String?
    for index in 0..<2 {
      let request = try await fixture.next(tag: "attachments.uploadChunk")
      let payload = request["payload"]
      #expect(payload["offset"].int == uploaded.count)
      #expect(payload["totalBytes"].int == bytes.count)
      #expect(payload["sessionId"].string == "session")
      if let uploadID { #expect(payload["uploadId"].string == uploadID) }
      uploadID = payload["uploadId"].string
      let encoded = try #require(payload["bytes"].string)
      uploaded.append(try #require(Data(base64Encoded: encoded)))
      try fixture.push(
        MemoryRPC.success(
          request,
          value: index == 0
            ? .null
            : .object([
              "id": .string("attachment"), "mimeType": .string("application/octet-stream"),
            ])))
    }
    let reference = try await upload.value
    #expect(uploaded == bytes)
    #expect(reference["id"].string == "attachment")
    let read = Task { try await Attachments.read("attachment", sessionID: "session", rpc: client) }
    let request = try await fixture.next(tag: "attachments.read")
    try fixture.push(
      MemoryRPC.success(
        request,
        value: .object([
          "bytes": .string(uploaded.base64EncodedString()), "originalName": .string("example.bin"),
          "mimeType": .string("application/octet-stream"),
        ])))
    let (downloaded, _, name) = try await read.value
    #expect(downloaded == bytes)
    #expect(name == "example.bin")
    await client.close()
  }
}

@Suite struct NativePairingTests {
  private static let bridgeAvailable: Bool = {
    #if canImport(ZusePairing)
      return true
    #else
      return ProcessInfo.processInfo.environment["ZUSE_NATIVE_PAIRING_LIBRARY"] != nil
    #endif
  }()

  /// Set by acceptance runs against an isolated engine. Linux Foundation has
  /// no WebSocket client, so only Apple platforms can run this.
  private static let realHost: (address: URL, token: String)? = {
    #if !canImport(Darwin)
      if true { return nil }
    #endif
    let environment = ProcessInfo.processInfo.environment
    guard bridgeAvailable, let address = environment["ZUSE_NATIVE_RPC_ADDRESS"].flatMap(URL.init),
      let token = environment["ZUSE_NATIVE_RPC_TOKEN"]
    else { return nil }
    return (address, token)
  }()

}

private final class LockedRoutes: @unchecked Sendable {
  private let lock = NSLock()
  private var values: [PairedRouteStatus] = []
  func append(_ value: PairedRouteStatus) { lock.withLock { values.append(value) } }
  var last: PairedRouteStatus? { lock.withLock { values.last } }
}
