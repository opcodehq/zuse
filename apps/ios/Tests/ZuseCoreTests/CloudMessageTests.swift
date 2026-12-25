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

/// The files the Rust contract is held to (crates/protocol/fixtures/messages), so the two can't
/// drift.
func contractFixture(_ name: String) throws -> JSONValue {
  var folders: [URL] = []
  var folder = URL(fileURLWithPath: #filePath).resolvingSymlinksInPath().deletingLastPathComponent()
  for _ in 0..<12 {
    folders.append(folder)
    folder.deleteLastPathComponent()
  }
  for folder in folders {
    let file = folder.appendingPathComponent("crates/protocol/fixtures/messages/\(name).json")
    if let data = try? Data(contentsOf: file) {
      return try JSONDecoder().decode(JSONValue.self, from: data)
    }
  }
  throw ClientError("No fixture \(name)")
}
private func entries(_ fixture: JSONValue) -> [(name: String, value: JSONValue)] {
  guard case .object(let fields) = fixture else { return [] }
  return fields.filter { !$0.key.hasPrefix("_") }.map { ($0.key, $0.value) }
}

@Test func aMessageIsTheRequestTheContractNames() throws {
  let requests = try contractFixture("requests")
  let settings = requests["submit-run"]["body"]["settings"]
  for (name, intent) in [
    ("submit-run", CloudMessages.Intent.run), ("submit-queue", .queue),
    ("submit-join-turn", .joinTurn),
  ] {
    let sent = try CloudMessages.submit(
      messageID: "message-1", text: "Fix the build", settings: settings, intent: intent)
    #expect(json(sent) == requests[name]["body"], "\(name)")
  }
  #expect(
    json(try CloudMessages.submit(messageID: "message-1", text: "Fix the build", intent: .run))
      == requests["submit-on-conversation-settings"]["body"])
  // A phone's files are on the chat's computer already.
  let files = json(
    try CloudMessages.submit(
      messageID: "message-1", text: "Look at this", files: ["/home/zuse/uploads/trace.log"],
      settings: settings, intent: .run))
  #expect(
    files
      == requests["submit-with-files"]["body"].setting(
        "content",
        to: requests["submit-with-files"]["body"]["content"].setting("attachments", to: .array([]))))
  for verb in [CloudMessages.Verb.cancel, .retry, .dismiss, .sendNow, .joinTurn] {
    #expect(
      json(String(decoding: CloudMessages.act(verb), as: UTF8.self))
        == requests["act-\(verb.rawValue)"]["body"], "\(verb)")
  }
  #expect(
    CloudMessages.path(workspaceID: "ws-1", sessionID: "session-1")
      == requests["submit-run"]["path"].string)
  #expect(
    CloudMessages.actPath(workspaceID: "ws-1", sessionID: "session-1", messageID: "message-1")
      == requests["act-cancel"]["path"].string)
  #expect(
    CloudMessages.recordsPath(workspaceID: "ws-1", sessionID: "session-1", since: 41)
      == requests["read-since"]["path"].string)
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
  // Only what is a setting goes along.
  #expect(json(once)["settings"]["model"].string == "opus" && json(once)["settings"]["cwd"] == .null)
  let plain = json(try CloudMessages.submit(messageID: "m2", text: "", files: ["/a"], intent: .run))
  #expect(plain["content"]["text"].string == "Please review the attached files.")
}

@Test func everyReplyOfTheContractIsReadAsItSays() throws {
  for (name, reply) in entries(try contractFixture("replies")) {
    var body = Data()
    if let text = reply["body"].string {
      body = Data(text.utf8)
    } else if reply["body"] != .null {
      body = try JSONEncoder().encode(reply["body"])
    }
    let status = reply["status"].int ?? 0
    let answer = CloudMessages.answer(status == 0 ? nil : (status, body), messageID: "message-1")
    switch (reply["answer"].string, answer) {
    case ("receipt", .receipt(let receipt)):
      #expect(receipt.cancelled == (reply["body"]["state"].string == "cancelled"), "\(name)")
    case ("refused", .refusal(let refusal)):
      #expect(refusal.reason == reply["body"]["reason"].string, "\(name)")
    case ("none", .none): break
    default: Issue.record("\(name) read as \(answer)")
    }
  }
  for (name, refusal) in entries(try contractFixture("refusals")) {
    let answer = CloudMessages.answer(
      (refusal["status"].int ?? 0, try JSONEncoder().encode(refusal["body"])), messageID: "m")
    guard case .refusal(let read) = answer else {
      Issue.record("\(name) read as \(answer)")
      continue
    }
    #expect(read.code == refusal["body"]["code"].string && !read.words.isEmpty, "\(name)")
  }
}

@Test func theContractsRecordsAreRead() throws {
  let records = try contractFixture("records")
  var chat = CloudConversation()
  chat.merge(records["first"])
  #expect(chat.records.map(\.state) == [.finished, .interrupted, .started, .held])
  #expect(chat.notices.map(\.messageID) == ["interrupted"] && chat.notices[0].canRetry)
  #expect(chat.queue.rows.map(\.messageID) == ["waiting"])
  #expect(chat.revision == records["first"]["revision"].int)
  for (name, read) in entries(records) {
    var next = chat
    next.merge(read)
    #expect(next.revision != nil, "\(name)")
  }
}

/// A file of crates/message-trace/fixtures. Missing is a failure, never a skip.
private func traceFixture(_ name: String) throws -> [JSONValue] {
  var folders: [URL] = []
  var folder = URL(fileURLWithPath: #filePath).resolvingSymlinksInPath().deletingLastPathComponent()
  for _ in 0..<12 {
    folders.append(folder.appendingPathComponent("crates/message-trace/fixtures"))
    folder.deleteLastPathComponent()
  }
  for folder in folders {
    if let data = try? Data(contentsOf: folder.appendingPathComponent(name)) {
      return try JSONDecoder().decode(JSONValue.self, from: data).array
    }
  }
  throw ClientError("No \(name)")
}

@Test func aReferenceIsWhatTheServersLogHas() throws {
  let vectors = try traceFixture("references.json")
  #expect(vectors.count >= 6)
  for vector in vectors {
    let id = try #require(vector["messageId"].string)
    #expect(CloudMessages.reference(of: id) == vector["ref"].string, "\(id)")
  }
  #expect(
    CloudMessages.Refusal(reason: "invalid", code: "cloud_task_input_too_large").detail(of: "m-1")
      == "(invalid) Reference: MHGV8WPB")
}

@Test func theCodeTableIsTheSharedOne() throws {
  let codes = try traceFixture("codes.json")
  #expect(!codes.isEmpty && codes.count == MessageCodes.texts.count)
  for code in codes {
    let name = try #require(code["code"].string)
    #expect(MessageCodes.texts[name] == code["text"].string, "\(name)")
    #expect(MessageCodes.waiting.contains(name) == (code["class"].string == "waiting"), "\(name)")
  }
  // A code nobody knows still says something, and is shown itself.
  #expect(MessageCodes.text("solar-flare") == "Something went wrong")
  #expect(MessageCodes.reference("solar-flare", of: "m-1") == "(solar-flare) Reference: MHGV8WPB")
}

@Test func onlyAReceiptOrARefusalIsAnAnswer() {
  #expect(
    CloudMessages.answer(reply(200, #"{"messageId":"m","state":"accepted"}"#), messageID: "m")
      == .receipt(.init(messageID: "m", state: .accepted)))
  // A receipt for another message is not this one's.
  #expect(
    CloudMessages.answer(reply(200, #"{"messageId":"other","state":"accepted"}"#), messageID: "m")
      == .none)
  #expect(CloudMessages.answer(reply(409, #"{"reason":"invalid"}"#), messageID: "m") == .none)
  #expect(CloudMessages.answer(reply(401, #"{"error":"unauthorized"}"#), messageID: "m") == .none)
}

@Test func aRefusalSaysWhyInWordsWhateverTheReason() throws {
  let general = CloudMessages.Refusal(reason: "solar-flare", code: "x").words
  #expect(general == "Something went wrong")
  // Every reason the contract names has words of its own.
  guard case .object(let refusals) = try contractFixture("refusals") else { return }
  for (name, refusal) in refusals where !name.hasPrefix("_") && name != "from-a-newer-server" {
    let reason = refusal["body"]["reason"].string ?? ""
    #expect(CloudMessages.Refusal(reason: reason, code: "x").words != general, "\(name)")
  }
}

@Test func recordsReadsBuildUpTheConversation() {
  var chat = CloudConversation()
  let more = chat.merge(
    json(
      #"{"records":[{"messageId":"a","state":"held","heldReason":"turn-running","intent":"queue","revision":3,"acceptedAt":1,"input":{"text":"A"}},{"state":"accepted"},{"messageId":"b","state":"interrupted","noticeOpen":true,"canRetry":true,"revision":4,"acceptedAt":2}],"revision":4,"more":true,"settings":{"settings":{"model":"opus"},"revision":41,"fixed":["access"]}}"#
    ))
  #expect(more && chat.revision == 4 && chat.records.map(\.messageID) == ["a", "b"])
  #expect(chat.queue.rows.map(\.messageID) == ["a"] && chat.notices.map(\.messageID) == ["b"])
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
}

@Test func whereTheServerPlacedAMessageDecidesWhereItShows() {
  func held(_ id: String, _ reason: String, _ intent: String) -> JSONValue {
    .object([
      "messageId": .string(id), "sessionId": .string("s"), "state": .string("held"),
      "heldReason": .string(reason), "intent": .string(intent), "origin": .string("somewhere-new"),
      "revision": .number(1), "acceptedAt": .number(1), "input": .object(["text": .string(id)]),
    ])
  }
  func read(_ records: [JSONValue], paused: Bool = false) -> JSONValue {
    var fields: [String: JSONValue] = ["records": .array(records), "revision": .number(1)]
    if paused { fields["paused"] = .object([:]) }
    return .object(fields)
  }
  var chat = CloudConversation()
  chat.merge(
    read([
      held("waits-for-its-computer", "computer-asleep", "queue"),
      held("next-to-run", "turn-running", "run"),
      held("edited-elsewhere", "being-edited", "queue"),
      held("needs-credits", "plan-or-credits-needed", "run"),
      held("new-to-this-app", "solar-flare", "run"),
      held("computer-wakes", "computer-waking", "run"),
    ]))
  // Whatever does not pass by itself is said, a reason nobody here has heard of included.
  #expect(chat.held.map(\.messageID) == ["needs-credits", "new-to-this-app"])
  #expect(
    chat.record("new-to-this-app")?.waitText
      == "Something went wrong (solar-flare) Reference: "
      + CloudMessages.reference(of: "new-to-this-app"))
  // A queue row is what the server placed in the queue, whatever it is held for.
  #expect(
    Set(chat.queue.rows.map(\.messageID)) == ["waits-for-its-computer", "edited-elsewhere"])
  // A lease of the released app never blocks a row here.
  #expect(chat.queue.rows.allSatisfy { !$0.editing })
  // An ordinary queue row says nothing more; what only a person can clear says why.
  #expect(chat.queue.rows.allSatisfy { $0.waitText == nil })
  #expect(
    chat.record("needs-credits")?.waitText
      == "A plan or more credits are needed to run this. (plan-or-credits-needed) Reference: "
      + CloudMessages.reference(of: "needs-credits"))
  #expect(chat.record("next-to-run")?.onItsWay == true)
  // A queue row follows the same rule: a reason nobody here has heard of is said on the row,
  // and what the queue shows itself (its pause) is not.
  var queued = CloudConversation()
  queued.merge(
    read([
      held("row-new-to-this-app", "solar-flare", "queue"),
      held("row-paused", "paused-by-person", "queue"),
      held("row-behind-a-turn", "turn-running", "queue"),
    ]))
  let said = Dictionary(
    uniqueKeysWithValues: queued.queue.rows.map { ($0.messageID, $0.waitText ?? "") })
  #expect(
    said == [
      "row-new-to-this-app": "Something went wrong (solar-flare) Reference: "
        + CloudMessages.reference(of: "row-new-to-this-app"),
      "row-paused": "", "row-behind-a-turn": "",
    ])
  // The queue is paused when the read says so, and no longer when the next does not.
  #expect(!chat.queue.paused)
  chat.merge(read([], paused: true))
  #expect(chat.queue.paused)
  chat.merge(read([]))
  #expect(!chat.queue.paused)
  // A listed code's sentence wins over its reason's.
  #expect(
    CloudMessages.Refusal(
      reason: "conversation-unavailable", code: "cloud_computer_recreate_required"
    ).words == "This computer is too old to bring back. Create a new computer to continue.")
  #expect(record(["state": .string("accepted")]).onItsWay)
  #expect(record(["state": .string("teleporting")]).state == .other)
  #expect(!record(["state": .string("finished")]).onItsWay)
  // Missing optional fields and unknown codes read as something, never as a crash.
  let bare = record([:])
  #expect(bare.state == .other && bare.attempt == 1 && bare.heldReason == nil && !bare.endText.isEmpty)
  #expect(record(["state": .string("failed"), "outcomeCode": .string("solar_flare")]).endText == "Something went wrong")
}

@Test func aMessageStoppedBeforeTheAgentReadItSaysSoAndCanBeRetried() {
  let stopped = record([
    "state": .string("interrupted"), "outcomeCode": .string("stopped"),
    "canRetry": .bool(true), "noticeOpen": .bool(true),
  ])
  #expect(stopped.endText == "Message stopped\nIt was stopped before the agent read it. Retry to send it again.")
  let ended = stopped.endedMessage(in: "s").content["_ended"]
  #expect(ended["reason"].string == stopped.endText)
  #expect(ended["retry"].bool && ended["dismiss"].bool)
}

@Test func anUnknownOrOddlyTypedOptionalFieldNeverMakesAMessageUnreadable() {
  let odd: [JSONValue] = [
    .null, .bool(true), .number(7), .string("phase-of-the-moon"), .array([.number(1)]),
    .object(["why": .string("x")]),
  ]
  let optional = [
    "sessionId", "heldReason", "outcomeCode", "noticeOpen", "canRetry", "attempt", "revision",
    "position", "queueId", "acceptedAt", "input", "origin", "intent", "settingsKept", "new-field",
  ]
  for field in optional {
    for value in odd {
      let sent: [String: JSONValue] = [
        "messageId": .string("m"), "state": .string("delivered"), field: value,
      ]
      var chat = CloudConversation()
      chat.merge(.object(["records": .array([.object(sent)]), "revision": .number(1)]))
      #expect(chat.record("m")?.state == .delivered, "\(field) \(value)")
      let reply = (status: 200, body: (try? JSONEncoder().encode(JSONValue.object(sent))) ?? Data())
      guard case .receipt(let receipt) = CloudMessages.answer(reply, messageID: "m") else {
        Issue.record("a receipt with \(field) \(value) is no answer")
        continue
      }
      #expect(receipt.state == .delivered)
    }
  }
}

@Test func aMessageThatRanOnTheChatsOwnSettingsSaysSoUnderItself() throws {
  // The contract's own examples say it, in the receipt and in the record.
  var words: [String] = []
  for (name, reply) in entries(try contractFixture("replies"))
  where reply["body"]["settingsKept"] != .null {
    let id = reply["body"]["messageId"].string ?? ""
    let answer = CloudMessages.answer(
      (200, try JSONEncoder().encode(reply["body"])), messageID: id)
    guard case .receipt(let receipt) = answer else {
      Issue.record("\(name) read as \(answer)")
      continue
    }
    words.append(receipt.settingsKept ?? "-")
  }
  #expect(words == ["model-not-offered"])
  var chat = CloudConversation()
  for (_, read) in entries(try contractFixture("records")) { chat.merge(read) }
  #expect(chat.settingsKept == ["steered-keeping-the-settings"])

  func message(_ id: String) -> ChatMessage {
    ChatMessage(
      id: id + ":t0", sessionId: "s", role: "user",
      content: .object([
        "_tag": .string("text"), "text": .string(id), "_entryId": .string(id),
      ]), createdAt: "")
  }
  // Whatever the word, also once it finished, and under that message only.
  for word in ["model-not-offered", "phase-of-the-moon"] {
    var chat = CloudConversation()
    chat.merge(
      json(
        #"{"records":[{"messageId":"a","state":"finished","revision":1},{"messageId":"b","state":"finished","revision":2,"settingsKept":"\#(word)"}],"revision":2}"#
      ))
    let notes = ChatTimeline.project(
      ChatTimeline.marking([message("a"), message("b")], settingsKept: chat.settingsKept)
    ).compactMap { item -> String? in
      guard case .user(let user) = item else { return nil }
      return user.note ?? "-"
    }
    #expect(
      notes == [
        "-", "That model isn't available. This message ran on the chat's current one.",
      ])
  }
}

@Test func whatWasPickedForAMessageGoesWhenTheChatKeptItsOwnSettings() {
  let saved = json(#"{"harness":"claude-code","model":"opus","reasoning":"low"}"#)
  let sent = json(#"{"harness":"claude-code","model":"gone"}"#)
  var choices = CloudChatChoices()
  choices.pick(.model, "gone", chat: "s", saved: "opus")
  #expect(choices.applied(to: saved, chat: "s")["model"].string == "gone")
  let elsewhere = choices.drop(sent, chat: "other")
  let here = choices.drop(sent, chat: "s")
  #expect(!elsewhere && here)
  #expect(choices.applied(to: saved, chat: "s") == saved)
  // Another model picked since stays picked.
  choices.pick(.model, "haiku", chat: "s", saved: "opus")
  let since = choices.drop(sent, chat: "s")
  #expect(!since)
  #expect(choices.applied(to: saved, chat: "s")["model"].string == "haiku")
}

@Test func aMessageTakenBackStaysOffTheScreenWhateverALateReadSays() {
  let read = json(
    #"{"records":[{"messageId":"a","state":"held","intent":"queue","revision":3},{"messageId":"b","state":"held","intent":"queue","revision":3}],"revision":3}"#
  )
  var chat = CloudConversation()
  chat.merge(read)
  chat.takeBack("a")
  #expect(chat.queue.rows.map(\.messageID) == ["b"])
  chat.merge(read)
  #expect(chat.records.map(\.messageID) == ["b"])
}

@Test func anAnswerIsWhatWasTypedOrTheChosenOptionsAndNeverEmpty() throws {
  // As every built-in agent question is sent: marked multiline, with options.
  let questions = [
    json(#"{"id":"q","question":"Which?","options":["Red","Blue"],"multiline":true}"#)
  ]
  func labels(_ answer: String) throws -> [String] {
    try CanonicalWorkspace.answerCommand(
      requestID: "r", questions: questions, answers: [json(answer)])["answers"].array
      .flatMap { $0["labels"].array.compactMap(\.string) }
  }
  #expect(try labels(#"{"questionIndex":0,"selected":[1]}"#) == ["Blue"])
  #expect(try labels(#"{"questionIndex":0,"selected":[1],"other":"  "}"#) == ["Blue"])
  #expect(try labels(#"{"questionIndex":0,"selected":[1],"other":" Green "}"#) == ["Green"])
  #expect(try labels(#"{"questionIndex":0,"selected":[],"other":"Green"}"#) == ["Green"])
  #expect(throws: ClientError.self) { try labels(#"{"questionIndex":0,"selected":[]}"#) }
  // A choose-all question takes the ticked options and what was typed as one more.
  let all = [
    json(#"{"id":"q","question":"Which?","options":["Red","Blue"],"multiSelect":true}"#)
  ]
  func ticked(_ answer: String) throws -> [String] {
    try CanonicalWorkspace.answerCommand(
      requestID: "r", questions: all, answers: [json(answer)])["answers"].array
      .flatMap { $0["labels"].array.compactMap(\.string) }
  }
  #expect(
    try ticked(#"{"questionIndex":0,"selected":[0,1],"other":" Green "}"#)
      == ["Red", "Blue", "Green"])
  #expect(try ticked(#"{"questionIndex":0,"selected":[],"other":"Green"}"#) == ["Green"])
  #expect(throws: ClientError.self) { try ticked(#"{"questionIndex":0,"selected":[]}"#) }
  #expect(throws: ClientError.self) {
    try labels(#"{"questionIndex":0,"selected":[],"other":" "}"#)
  }
  #expect(throws: ClientError.self) {
    try CanonicalWorkspace.answerCommand(requestID: "r", questions: questions, answers: [])
  }
}

@Test func everyMessageThatNeverRanShowsInItsPlaceWithItsOwnReason() {
  func row(_ id: String, _ role: String, at: Int) -> ChatMessage {
    ChatMessage(
      id: id + ":t0", sessionId: "s", role: role,
      content: .object([
        "_tag": .string("text"), "text": .string(id), "_entryId": .string(id),
        "_createdAt": .number(Double(at)),
      ]), createdAt: "")
  }
  let read = json(
    #"{"records":[{"messageId":"c","state":"interrupted","outcomeCode":"runtime_lost","noticeOpen":true,"canRetry":true,"revision":3,"acceptedAt":60,"input":{"text":"C","computerFiles":["/home/zuse/uploads/1a2b3c4d-trace.log"]}},{"messageId":"a","state":"failed","revision":1,"acceptedAt":15,"input":{"text":"","attachments":[{"assetId":"x","originalName":"shot.png"}]}},{"messageId":"b","state":"failed","outcomeCode":"model_capacity","noticeOpen":true,"revision":2,"acceptedAt":50,"input":{"text":"B"}},{"messageId":"ran","state":"failed","noticeOpen":true,"startedAt":21,"revision":2,"acceptedAt":20,"input":{"text":"Ran"}},{"messageId":"next","state":"delivered","revision":4,"acceptedAt":55,"input":{"text":"N"}}],"revision":4}"#
  )
  var chat = CloudConversation()
  chat.merge(read)
  let transcript = [
    row("one", "user", at: 10), row("answer", "assistant", at: 20), row("two", "user", at: 30),
    row("reply", "assistant", at: 40),
  ]
  func texts(_ messages: [ChatMessage]) -> [String] {
    messages.map { $0.content["text"].string ?? "-" }
  }
  let placed = chat.placed(
    in: transcript, sending: [row("next", "user", at: 55)], sessionID: "s")
  // One is where it was sent, and never inside the turn that ran then; the last two follow all.
  #expect(texts(placed.messages) == ["one", "answer", "shot.png", "two", "reply"])
  #expect(texts(placed.after) == ["B", "next", "C"])
  let shown = ChatTimeline.project(placed.after).compactMap { item -> TimelineUser.Ended? in
    guard case .user(let user) = item else { return nil }
    return user.ended
  }
  #expect(shown.map(\.reason) == ["Model at capacity", "The computer was lost while working on this."])
  #expect(
    shown.map(\.reference) == [
      "(model_capacity) Reference: " + CloudMessages.reference(of: "b"),
      "(runtime_lost) Reference: " + CloudMessages.reference(of: "c"),
    ])
  #expect(shown.map(\.canRetry) == [false, true] && shown.map(\.canDismiss) == [true, true])
  #expect(shown.map(\.files) == ["", "trace.log"])
  // Once: a transcript that has one shows it itself.
  let there = chat.placed(in: transcript + [row("b", "user", at: 50)], sessionID: "s")
  #expect(texts(there.messages) == ["one", "answer", "shot.png", "two", "reply", "b"])
  #expect(texts(there.after) == ["C"])
}

@Test func whatAnInternDeliversByItselfIsNeverThePersons() {
  // The table every app is held to; no text is read, so each says the header a report carries.
  let hidden = ["report", "own-thread", "self-started"]
  let others = [
    "app", "chat", "launch", "thread", "automation", "pull-request", "a-new-word", "none",
  ]
  func read(_ state: String, _ more: String, intent: String = "queue") -> CloudConversation {
    let records = (hidden + others).enumerated().map { index, origin in
      let word = origin == "none" ? "" : #","origin":"\#(origin)""#
      return
        #"{"messageId":"\#(origin)","state":"\#(state)","intent":"\#(intent)","position":\#(index),"revision":1,"acceptedAt":\#(index + 1)\#(word)\#(more),"input":{"text":"[Message from Zapper {}]\n\nDone"}}"#
    }
    var chat = CloudConversation()
    chat.merge(json(#"{"records":[\#(records.joined(separator: ","))],"revision":1}"#))
    return chat
  }
  #expect(read("held", #","heldReason":"turn-running""#).queue.rows.map(\.messageID) == others)
  for state in ["failed", "interrupted"] {
    let ended = read(state, #","noticeOpen":true,"canRetry":true"#)
    let shown = ended.placed(in: [], sessionID: "s").after.map { $0.content["_entryId"].string }
    #expect(shown == others)
    #expect(ended.notices.map(\.messageID) == others)
  }
  // Held for a person, or on its way: why is said, and its words never are.
  let held = read("held", #","heldReason":"plan-or-credits-needed""#, intent: "run")
  #expect(held.held.map(\.messageID) == hidden + others)
  #expect(held.held.allSatisfy { $0.waitText != nil })
  #expect(held.held.filter { $0.shownWords != nil }.map(\.messageID) == others)
  #expect(held.onTheirWay.map(\.messageID) == others)
}

private func written(_ text: String, id: String = "m") -> ChatMessage {
  ChatMessage(
    id: id + ":t0", sessionId: "s", role: "user",
    content: .object(["_tag": .string("text"), "text": .string(text), "_entryId": .string(id)]),
    createdAt: "")
}
private func users(_ messages: [ChatMessage]) -> [TimelineUser] {
  ChatTimeline.project(messages).compactMap { if case .user(let user) = $0 { user } else { nil } }
}

@Test func aHeaderShowsAsItsSenderAndWordsInTheCasesEveryAppIsHeldTo() throws {
  let cases = entries(try contractFixture("sender-headers"))
  #expect(cases.count >= 25)
  for (name, value) in cases {
    let text = try #require(value["text"].string)
    let shown = value["shown"]
    let sent = SentMessage(text)
    #expect(sent?.name == shown["name"].string, "\(name)")
    #expect(sent?.text == shown["text"].string, "\(name)")
    #expect(sent?.report == shown["report"].string, "\(name)")
    // The transcript's row is read the same way.
    let user = try #require(users([written(text)]).first, "\(name)")
    #expect(user.text == shown["text"].string ?? text, "\(name)")
    #expect(user.sender == shown["name"].string, "\(name)")
    #expect(user.report == shown["report"].string, "\(name)")
  }
}

@Test func whatAskedAnInternToSpeakFirstDrawsNothing() {
  for id in ["zapper-introduction-c", "intern-introduction-c"] {
    #expect(users([written("Introduce yourself", id: id)]).isEmpty)
  }
  #expect(users([written("Introduce yourself")]).count == 1)
}

@Test func aMessageOnItsWaySaysItsFiles() throws {
  let paths = JSONValue.array([.string("/home/zuse/uploads/1a2b3c4d-trace.log")])
  func row(_ text: String) throws -> TimelineUser {
    let sent = record([
      "state": .string("accepted"),
      "input": .object(["text": .string(text), "computerFiles": paths]),
    ])
    let message = try #require(sent.sendingMessage(in: "s"))
    return try #require(users([message]).first)
  }
  let worded = try row("Look at this")
  #expect(worded.text == "Look at this" && worded.files == "trace.log" && worded.sending)
  // With no words, its names are the bubble.
  let wordless = try row("Please review the attached files.")
  #expect(wordless.text == "trace.log" && wordless.files.isEmpty)
}

@Test func aMessageThatWaitsForAPersonIsNotAtWork() {
  func waits(_ reason: String) -> Bool {
    var chat = CloudConversation()
    chat.merge(
      json(
        #"{"records":[{"messageId":"m","state":"held","heldReason":"\#(reason)","intent":"run","revision":1,"acceptedAt":1,"input":{"text":"Hi"}}],"revision":1}"#
      ))
    return chat.waitsForPerson
  }
  for reason in ["plan-or-credits-needed", "sender-access-changed", "paused-by-person", "new-one"] {
    #expect(waits(reason), "\(reason)")
  }
  for reason in MessageCodes.waiting { #expect(!waits(reason), "\(reason)") }
}

@Test func onlyAChatThatIsNotThereIsGone() {
  let gone = ClientError(
    "x", code: "access-unavailable", status: 404, reason: "conversation-unavailable")
  #expect(CloudClient.chatIsGone(gone))
  // A computer that moves, a route a server doesn't have, an outage.
  #expect(!CloudClient.chatIsGone(ClientError("x", status: 409, reason: "conversation-unavailable")))
  #expect(!CloudClient.chatIsGone(ClientError("x", code: "access-unavailable", status: 404)))
  #expect(!CloudClient.chatIsGone(URLError(.timedOut)))
  #expect(MessageCodes.chatGone == "This chat is no longer available. (conversation-unavailable)")
}

@Test func aChatsModelsAreListedAsTheDesktopListsThem() throws {
  let cases = entries(try contractFixture("chat-models"))
  #expect(cases.count >= 7)
  for (name, value) in cases {
    let listed = try value["answer"].decode(CloudChatModels.self).listed
    let shown = listed.providers.map { agent in
      JSONValue.object([
        "id": .string(agent.id), "name": .string(agent.name),
        "defaultModel": .string(agent.defaultModel),
        "models": .array(agent.models.map { .string($0.id) }),
      ])
    }
    #expect(JSONValue.array(shown) == value["shown"], "\(name)")
  }
}
