import Foundation
import Testing

@testable import ZuseCore

/// The three message routes, answering from memory and keeping a log of what it accepted. The
/// shared scenarios of crates/protocol/fixtures/messages/sender-suite run against the
/// `fake-messages` binary instead, from `SenderSuiteTests` once the contract is published.
final class FakeMessages: @unchecked Sendable {
  enum Fault { case drop, applyThenDrop, reply(Int, String) }
  private let lock = NSLock()
  private var faults: [Fault] = []
  private var log: [String] = []
  private var seen: [(id: String, body: String)] = []
  private var tombstones = Set<String>()
  private var cancels = 0
  var started = false
  private var chat: String? = "null"
  /// The chat's settings as a read of its records has them; nil while that read fails.
  var settings: String? {
    get { lock.withLock { chat } }
    set { lock.withLock { chat = newValue } }
  }
  private var asks = 0
  var reads: Int { lock.withLock { asks } }
  /// Ids in the order they were accepted, once each.
  var accepted: [String] { lock.withLock { log } }
  /// Every submit that arrived, in order.
  var submits: [(id: String, body: String)] { lock.withLock { seen } }
  var cancelsAsked: Int { lock.withLock { cancels } }
  func fail(_ next: Fault...) { lock.withLock { faults += next } }
  func cancelled(_ id: String) { lock.withLock { _ = tombstones.insert(id) } }

  func handle(_ method: String, _ path: String, _ body: Data?) -> (status: Int, body: Data)? {
    lock.withLock {
      let parts = path.split(separator: "?")[0].split(separator: "/").map(String.init)
      if method == "GET" {
        asks += 1
        guard let chat else { return (503, Data("{}".utf8)) }
        let ids = path.components(separatedBy: "ids=").dropFirst().first?
          .components(separatedBy: "&")[0].components(separatedBy: ",")
          .compactMap(\.removingPercentEncoding)
        let rows = (log.map { ($0, "accepted") } + tombstones.map { ($0, "cancelled") })
          .filter { ids?.contains($0.0) ?? true }
          .map { #"{"messageId":"\#($0.0)","sessionId":"s","state":"\#($0.1)","revision":1}"# }
        return (200, Data(#"{"records":[\#(rows.joined(separator: ","))],"revision":1,"more":false,"settings":{"sessionId":"s","settings":\#(chat),"revision":1}}"#.utf8))
      }
      if parts.last == "act" {
        let id = parts[parts.count - 2].removingPercentEncoding ?? ""
        cancels += 1
        if !faults.isEmpty, case .drop = faults[0] {
          faults.removeFirst()
          return nil
        }
        if started, log.contains(id) { return receipt(id, "started") }
        log.removeAll { $0 == id }
        tombstones.insert(id)
        return receipt(id, "cancelled")
      }
      guard let body, let sent = try? JSONDecoder().decode(JSONValue.self, from: body),
        let id = sent["messageId"].string
      else { return (400, Data("{}".utf8)) }
      seen.append((id, String(decoding: body, as: UTF8.self)))
      let fault = faults.isEmpty ? nil : faults.removeFirst()
      switch fault {
      case .some(.drop): return nil
      case .some(.reply(let status, let text)): return (status, Data(text.utf8))
      case .some(.applyThenDrop), .none:
        if tombstones.contains(id) { return fault == nil ? receipt(id, "cancelled") : nil }
        if !log.contains(id) { log.append(id) }
        return fault == nil ? receipt(id, "accepted") : nil
      }
    }
  }
  private func receipt(_ id: String, _ state: String) -> (status: Int, body: Data) {
    (200, Data(#"{"messageId":"\#(id)","state":"\#(state)","attempt":1,"revision":1}"#.utf8))
  }
}

private struct Bench {
  let fake = FakeMessages()
  let store: ArchiveStore
  init() throws {
    store = try ArchiveStore(
      directory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
      key: Data(repeating: 7, count: 32))
  }
  func outbox(_ transport: MessageOutbox.Transport? = nil) -> MessageOutbox {
    let answers: MessageOutbox.Transport = transport ?? { [fake] in fake.handle($0, $1, $2) }
    return MessageOutbox(
      workspaceID: "w", store: store, transport: answers,
      wait: { _ in try? await Task.sleep(for: .milliseconds(2)) })
  }
  func row(_ id: String, _ text: String = "Hi", files: [String] = []) throws -> OutboxRow {
    try OutboxRow(
      workspaceID: "w", sessionID: "s", text: text,
      attachments: files.map { .object(["path": .string($0)]) }, messageID: id)
  }
  func rows() async throws -> [OutboxRow] { try await store.outbox("s") }
  func draft() async throws -> String { try await store.load("s").draft }
  /// A transport that answers nothing until the flag is set.
  func gated(_ online: Gate) -> MessageOutbox.Transport {
    { [fake] in online.isSet ? fake.handle($0, $1, $2) : nil }
  }
  func until(_ what: String, _ condition: () async throws -> Bool) async throws {
    for _ in 0..<2_000 {
      if try await condition() { return }
      try await Task.sleep(for: .milliseconds(5))
    }
    Issue.record("never: \(what)")
  }
  /// Nothing left to send.
  func quiet() async throws {
    for _ in 0..<2_000 {
      if try await rows().allSatisfy({ $0.refusal != nil }) { return }
      try await Task.sleep(for: .milliseconds(5))
    }
    Issue.record("still sending: \(try await rows().map(\.id)) accepted=\(fake.accepted)")
  }
}

@Test func aResendIsTheSameBytes() async throws {
  let bench = try Bench()
  bench.fake.fail(
    .drop, .reply(503, "{}"), .reply(404, ""), .reply(200, "<html>"), .reply(500, #"{"reason":"invalid","code":"x"}"#),
    .applyThenDrop)
  let row = try bench.row("m1", files: ["/uploads/a.png"])
  try await bench.store.saveComposer("Hi", attachments: row.attachments, sessionID: "s")
  try await bench.outbox().send(row)
  try await bench.quiet()
  #expect(bench.fake.accepted == ["m1"])
  #expect(bench.fake.submits.count == 7)
  #expect(bench.fake.submits.allSatisfy { $0.body == row.body })
  // Never a draft on the way: none of those was an answer.
  let saved = try await bench.store.load("s")
  #expect(saved.draft == "" && saved.attachments == [])
}

@Test func aMessagePickedForBeforeTheSettingsWereKnownWaitsForThemAndNamesThePick() async throws {
  let bench = try Bench()
  bench.fake.settings = nil
  bench.fake.fail(.drop, .applyThenDrop)
  let pick = JSONValue.object([
    "harness": .string("codex"), "model": .string("sol"), "reasoning": .string("high"),
  ])
  let dying = bench.outbox()
  try await dying.send(
    OutboxRow(workspaceID: "w", sessionID: "s", text: "Hi", pick: pick, messageID: "m1"))
  try await dying.send(try bench.row("m2"))
  try await bench.until("asks more than once") { bench.fake.reads > 3 }
  #expect(bench.fake.submits.isEmpty, "nothing is sent without the pick, nor before it")
  // The app dies: the pick is saved with its message.
  for lane in await dying.stop() { await lane.value }
  #expect(try await bench.rows().map(\.pick) == [pick, nil])
  bench.fake.settings =
    #"{"harness":"claude-code","model":"opus","reasoning":"low","sandbox":"workspace-write","plan":true,"modelOptions":{"fast":"on"}}"#
  await bench.outbox().start()
  try await bench.quiet()
  #expect(bench.fake.accepted == ["m1", "m2"])
  #expect(bench.fake.submits.map(\.id) == ["m1", "m1", "m1", "m2"])
  #expect(Set(bench.fake.submits.map(\.body)).count == 2, "the same bytes until the answer")
  let sent = try bench.fake.submits.map {
    try JSONDecoder().decode(JSONValue.self, from: Data($0.body.utf8))["settings"]
  }
  #expect(
    sent[0]
      == .object([
        "harness": .string("codex"), "model": .string("sol"), "reasoning": .string("high"),
        "sandbox": .string("workspace-write"), "plan": .bool(true), "modelOptions": .object([:]),
      ]))
  #expect(sent[3] == .null, "nothing was picked for the second")
}

@Test func aChatOpenedEmptyHasNoSettingsToAddToAPick() async throws {
  let bench = try Bench()
  try await bench.outbox().send(
    OutboxRow(
      workspaceID: "w", sessionID: "s", text: "Hi",
      pick: .object(["harness": .string("codex"), "model": .string("sol")]), messageID: "m1"))
  try await bench.quiet()
  let body = try #require(bench.fake.submits.first?.body)
  let settings = try JSONDecoder().decode(JSONValue.self, from: Data(body.utf8))["settings"]
  #expect(settings["model"].string == "sol")
  #expect(settings["sandbox"].string == AccessLevel.ask)
}

@Test func theNextMessageWaitsForTheOneBeforeIt() async throws {
  let bench = try Bench()
  bench.fake.fail(.drop, .reply(503, "{}"), .drop)
  let outbox = bench.outbox()
  for id in ["a", "b", "c"] { try await outbox.send(try bench.row(id)) }
  try await bench.quiet()
  #expect(bench.fake.accepted == ["a", "b", "c"])
  #expect(bench.fake.submits.map(\.id) == ["a", "a", "a", "a", "b", "c"])
}

@Test func aRefusalGivesTheTextBackOnceAndSaysWhy() async throws {
  let bench = try Bench()
  bench.fake.fail(.reply(402, #"{"reason":"plan-or-credits-needed","code":"workspace_plan_required"}"#))
  let online = Gate()
  let outbox = bench.outbox(bench.gated(online))
  try await outbox.send(try bench.row("a", "First", files: ["/uploads/a.png"]))
  try await outbox.send(try bench.row("b", "Second"))
  online.set()
  try await bench.quiet()
  // The refused one is a draft and a notice; the one after it went.
  #expect(bench.fake.accepted == ["b"])
  #expect(bench.fake.submits.map(\.id) == ["a", "b"])
  var saved = try await bench.store.load("s")
  #expect(saved.draft == "First" && saved.attachments?.count == 1)
  #expect(saved.outbox?.first?.refusal?.words == "A plan or more credits are needed to run this.")
  // Starting again changes nothing: it is not sent again, and not given back again.
  await bench.outbox().start()
  try await Task.sleep(for: .milliseconds(50))
  saved = try await bench.store.load("s")
  #expect(bench.fake.submits.count == 2 && saved.draft == "First")
  // The next send has read the notice.
  try await bench.outbox().send(try bench.row("c", "First"))
  try await bench.quiet()
  saved = try await bench.store.load("s")
  #expect(saved.outbox?.isEmpty == true && bench.fake.accepted == ["b", "c"])
}

@Test func aCancelledReceiptGivesTheTextBack() async throws {
  let bench = try Bench()
  bench.fake.cancelled("m1")
  let online = Gate()
  try await bench.outbox(bench.gated(online)).send(
    try bench.row("m1", "Hi", files: ["/uploads/a.png"]))
  try await bench.store.saveDraft("typed since", sessionID: "s")
  online.set()
  try await bench.quiet()
  let saved = try await bench.store.load("s")
  #expect(saved.draft == "Hi\n\ntyped since" && saved.attachments?.count == 1)
  #expect(saved.outbox?.isEmpty == true && bench.fake.accepted.isEmpty)
  #expect(try await bench.store.outboxSessions().isEmpty)
}

@Test func removingAnUnansweredMessageAsksTheServerToCancelIt() async throws {
  let bench = try Bench()
  let online = Gate()
  let outbox = bench.outbox(bench.gated(online))
  try await outbox.send(try bench.row("m1"))
  try await Task.sleep(for: .milliseconds(30))
  try await bench.store.saveDraft("typed since", sessionID: "s")
  try await outbox.cancel("m1", sessionID: "s", text: "Hi")
  // Why it was taken back is saved before the server is asked.
  var saved = try await bench.store.load("s")
  #expect(saved.draft == "typed since" && saved.outbox?.first?.cancelling == .discard)
  online.set()
  try await bench.quiet()
  saved = try await bench.store.load("s")
  #expect(bench.fake.cancelsAsked == 1 && bench.fake.accepted.isEmpty)
  // Removed: gone, and the composer is as it was.
  #expect(saved.draft == "typed since" && saved.outbox?.isEmpty == true)
  // A copy of the submit that arrives late does not run either.
  let late = bench.fake.handle(
    "POST", CloudMessages.path(workspaceID: "w", sessionID: "s"),
    Data(try bench.row("m1").body.utf8))
  #expect(
    CloudMessages.answer(late, messageID: "m1")
      == .receipt(.init(messageID: "m1", state: .cancelled)))
}

@Test func takingAMessageBackToWriteItAgainMakesItADraftEvenAcrossAKill() async throws {
  let bench = try Bench()
  let online = Gate()
  var outbox = bench.outbox(bench.gated(online))
  try await outbox.send(try bench.row("m1"))
  try await Task.sleep(for: .milliseconds(30))
  try await outbox.cancel("m1", sessionID: "s", text: "Hi", toEdit: true)
  var saved = try await bench.store.load("s")
  #expect(saved.draft == "" && saved.outbox?.first?.cancelling == .edit)
  // The app dies before the server was ever asked; the next launch still knows which it was.
  await outbox.stop()
  online.set()
  outbox = bench.outbox()
  await outbox.start()
  try await bench.quiet()
  saved = try await bench.store.load("s")
  #expect(bench.fake.cancelsAsked >= 1 && bench.fake.accepted.isEmpty)
  #expect(saved.draft == "Hi" && saved.outbox?.isEmpty == true)
}

@Test func aMessageTakenBackWhileItsSubmitIsOutIsStillCancelled() async throws {
  let bench = try Bench()
  let answered = Gate()
  let fake = bench.fake
  // The server takes the submit at once; its receipt reaches the app only later.
  let outbox = bench.outbox { method, path, body in
    let reply = fake.handle(method, path, body)
    if method == "POST", !path.hasSuffix("/act") {
      for _ in 0..<2_000 where !answered.isSet { try? await Task.sleep(for: .milliseconds(2)) }
    }
    return reply
  }
  try await outbox.send(try bench.row("m1"))
  try await bench.until("the server has it") { fake.accepted == ["m1"] }
  try await outbox.cancel("m1", sessionID: "s", text: "Hi", toEdit: true)
  answered.set()
  try await bench.quiet()
  // The late receipt did not take the row, and the cancel with it, away.
  let saved = try await bench.store.load("s")
  #expect(fake.cancelsAsked == 1)
  #expect(saved.draft == "Hi" && saved.outbox?.isEmpty == true)
}

@Test func aMessageTakenBackJustAfterItsReceiptStillAsksTheServer() async throws {
  let bench = try Bench()
  let outbox = bench.outbox()
  try await outbox.send(try bench.row("m1"))
  try await bench.quiet()
  #expect(try await bench.rows().isEmpty && bench.fake.accepted == ["m1"])
  // No row is left on this device; the cancel is saved and sent all the same.
  try await outbox.cancel("m1", sessionID: "s", text: "Hi")
  try await bench.quiet()
  let saved = try await bench.store.load("s")
  #expect(bench.fake.cancelsAsked == 1 && saved.draft == "" && saved.outbox?.isEmpty == true)
}

@Test func removingAMessageThatAlreadyStartedLeavesItWithTheServer() async throws {
  let bench = try Bench()
  bench.fake.started = true
  // Submits arrive and their receipts are lost; acts are answered.
  let outbox = bench.outbox { [fake = bench.fake] method, path, body in
    let reply = fake.handle(method, path, body)
    return path.hasSuffix("/act") ? reply : nil
  }
  try await outbox.send(try bench.row("m1"))
  try await bench.until("accepted") { bench.fake.accepted == ["m1"] }
  try await outbox.cancel("m1", sessionID: "s", text: "Hi")
  try await bench.quiet()
  let saved = try await bench.store.load("s")
  #expect(bench.fake.accepted == ["m1"] && saved.draft == "" && bench.fake.cancelsAsked == 1)
}

/// Whatever step the app dies at, the next launch ends with the message accepted once, and never
/// with it as a draft too.
@Test func killedAtAnyStepTheNextLaunchSendsItOnce() async throws {
  for applied in [false, true] {
    for step in 0..<4 {
      let bench = try Bench()
      let box = OutboxBox()
      let calls = StepCounter()
      let first = bench.outbox { [fake = bench.fake] method, path, body in
        guard calls.next() == step else { return fake.handle(method, path, body) }
        if applied { _ = fake.handle(method, path, body) }
        await box.outbox?.stop()
        return nil
      }
      box.outbox = first
      bench.fake.fail(.drop)
      try await first.send(try bench.row("a"))
      try await first.send(try bench.row("b"))
      try await Task.sleep(for: .milliseconds(40))
      await first.stop()
      let next = bench.outbox()
      await next.start()
      try await bench.quiet()
      #expect(bench.fake.accepted == ["a", "b"], "step \(step) applied \(applied)")
      let draft = try await bench.draft()
      #expect(draft == "", "step \(step) applied \(applied)")
      #expect(Set(bench.fake.submits.filter { $0.id == "a" }.map(\.body)).count <= 1)
    }
  }
}

@Test func whatTheServerAlreadyHasIsAskedForAgainAtLaunchAndTakenOnce() async throws {
  let bench = try Bench()
  // Accepted, and the app died before the receipt.
  let row = try bench.row("m1")
  try await bench.store.send(row)
  _ = bench.fake.handle("POST", CloudMessages.path(workspaceID: "w", sessionID: "s"), Data(row.body.utf8))
  let outbox = bench.outbox()
  await outbox.start()
  try await bench.quiet()
  // Only the message's own answer takes its row away: the same bytes again, taken once.
  #expect(bench.fake.accepted == ["m1"] && bench.fake.submits.count == 2)
  #expect(Set(bench.fake.submits.map(\.body)).count == 1)
  let saved = try await bench.store.load("s")
  #expect(saved.outbox?.isEmpty == true && saved.draft == "")
}

@Test func messagesOfTheReleasedAppGoOutUnderTheirOwnIds() async throws {
  let bench = try Bench()
  // The file 0.29.4 kept for a cloud chat, as it stored it.
  let fixtures =
    ProcessInfo.processInfo.environment["ZUSE_IOS_FIXTURES"].map(URL.init(fileURLWithPath:))
    ?? URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
    .appendingPathComponent("Fixtures")
  let file = fixtures.appendingPathComponent("released-0.29.4-cloud-session.json")
  let released = try JSONDecoder().decode(SessionArchive.self, from: Data(contentsOf: file))
  try await bench.store.save(released, sessionID: "s")
  // The chat runs with low reasoning now; the message was sent with high.
  let chat: JSONValue = .object([
    "harness": .string("claude-code"), "model": .string("opus"), "reasoning": .string("low"),
    "sandbox": .string("workspace-write"), "plan": .bool(false),
    "modelOptions": .object(["speed": .string("fast")]),
  ])
  #expect(released.pending.first?.modelOptions == ["reasoning": "high", "effort": "max"])
  #expect(try await bench.store.adoptPending("s", workspaceID: "w", settings: chat))
  #expect(try await !bench.store.adoptPending("s", workspaceID: "w", settings: chat))
  let row = try #require(try await bench.rows().first)
  let frozen = try JSONDecoder().decode(JSONValue.self, from: Data(row.body.utf8))["settings"]
  #expect(frozen["reasoning"].string == "high", "the message's own, not the chat's")
  #expect(frozen["modelOptions"] == .object(["speed": .string("fast"), "effort": .string("max")]))
  #expect(frozen["harness"].string == "claude-code" && frozen["model"].string == "opus")
  #expect(row.messageID == "1B9D6BCD-BBFD-4B2D-9B5D-AB8DFBBD4BED" && row.followUp)
  #expect(row.text == "Sent by the released app" && row.attachments.count == 1)
  await bench.outbox().start()
  try await bench.quiet()
  let saved = try await bench.store.load("s")
  #expect(bench.fake.accepted == [row.messageID] && saved.pending.isEmpty)
}

private final class Gate: @unchecked Sendable {
  private let lock = NSLock()
  private var value = false
  var isSet: Bool { lock.withLock { value } }
  func set() { lock.withLock { value = true } }
}
private final class StepCounter: @unchecked Sendable {
  private let lock = NSLock()
  private var value = -1
  func next() -> Int {
    lock.withLock {
      value += 1
      return value
    }
  }
}
private final class OutboxBox: @unchecked Sendable {
  private let lock = NSLock()
  private var value: MessageOutbox?
  var outbox: MessageOutbox? {
    get { lock.withLock { value } }
    set { lock.withLock { value = newValue } }
  }
}
