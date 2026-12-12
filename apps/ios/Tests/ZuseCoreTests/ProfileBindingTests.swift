import Foundation
import Testing

@testable import ZuseCore

/// A computer that may name the workspace a connection acts in, and may switch it.
private final class BindingHost: @unchecked Sendable {
  let incoming = AsyncThrowingStream<Data, Error>.makeStream()
  let outgoing = AsyncStream<JSONValue>.makeStream()
  private let lock = NSLock()
  private var binding: String?
  private var requests: [String: Int] = [:]

  init(binding: String?) { self.binding = binding }

  func switchWorkspace(to binding: String) { lock.withLock { self.binding = binding } }
  func requestCount(_ method: String) -> Int { lock.withLock { requests[method] ?? 0 } }

  var transport: RPCTransport {
    RPCTransport(
      start: {},
      receive: { [incoming] in
        var iterator = incoming.stream.makeAsyncIterator()
        guard let bytes = try await iterator.next() else { throw CancellationError() }
        return bytes
      },
      send: { [self] bytes in
        let frame = try JSONDecoder().decode(JSONValue.self, from: bytes)
        outgoing.continuation.yield(frame)
        try reply(to: frame)
      },
      close: { [incoming] in incoming.continuation.finish() })
  }

  private func reply(to frame: JSONValue) throws {
    let current = lock.withLock {
      requests[frame["method"].string ?? "", default: 0] += 1
      return binding
    }
    var answer: [String: JSONValue] = ["id": frame["id"]]
    if frame["method"].string == "EngineInfo" {
      var capabilities: [JSONValue] = [.string("zappers.v1")]
      if let current { capabilities.append(.string("workspace-runtime-binding:\(current)")) }
      answer["ok"] = .object(["deviceId": .string("host"), "capabilities": .array(capabilities)])
    } else if let supplied = frame["params"]["_zuseProfile"].string, supplied != current {
      answer["err"] = .string("Workspace changed. Reopen this workspace before continuing.")
    } else {
      answer["ok"] = .object(["profile": frame["params"]["_zuseProfile"]])
    }
    incoming.continuation.yield(try JSONEncoder().encode(JSONValue.object(answer)))
  }

  func next(_ method: String) async -> JSONValue? {
    for await frame in outgoing.stream where frame["method"].string == method { return frame }
    return nil
  }
}

@Suite(.timeLimit(.minutes(1)))
struct ProfileBindingTests {
  @Test func requestsCarryTheWorkspaceTheComputerNames() async throws {
    let host = BindingHost(binding: "workspace-a")
    let client = RPCClient(transport: host.transport, canonical: true)
    try await client.connect()
    let reply = try await client.call("ListHarnesses")
    #expect(reply["profile"].string == "workspace-a")
    await client.close()
  }

  @Test func aComputerFromBeforeWorkspacesGetsUnchangedRequests() async throws {
    let host = BindingHost(binding: nil)
    let client = RPCClient(transport: host.transport, canonical: true)
    try await client.connect()
    async let sent = host.next("ListHarnesses")
    _ = try await client.call("ListHarnesses", ["value": .string("payload")])
    let frame = try #require(await sent)
    #expect(frame["params"]["_zuseProfile"] == .null)
    #expect(frame["params"]["value"].string == "payload")
    await client.close()
  }

  @Test func aWorkspaceSwitchEndsTheConnectionWithoutSendingTheRequestAgain() async throws {
    let host = BindingHost(binding: "workspace-a")
    let client = RPCClient(transport: host.transport, canonical: true)
    try await client.connect()
    let closed = AsyncStream<Void>.makeStream()
    await client.setOnClose { _ in closed.continuation.finish() }
    host.switchWorkspace(to: "workspace-b")
    await #expect(throws: ClientError.self) { _ = try await client.call("Mutate") }
    // The connection's owner hears about it and reconnects.
    for await _ in closed.stream {}
    #expect(await !client.isOpen)
    #expect(host.requestCount("Mutate") == 1)
  }
}
