import Foundation
import Testing

@testable import ZuseCore

private func json(_ text: String) -> JSONValue {
  (try? JSONDecoder().decode(JSONValue.self, from: Data(text.utf8))) ?? .null
}
private func record(_ fields: [String: JSONValue]) -> MessageRecord {
  MessageRecord(
    .object(
      ["messageId": .string("m"), "sessionId": .string("s"), "input": .object(["text": .string("Hi")])]
        .merging(fields) { $1 }))!
}
private func reply(_ status: Int, _ body: String) -> (status: Int, body: Data)? {
  (status, Data(body.utf8))
}

@Test func aMessageIsTheSameBytesEveryTimeItIsBuilt() throws {
  let settings = json(
    #"{"harness":"claude-code","model":"opus","sandbox":"workspace-write","plan":false,"cwd":"/x"}"#)
  let once = try CloudMessages.submit(
    messageID: "m1", text: "Fix the build", files: ["/uploads/a.png"], settings: settings,
    intent: .queue)
  for _ in 0..<20 {
    #expect(
      try CloudMessages.submit(
        messageID: "m1", text: "Fix the build", files: ["/uploads/a.png"], settings: settings,
        intent: .queue) == once)
  }
  let sent = json(once)
  #expect(sent["messageId"].string == "m1" && sent["intent"].string == "queue")
  #expect(sent["content"]["text"].string == "Fix the build")
  #expect(sent["content"]["computerFiles"] == .array([.string("/uploads/a.png")]))
  #expect(sent["content"]["asGoal"] == .bool(false))
  // Only what is a setting goes along.
  #expect(sent["settings"]["model"].string == "opus" && sent["settings"]["cwd"] == .null)
  let plain = json(try CloudMessages.submit(messageID: "m2", text: "", files: ["/a"], intent: .run))
  #expect(plain["settings"] == .null && plain["intent"].string == "run")
  #expect(plain["content"]["text"].string == "Please review the attached files.")
  #expect(json(String(decoding: CloudMessages.act(.sendNow), as: UTF8.self))["verb"]["type"].string == "send-now")
}

@Test func onlyAReceiptOrARefusalIsAnAnswer() {
  #expect(
    CloudMessages.answer(
      reply(200, #"{"messageId":"m","state":"held","heldReason":"solar-flare","attempt":1,"revision":4}"#),
      messageID: "m") == .receipt(.init(messageID: "m", state: .held)))
  // A state from a newer server is still a receipt: the message is the server's.
  #expect(
    CloudMessages.answer(reply(200, #"{"messageId":"m","state":"teleporting"}"#), messageID: "m")
      == .receipt(.init(messageID: "m", state: .other)))
  #expect(
    CloudMessages.answer(
      reply(402, #"{"reason":"plan-or-credits-needed","code":"workspace_plan_required"}"#),
      messageID: "m") == .refusal(.init(reason: "plan-or-credits-needed", code: "workspace_plan_required")))
  let none: [(status: Int, body: Data)?] = [
    nil, reply(500, "{}"), reply(503, #"{"reason":"invalid","code":"x"}"#), reply(404, ""),
    reply(404, #"{"error":"not_found"}"#), reply(401, #"{"error":"unauthorized"}"#),
    reply(200, "<html>"), reply(200, "{}"), reply(200, #"{"messageId":"other","state":"accepted"}"#),
    reply(409, #"{"reason":"invalid"}"#),
  ]
  for reply in none { #expect(CloudMessages.answer(reply, messageID: "m") == .none) }
}

@Test func aRefusalSaysWhyInWordsWhateverTheReason() {
  let known = [
    "invalid", "not-allowed", "conversation-unavailable", "model-not-offered",
    "agent-not-connected", "file-missing", "plan-or-credits-needed", "message-changed",
  ]
  let general = CloudMessages.Refusal(reason: "solar-flare", code: "x").words
  #expect(!general.isEmpty)
  for reason in known {
    #expect(CloudMessages.Refusal(reason: reason, code: "x").words != general, "\(reason)")
  }
}

@Test func recordsReadsBuildUpTheConversation() {
  var chat = CloudConversation()
  let more = chat.merge(
    json(
      #"{"records":[{"messageId":"a","state":"held","heldReason":"turn-running","revision":3,"acceptedAt":1,"input":{"text":"A"}},{"state":"accepted"},{"messageId":"b","state":"interrupted","noticeOpen":true,"canRetry":true,"revision":4,"acceptedAt":2}],"revision":4,"more":true,"settings":{"settings":{"model":"opus"},"revision":41,"fixed":["access"]}}"#
    ))
  #expect(more && chat.revision == 4 && chat.records.map(\.messageID) == ["a", "b"])
  #expect(chat.queue.rows.map(\.messageID) == ["a"] && chat.notice?.messageID == "b")
  #expect(chat.settings?.revision == 41 && chat.settings?.fixed == ["access"])
  // The next read changes what it names and keeps the rest; older settings never replace newer.
  let done = chat.merge(
    json(
      #"{"records":[{"messageId":"a","state":"started","revision":5,"acceptedAt":1}],"revision":5,"settings":{"settings":{"model":"old"},"revision":40}}"#
    ))
  #expect(!done && chat.revision == 5 && chat.record("a")?.state == .started)
  #expect(chat.queue.rows.isEmpty && chat.records.count == 2 && chat.settings?.revision == 41)
  // Nothing in a read is required.
  #expect(!chat.merge(.null) && !chat.merge(json("{}")) && chat.records.count == 2)
  #expect(
    CloudMessages.recordsPath(workspaceID: "w", sessionID: "s", since: 5, ids: ["a", "b-1"])
      == "/v1/cloud/workspaces/w/conversations/s/messages?limit=200&since=5&ids=a,b%2D1")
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
  // Missing optional fields and unknown codes read as something, never as a crash.
  let bare = record([:])
  #expect(bare.state == .other && bare.attempt == 1 && bare.heldReason == nil && !bare.endText.isEmpty)
  #expect(record(["state": .string("failed"), "outcomeCode": .string("solar_flare")]).endText == "This message failed")
}
