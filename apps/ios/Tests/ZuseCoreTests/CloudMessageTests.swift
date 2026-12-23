import Foundation
import Testing

@testable import ZuseCore

/// The files the Rust contract is held to (crates/protocol/tests/message_contract.rs), so the two
/// can't drift. The tests may run through a link to this file.
private func fixture(_ name: String) throws -> JSONValue {
  var folder = URL(fileURLWithPath: #filePath).resolvingSymlinksInPath().deletingLastPathComponent()
  for _ in 0..<12 {
    let file = folder.appendingPathComponent("crates/protocol/fixtures/messages/\(name).json")
    if let data = try? Data(contentsOf: file) {
      return try JSONDecoder().decode(JSONValue.self, from: data)
    }
    folder.deleteLastPathComponent()
  }
  throw ClientError("No fixture \(name)")
}
private func input() throws -> JSONValue {
  CloudMessages.input(
    text: "Fix the build",
    settings: try fixture("requests")["run"]["action"]["input"]["runSelection"])
}
private func record(_ fields: [String: JSONValue]) -> MessageRecord {
  MessageRecord(
    .object(
      ["messageId": .string("m"), "sessionId": .string("s"), "input": .object(["text": .string("Hi")])]
        .merging(fields) { $1 }))!
}

@Test func aMessageIsOneRequestWhateverWasAskedFor() throws {
  for intent in CloudMessages.Intent.allCases {
    #expect(
      CloudMessages.request(
        sessionID: "session-1", messageID: "message-1", input: try input(), intent: intent)
        == (try fixture("requests"))[intent.rawValue], "\(intent)")
  }
}

@Test func anActNamesItsMessageAsTheServerKnowsIt() throws {
  let requests = try fixture("requests")
  let waiting = try #require(
    MessageRecord(
      try fixture("history")["messages"].array[3].setting("messageId", to: .string("message-1"))))
  let verbs: [(String, CloudMessages.Verb)] = [
    ("retry", .retry), ("dismiss", .dismiss), ("remove", .remove), ("move", .move(0)),
    ("send-now", .sendNow), ("steer-now", .joinTurn), ("edit", .edit(try input())),
  ]
  for (name, verb) in verbs {
    #expect(CloudMessages.act(verb, on: waiting, commandID: "click-1") == requests[name], "\(name)")
  }
}

@Test func aReadCarriesRecordsAndSettingsEachOnItsOwnSwitch() throws {
  let page = try fixture("history")
  let read = CloudConversation(page)
  #expect(read.records?.map(\.state) == [.finished, .interrupted, .started, .held])
  #expect(read.notice?.messageID == "interrupted" && read.notice?.canRetry == true)
  #expect(read.queue.rows.map(\.id) == ["queue-1"])
  #expect(read.settings?.revision == 41 && read.settings?.fixed == ["access"])
  #expect(read.settings?.settings == page["conversationSettings"]["settings"])
  let noRecords = CloudConversation(page.setting("messageRecordVersion", to: .null))
  #expect(noRecords.records == nil && noRecords.settings?.revision == 41)
  let noSettings = CloudConversation(page.setting("conversationSettingsVersion", to: .null))
  #expect(noSettings.records?.count == 4 && noSettings.settings == nil)
  #expect(noSettings.after(read).settings == nil)
}

@Test func anOlderViewOfTheSettingsNeverReplacesANewerOne() throws {
  let page = try fixture("history")
  let older = page["conversationSettings"].setting("revision", to: .number(40))
  let read = CloudConversation(page)
  #expect(read.with(try #require(CloudSettings(older))).settings?.revision == 41)
  #expect(
    CloudConversation(page.setting("conversationSettings", to: older)).after(read).settings?
      .revision == 41)
}

@Test func whatAMessageWaitsForDecidesWhereItShows() {
  func held(_ reason: String) -> MessageRecord {
    record(["state": .string("held"), "heldReason": .string(reason)])
  }
  #expect(held("computer-asleep").onItsWay && held("computer-updating").onItsWay)
  #expect(held("turn-running").wait == .turn && held("solar-flare").wait == .turn)
  #expect(held("plan-or-credits-needed").wait == .person)
  #expect(held("plan-or-credits-needed").waitText != nil && held("turn-running").waitText == nil)
  #expect(record(["state": .string("accepted")]).onItsWay)
  #expect(record(["state": .string("teleporting")]).state == .other)
  #expect(!record(["state": .string("finished")]).onItsWay)
}

@Test func aPickNamesOnlyWhatChanged() throws {
  let picks = try fixture("picks")
  let before: JSONValue = .object([
    "harness": .string("claude-code"), "model": .string("claude-opus-5-6"),
    "reasoning": .string("low"), "modelOptions": .object([:]), "sandbox": .string("workspace-write"),
    "plan": .bool(false), "payer": .object(["kind": .string("credits")]),
  ])
  func pick(_ key: String, _ value: JSONValue) -> JSONValue {
    CloudMessages.pick(from: before, to: before.setting(key, to: value))
  }
  #expect(pick("reasoning", .string("high")) == picks["model"])
  #expect(pick("sandbox", .string("auto")) == picks["access"])
  #expect(pick("plan", .bool(true)) == picks["plan"])
  #expect(CloudMessages.pick(from: before, to: before) == picks["nothing"])
  #expect(pick("model", .string("other"))["model"]["payer"] == .null)
}

@Test func onlyAClearRefusalIsFinal() {
  #expect(
    CloudSendFailure(ClientError("Needs a plan", code: "workspace_plan_required", status: 402))
      == .refused("Needs a plan"))
  for status in [401, 408, 429, 500, 503] {
    #expect(CloudSendFailure(ClientError("x", status: status)) == .noAnswer)
  }
  #expect(
    CloudSendFailure(ClientError("x", code: "cloud_task_session_not_registered", status: 409))
      == .noAnswer)
  #expect(CloudSendFailure(URLError(.timedOut)) == .noAnswer)
  #expect(CloudSendFailure(URLError(.notConnectedToInternet)) == .offline)
}

@Test func aMessageKeepsTheRequestOfItsFirstAttempt() async throws {
  let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: folder) }
  let store = try ArchiveStore(directory: folder, key: Data(repeating: 7, count: 32))
  let message = PendingMessage(sessionID: "s", text: "Hi")
  try await store.enqueue(message)
  let first: JSONValue = .object(["commandId": .string("first")])
  let kept = try await store.attempt(message.id, sessionID: "s", request: first)
  #expect(kept?.request == first && kept?.delivery == .uncertain)
  try await store.requeue(message.id, sessionID: "s")
  let again = try await store.attempt(message.id, sessionID: "s", request: .null)
  #expect(again?.request == first)
  try await store.reject(message.id, sessionID: "s", reason: "Needs a plan")
  let refused = try await store.load("s").pending.first
  #expect(refused?.rejected == "Needs a plan" && refused?.delivery == .queued)
  let changed: JSONValue = .object(["commandId": .string("changed")])
  #expect(try await store.attempt(message.id, sessionID: "s", request: changed)?.request == changed)
  let waiting = try await store.load("s").pending
  #expect(waiting.count == 1 && waiting.first?.rejected == nil)
}
