import Foundation
import Testing

@testable import ZuseCore

/// Records every envelope and replays scripted replies, like an engine with receipts.
private actor Engine {
  var sent: [[String: JSONValue]] = []
  var replies: [Result<JSONValue, ClientError>]
  init(_ replies: [Result<JSONValue, ClientError>]) { self.replies = replies }
  func call(_ method: String, _ payload: [String: JSONValue]) throws -> JSONValue {
    #expect(method == "ZapperCommand")
    sent.append(payload)
    return try replies.removeFirst().get()
  }
}

private let zapperJSON: JSONValue = .object([
  "id": .string("z"), "revision": .number(8),
  "config": .object([
    "name": .string("Ops"), "purpose": .string(""), "homeDeviceId": .string("d"),
    "repositories": .array([]),
    "coordinatorModel": .object(["harness": .string("codex"), "model": .null]),
    "workerDeviceId": .string("d"), "maxConcurrentWorkers": .number(1),
    "maxFollowups": .number(0),
  ]),
  "status": .string("paused"), "coordinatorChatId": .string("zapper-z-0"),
  "previousCoordinatorChats": .array([]), "workers": .array([]), "decisions": .array([]),
])

/// No waiting between retries in tests.
private let instant: @Sendable (Int) -> Duration = { _ in .zero }

private func command() -> ZapperCommand {
  ZapperCommand(zapperId: "z", expectedRevision: 7, action: .setStatus(.paused))
}

@Test func ambiguousFailuresRetryTheIdenticalEnvelope() async throws {
  let engine = Engine([
    .failure(
      ClientError("The request timed out. Its outcome may be unknown; reconnect before retrying.")),
    .failure(ClientError("transport closed")),
    .success(zapperJSON),
  ])
  let result = try await ZapperCommands.send(command(), backoff: instant) {
    try await engine.call($0, $1)
  }
  #expect(result?.status == .paused && result?.revision == 8)
  let sent = await engine.sent
  #expect(sent.count == 3)
  #expect(Set(sent.compactMap { $0["commandId"]?.string }).count == 1)
  #expect(sent.allSatisfy { $0 == sent[0] })
  #expect(sent[0]["expectedRevision"] == .number(7))
}
