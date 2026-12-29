import Observation
import XCTest
import ZuseCore

@testable import Zuse_Native

/// What the app's own model does with a cloud chat's messages, against a cloud that answers the
/// three message routes from this file and keeps a log of what it accepted. The chat's computer
/// is asleep throughout. The shared scenarios (crates/protocol/fixtures/messages/sender-suite)
/// run against the `fake-messages` binary from `SenderSuiteTests`, once the contract is published.
@MainActor final class CloudOutboxTests: XCTestCase {
  private final class Cloud: @unchecked Sendable {
    enum Mode {
      case takes
      /// Nothing is answered.
      case down
      /// Submits are taken and their receipts lost; nothing else is answered.
      case losesReceipts
      /// Submits go unanswered; everything else is answered.
      case submitsDown
      case refuses(Int, String)
    }
    private let lock = NSLock()
    private var current = Mode.takes
    private var log: [String] = []
    private var texts: [String: String] = [:]
    private var bodies: [String] = []
    private var tombstones = Set<String>()
    private var asked: [String] = []
    private var queries: [String] = []
    private var revision = 1
    private var chatSettings = #"{"harness":"claude-code","model":"opus","reasoning":"low","sandbox":"workspace-write","plan":false,"modelOptions":{}}"#
    /// Records the server has besides those it accepted here.
    private var others = ""
    var mode: Mode {
      get { lock.withLock { current } }
      set { lock.withLock { current = newValue } }
    }
    /// Ids in the order they were accepted, once each.
    var accepted: [String] { lock.withLock { log } }
    /// Every submit that arrived.
    var submits: [String] { lock.withLock { bodies } }
    /// Every act that arrived, as `id verb`.
    var acts: [String] { lock.withLock { asked } }
    var reads: [String] { lock.withLock { queries } }
    func keep(_ record: String) { lock.withLock { others = record } }
    /// The chat keeps its own settings, for this reason, whatever a message names.
    var kept: String? {
      get { lock.withLock { keptWord } }
      set { lock.withLock { keptWord = newValue } }
    }
    private var keptWord: String?
    /// What a records read is refused with, when it is.
    var unread: (Int, String)? {
      get { lock.withLock { refusedRead } }
      set { lock.withLock { refusedRead = newValue } }
    }
    private var refusedRead: (Int, String)?
    /// The chat's models as the server lists them; nil while that can't be read.
    var offered: String? {
      get { lock.withLock { models } }
      set { lock.withLock { models = newValue } }
    }
    private var models: String?
    private var keptField: String { keptWord.map { #","settingsKept":"\#($0)""# } ?? "" }
    func settings(_ next: String) {
      lock.withLock {
        chatSettings = next
        revision += 1
      }
    }

    /// The account's chat list, once a test gives one.
    var chats: String? {
      get { lock.withLock { listed } }
      set { lock.withLock { listed = newValue } }
    }
    private var listed: String?

    /// Times the computer of the chat that signs out was tried.
    var dials: Int { lock.withLock { dialed } }
    private var dialed = 0

    func handle(_ request: URLRequest) -> (Int, String)? {
      let path = request.url?.path ?? ""
      if path == "/v1/cloud/workspaces/signs-out" { lock.withLock { dialed += 1 } }
      if path == "/v1/cloud/workspaces", request.httpMethod == "GET", let chats {
        return (200, #"{"workspaces":[\#(chats)]}"#)
      }
      if path.hasSuffix("/model-catalog") { return offered.map { (200, $0) } ?? (503, "{}") }
      if path.hasSuffix("/task-history") {
        // What an older server put here is nobody's to read any more.
        return (
          200,
          #"{"source":"admission","queuePaused":false,"messageRecordVersion":1,"messages":[{"messageId":"from-history","sessionId":"s","state":"held","heldReason":"turn-running","revision":1,"acceptedAt":1,"input":{"text":"From the history"}}]}"#
        )
      }
      guard path.contains("/conversations/"), path.contains("/messages") else { return nil }
      return lock.withLock {
        if case .down = current { return (503, "{}") }
        if request.httpMethod == "GET" {
          if case .losesReceipts = current { return (503, "{}") }
          queries.append(request.url?.query ?? "")
          if let refusedRead { return refusedRead }
          let mine = log.map {
            #"{"messageId":"\#($0)","sessionId":"s","state":"delivered","revision":\#(revision),"acceptedAt":1,"input":{"text":"\#(texts[$0] ?? "")"}\#(keptField)}"#
          }
          let records = (mine + (others.isEmpty ? [] : [others])).joined(separator: ",")
          return (
            200,
            #"{"records":[\#(records)],"revision":\#(revision),"more":false,"settings":{"settings":\#(chatSettings),"revision":\#(revision),"fixed":[]}}"#
          )
        }
        let body = Self.body(of: request)
        let sent = (try? JSONDecoder().decode(JSONValue.self, from: body)) ?? .null
        if path.hasSuffix("/act") {
          let id = path.split(separator: "/").dropLast().last.map(String.init) ?? ""
          asked.append("\(id) \(sent["verb"].string ?? "?")")
          log.removeAll { $0 == id }
          tombstones.insert(id)
          return receipt(id, "cancelled")
        }
        guard let id = sent["messageId"].string else { return (400, "{}") }
        bodies.append(String(decoding: body, as: UTF8.self))
        switch current {
        case .refuses(let status, let reply): return (status, reply)
        case .submitsDown, .down: return (503, "{}")
        case .takes, .losesReceipts:
          if tombstones.contains(id) { return receipt(id, "cancelled") }
          if !log.contains(id) { log.append(id) }
          texts[id] = sent["content"]["text"].string
          if case .losesReceipts = current { return (502, "<html>bad gateway</html>") }
          return receipt(id, "accepted")
        }
      }
    }
    private func receipt(_ id: String, _ state: String) -> (Int, String) {
      (200, #"{"messageId":"\#(id)","state":"\#(state)","attempt":1,"revision":\#(revision)\#(keptField)}"#)
    }
    private static func body(of request: URLRequest) -> Data {
      if let data = request.httpBody { return data }
      guard let stream = request.httpBodyStream else { return Data() }
      stream.open()
      defer { stream.close() }
      var data = Data()
      var buffer = [UInt8](repeating: 0, count: 4096)
      while true {
        let count = stream.read(&buffer, maxLength: buffer.count)
        guard count > 0 else { return data }
        data.append(buffer, count: count)
      }
    }
  }

  private let cloud = Cloud()
  private var model: WorkspaceModel!

  override func setUp() async throws {
    let cloud = cloud
    CloudPreview.answers = { cloud.handle($0) }
    CloudPreview.archives = FileManager.default.temporaryDirectory.appendingPathComponent(
      "ZuseOutboxTests-" + UUID().uuidString)
    AIConsent.shared.allowed = true
    // Picks are kept across launches; not across tests.
    UserDefaults.standard.removeObject(forKey: "cloudChat.choices")
    model = WorkspaceModel()
  }
  override func tearDown() async throws {
    await model.stopOutboxes()
    // The test case keeps its model, which would go on trying its computer during later tests.
    model.focused?.close()
    CloudPreview.answers = nil
    CloudPreview.archives = nil
    CloudPreview.backoff = nil
  }

  private func chat(_ id: String) -> SessionRow {
    SessionRow(id: id, projectId: "p", title: id, providerId: "", model: "", worktreeId: nil)
  }
  private func open(_ model: WorkspaceModel) async throws {
    model.openCloud(workspaceID: "w", sessionID: "s")
    if model.selectedSession == nil { model.selectSession(chat("s")) }
    XCTAssertNil(model.error)
    try await until("the chat opens") { model.canSend }
  }
  private func send(_ text: String) async throws {
    model.draft = text
    await model.send()
    XCTAssertNil(model.error)
  }
  private func saved(_ model: WorkspaceModel) async throws -> SessionArchive {
    try await model.makeArchive(for: .cloud("w")).load("s")
  }
  private func texts(_ messages: [ChatMessage]) -> [String] {
    messages.compactMap { $0.content["text"].string }
  }
  private func until(
    _ what: String, line: UInt = #line, _ condition: () async throws -> Bool
  ) async throws {
    for _ in 0..<1_500 {
      if try await condition() { return }
      try await Task.sleep(for: .milliseconds(20))
    }
    XCTFail(
      "never: \(what); error=\(model.error ?? "-") submits=\(cloud.submits.count) accepted=\(cloud.accepted) acts=\(cloud.acts)",
      line: line)
    throw CancellationError()
  }

  func testChatSwitchDuringSendDoesNotCancelIt() async throws {
    cloud.mode = .submitsDown
    try await open(model)
    try await send("Hi")
    try await until("is trying") { cloud.submits.count >= 2 }
    model.selectSession(chat("other"))
    try await until("the other chat is open") { model.selectedSession?.id == "other" }
    cloud.mode = .takes
    try await until("sends it") { cloud.accepted.count == 1 }
    try await until("its row goes") { try await self.saved(model).outbox?.isEmpty == true }
    XCTAssertEqual(Set(cloud.submits).count, 1, "every attempt is the same bytes")
    let draft = try await saved(model).draft
    XCTAssertEqual(draft, "")
  }

  func testReconnectDuringSendDoesNotCancelIt() async throws {
    cloud.mode = .submitsDown
    try await open(model)
    try await send("Hi")
    try await until("is trying") { cloud.submits.count >= 2 }
    model.retry()
    model.sceneChanged(active: false)
    model.sceneChanged(active: true)
    let tries = cloud.submits.count
    try await until("still trying") { cloud.submits.count > tries }
    cloud.mode = .takes
    try await until("sends it") { cloud.accepted.count == 1 }
    XCTAssertEqual(Set(cloud.submits).count, 1)
  }

  func testKilledMidSendThenReopenedSendsOnceAndShowsOnce() async throws {
    cloud.mode = .losesReceipts
    try await open(model)
    try await send("Hi")
    try await until("the server has it") { cloud.accepted.count == 1 }
    // The app dies without ever having seen a receipt.
    await model.stopOutboxes()
    let left = try await saved(model).outbox
    XCTAssertEqual(left?.count, 1)
    cloud.mode = .takes
    let reopened = WorkspaceModel()
    defer { Task { await reopened.stopOutboxes() } }
    try await open(reopened)
    try await until("its row goes") { try await self.saved(reopened).outbox?.isEmpty == true }
    try await until("the server's own shows") { reopened.sendingMessages.count == 1 }
    for _ in 0..<10 {
      XCTAssertEqual(texts(reopened.sendingMessages), ["Hi"], "shown once")
      try await Task.sleep(for: .milliseconds(100))
    }
    XCTAssertEqual(cloud.accepted.count, 1, "sent once")
    XCTAssertEqual(Set(cloud.submits).count, 1)
    XCTAssertTrue(reopened.unansweredMessages.isEmpty && reopened.refusedMessages.isEmpty)
    XCTAssertTrue(reopened.waitingMessages.isEmpty)
    XCTAssertEqual(reopened.draft, "")
  }

  func testRemoveOnAnUnconfirmedMessageGoesThroughTheServerCancel() async throws {
    cloud.mode = .submitsDown
    try await open(model)
    try await send("Hi")
    try await until("shows as unanswered") { model.unansweredMessages.count == 1 }
    let row = try XCTUnwrap(model.unansweredMessages.first)
    model.draft = "typed since"
    await model.remove(row)
    try await until("asks the server") { cloud.acts == ["\(row.id) cancel"] }
    try await until("its row goes") { try await self.saved(model).outbox == [] }
    try await until("it is off the screen") { model.unansweredMessages.isEmpty }
    // Removed is gone: the composer is as it was.
    try await Task.sleep(for: .milliseconds(300))
    XCTAssertEqual(model.draft, "typed since")
    let kept = try await saved(model)
    XCTAssertFalse(kept.draft.contains("Hi"))
    XCTAssertTrue(cloud.accepted.isEmpty)
    model.draft = ""
    // A copy of the submit that arrives late is not taken.
    cloud.mode = .takes
    try await send("Hi")
    try await until("the new one goes") { cloud.accepted.count == 1 }
    XCTAssertNotEqual(cloud.accepted, [row.id], "sending the draft again is a new message")
  }

  func testTakingAnUnconfirmedMessageBackToWriteItAgainReturnsItsText() async throws {
    cloud.mode = .submitsDown
    try await open(model)
    try await send("Hi")
    try await until("shows as unanswered") { model.unansweredMessages.count == 1 }
    let row = try XCTUnwrap(model.unansweredMessages.first)
    XCTAssertEqual(model.draft, "", "not a draft while nobody has answered")
    await model.cancelMessage(row.id, in: "s", text: row.text, toEdit: true)
    try await until("asks the server") { cloud.acts == ["\(row.id) cancel"] }
    try await until("its text is back") { model.draft == "Hi" }
    let kept = try await saved(model)
    XCTAssertEqual(kept.outbox, [])
    XCTAssertEqual(kept.draft, "Hi")
    XCTAssertTrue(cloud.accepted.isEmpty && model.unansweredMessages.isEmpty)
  }

  /// What the screen has at the very moment the composer's text changes, not a moment later.
  private final class Moment: @unchecked Sendable { var shown: [String]? }
  private func whenTheDraftChanges(_ id: String) -> Moment {
    let moment = Moment()
    let model = model!
    withObservationTracking {
      _ = model.draft
    } onChange: {
      MainActor.assumeIsolated {
        moment.shown =
          (model.unansweredMessages.map(\.id) + model.queuedMessages.map(\.id)
          + model.sendingMessages.compactMap { $0.content["_entryId"].string })
          .filter { $0 == id }
      }
    }
    return moment
  }

  func testAMessageTakenBackIsOffTheScreenBeforeItsTextIsInTheComposer() async throws {
    CloudPreview.backoff = [.milliseconds(5)]
    try await open(model)
    for round in 1...100 {
      cloud.mode = .submitsDown
      try await send("Hi \(round)")
      try await until("shows as unanswered") { model.unansweredMessages.count == 1 }
      let row = try XCTUnwrap(model.unansweredMessages.first)
      let moment = whenTheDraftChanges(row.id)
      await model.cancelMessage(row.id, in: "s", text: row.text, toEdit: true)
      try await until("its text is back") { model.draft == "Hi \(round)" }
      XCTAssertEqual(moment.shown, [], "round \(round)")
      model.draft = ""
    }
  }

  func testAWaitingMessageTakenBackIsOffTheScreenWhateverALateReadSays() async throws {
    // Every read says it still waits, as one that left the server before the cancel does.
    cloud.keep(
      #"{"messageId":"m5","sessionId":"s","state":"held","heldReason":"turn-running","intent":"queue","revision":1,"acceptedAt":1,"input":{"text":"Look at this"}}"#
    )
    try await open(model)
    try await until("waits in the queue") { model.queuedMessages.map(\.id) == ["m5"] }
    let moment = whenTheDraftChanges("m5")
    await model.cancelMessage("m5", in: "s", text: "Look at this", toEdit: true)
    try await until("its text is back") { model.draft == "Look at this" }
    XCTAssertEqual(moment.shown, [])
    let reads = cloud.reads.count
    try await until("reads on") { cloud.reads.count > reads + 1 }
    XCTAssertTrue(model.queuedMessages.isEmpty)
  }

  func testAMessageThatRanOnTheChatsOwnModelSaysSoAndThePickerShowsThatModel() async throws {
    // A model picked here that the chat's computer does not offer.
    var choices = CloudChatChoices()
    choices.pick(.model, "gone", chat: "intern-x-0", saved: "opus")
    UserDefaults.standard.set(try JSONEncoder().encode(choices), forKey: "cloudChat.choices")
    defer { UserDefaults.standard.removeObject(forKey: "cloudChat.choices") }
    let model = WorkspaceModel()
    self.model = model
    model.openCloud(workspaceID: "w", sessionID: "intern-x-0")
    if model.selectedSession == nil { model.selectSession(chat("intern-x-0")) }
    try await until("the chat opens") { model.canSend }
    try await until("shows the pick") { model.selectedSession?.model == "gone" }
    try startTurn(in: "intern-x-0")
    // A word this app does not know says the same.
    cloud.kept = "phase-of-the-moon"
    try await send("Also check the logs")
    try await until("is sent") { cloud.accepted.count == 1 }
    let sent = try JSONDecoder().decode(JSONValue.self, from: Data(cloud.submits[0].utf8))
    XCTAssertEqual(sent["settings"]["model"].string, "gone")
    try await until("the picker shows the chat's own") { model.selectedSession?.model == "opus" }
    XCTAssertEqual(model.openChatSettings?.reasoning, "low")
    let sentence = "That model isn't available. This message ran on the chat's current one."
    func notes(_ messages: [ChatMessage]) -> [String] {
      ChatTimeline.project(messages).compactMap {
        guard case .user(let user) = $0 else { return nil }
        return user.note ?? "-"
      }
    }
    try await until("says so") { notes(model.sendingMessages) == [sentence] }
    // And in the transcript, under that message only.
    func entry(_ id: String) -> JSONValue {
      .object([
        "id": .string(id + ":t0"), "sessionId": .string("intern-x-0"), "role": .string("user"),
        "createdAt": .string("2026-12-24T00:00:00Z"),
        "content": .object([
          "_tag": .string("text"), "text": .string(id), "_entryId": .string(id),
        ]),
      ])
    }
    try model.transcript.apply(
      .object([
        "sessionId": .string("intern-x-0"), "kind": .string("snapshot"),
        "projection": .object([
          "messages": .array([entry("other"), entry(cloud.accepted[0])]),
          "status": .string("idle"),
        ]),
      ]), sessionID: "intern-x-0")
    XCTAssertEqual(notes(model.shownMessages), ["-", sentence])
    XCTAssertNil(model.error)
  }

  func testMessagesThatNeverRanShowWithTheirWordsAndRetryAlsoAfterARelaunch() async throws {
    func record(_ id: String, _ at: Int, _ code: String) -> String {
      #"{"messageId":"\#(id)","sessionId":"s","state":"interrupted","outcomeCode":"\#(code)","noticeOpen":true,"canRetry":true,"revision":1,"acceptedAt":\#(at),"input":{"text":"Words of \#(id)","computerFiles":["/home/zuse/uploads/1a2b3c4d-\#(id).log"]}}"#
    }
    func ended(_ model: WorkspaceModel) -> [TimelineUser] {
      ChatTimeline.project(model.shownMessages, sending: model.sendingMessages).compactMap {
        guard case .user(let user) = $0, user.ended != nil else { return nil }
        return user
      }
    }
    cloud.keep(record("m1", 1, "runtime_lost"))
    try await open(model)
    try await until("one shows") { ended(model).map(\.text) == ["Words of m1"] }
    XCTAssertEqual(ended(model)[0].ended?.files, "m1.log")
    XCTAssertTrue(model.messageNotices.isEmpty, "said once")
    // Two in a row, each with its own reason, after a relaunch too.
    cloud.keep(record("m1", 1, "runtime_lost") + "," + record("m2", 2, "model_capacity"))
    await model.stopOutboxes()
    model.focused?.close()
    let reopened = WorkspaceModel()
    model = reopened
    try await open(reopened)
    try await until("both show") {
      ended(reopened).map(\.text) == ["Words of m1", "Words of m2"]
    }
    XCTAssertEqual(
      ended(reopened).compactMap(\.ended?.reason),
      ["The computer was lost while working on this.", "Model at capacity"])
    XCTAssertEqual(
      ended(reopened).compactMap(\.ended?.reference),
      ["m1", "m2"].map {
        ($0 == "m1" ? "(runtime_lost)" : "(model_capacity)")
          + " Reference: " + CloudMessages.reference(of: $0)
      })
    // Each has its own Retry.
    await reopened.settle("m1", retry: true)
    XCTAssertEqual(cloud.acts, ["m1 retry"])
    // With a transcript row it is not shown a second time, and its notice says why.
    try reopened.transcript.apply(
      .object([
        "sessionId": .string("s"), "kind": .string("snapshot"),
        "projection": .object([
          "messages": .array([
            .object([
              "id": .string("m1:t0"), "sessionId": .string("s"), "role": .string("user"),
              "createdAt": .string("2026-12-24T00:00:00Z"),
              "content": .object([
                "_tag": .string("text"), "text": .string("Words of m1"),
                "_entryId": .string("m1"),
              ]),
            ])
          ]), "status": .string("idle"),
        ]),
      ]), sessionID: "s")
    let shown = texts(reopened.shownMessages + reopened.sendingMessages)
    XCTAssertEqual(shown.filter { $0 == "Words of m1" }.count, 1)
    XCTAssertEqual(shown.filter { $0 == "Words of m2" }.count, 1)
    XCTAssertEqual(reopened.messageNotices.map(\.messageID), ["m1"])
  }

  func testAMessageLandsWithNoChatOpen() async throws {
    cloud.mode = .submitsDown
    try await open(model)
    try await send("Hi")
    try await until("is trying") { cloud.submits.count >= 2 }
    model.leaveChat()
    XCTAssertNil(model.selectedSession, "no chat is open")
    cloud.mode = .takes
    try await until("sends it") { cloud.accepted.count == 1 }
    try await until("its row goes") { try await self.saved(model).outbox?.isEmpty == true }
    XCTAssertEqual(Set(cloud.submits).count, 1, "every attempt is the same bytes")
  }

  func testALaunchSendsWhatWasSavedWithoutAnyChatBeingOpened() async throws {
    cloud.mode = .submitsDown
    try await open(model)
    try await send("Hi")
    try await until("is trying") { cloud.submits.count >= 1 }
    await model.stopOutboxes()
    let left = try await saved(model).outbox
    XCTAssertEqual(left?.count, 1)
    cloud.mode = .takes
    // The app again: it loads its chats, as every launch does, and nothing is opened.
    let reopened = WorkspaceModel()
    defer { Task { await reopened.stopOutboxes() } }
    await reopened.refreshCloud(reportErrors: false)
    XCTAssertNil(reopened.selectedSession)
    try await until("sends it") { cloud.accepted.count == 1 }
    try await until("its row goes") { try await self.saved(reopened).outbox?.isEmpty == true }
    XCTAssertNil(reopened.selectedSession, "still nothing open")
    XCTAssertEqual(Set(cloud.submits).count, 1)
  }

  func testAMessageTheReleasedAppLeftIsSentAtLaunchWithoutItsChatBeingOpened() async throws {
    // What 0.29.4 saved for a cloud chat whose message never got an answer.
    let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
      .deletingLastPathComponent().appendingPathComponent(
        "Tests/Fixtures/released-0.29.4-cloud-session.json")
    let released = try JSONDecoder().decode(SessionArchive.self, from: Data(contentsOf: file))
    XCTAssertEqual(released.pending.count, 1)
    let archive = try model.makeArchive(for: .cloud("w"))
    for message in released.pending { try await archive.enqueue(message) }
    cloud.chats =
      #"{"workspaceId":"w","projectId":"p","chatId":"c","initialSessionId":"s","state":"running"}"#
    let launched = WorkspaceModel()
    defer { Task { await launched.stopOutboxes() } }
    await launched.refreshCloud(reportErrors: false)
    try await until("sends it") { cloud.accepted == released.pending.map(\.messageID) }
    try await until("nothing is left") {
      let saved = try await self.saved(launched)
      return saved.pending.isEmpty && saved.outbox?.isEmpty == true
    }
    XCTAssertNil(launched.selectedSession, "no chat was opened")
    try await Task.sleep(for: .milliseconds(500))
    XCTAssertEqual(cloud.accepted.count, 1, "delivered once")
    XCTAssertEqual(Set(cloud.submits).count, 1)
    XCTAssertTrue(cloud.submits[0].contains("/home/zuse/uploads/notes.txt"), "with its file")
    XCTAssertTrue(cloud.submits[0].contains(#""intent":"queue""#), "as a follow-up")
    // With the reasoning it was sent with, not the chat's current "low".
    let body = try JSONDecoder().decode(JSONValue.self, from: Data(cloud.submits[0].utf8))
    XCTAssertEqual(body["settings"]["reasoning"].string, "high")
    XCTAssertEqual(body["settings"]["model"].string, "opus")
  }

  /// A turn is running in the open chat, as its transcript says.
  private func startTurn(in sessionID: String) throws {
    try model.transcript.apply(
      .object([
        "sessionId": .string(sessionID), "kind": .string("snapshot"),
        "projection": .object([
          "messages": .array([]), "status": .string("working"),
          "activeTurn": .object(["id": .string("turn-1")]),
        ]),
      ]), sessionID: sessionID)
    XCTAssertNotNil(model.transcript.activeTurnID)
  }
  private func sentIntent() async throws -> String? {
    try await until("is sent") { !cloud.submits.isEmpty }
    return try JSONDecoder().decode(JSONValue.self, from: Data(cloud.submits[0].utf8))["intent"]
      .string
  }

  func testAMessageToAnInternWhileItWorksJoinsTheTurnWhateverIsPicked() async throws {
    model.openCloud(workspaceID: "w", sessionID: "intern-x-0")
    if model.selectedSession == nil { model.selectSession(chat("intern-x-0")) }
    try await until("the chat opens") { model.canSend }
    try await until("shows the chat's settings") { model.openChatSettings?.reasoning == "low" }
    // Picked differently from what the chat runs with.
    model.selectedModelOptions = ["reasoning": "high"]
    try startTurn(in: "intern-x-0")
    try await send("Also check the logs")
    let intent = try await sentIntent()
    XCTAssertEqual(intent, "join-turn", "a steer, never demoted to the queue")
    XCTAssertTrue(model.queuedMessages.isEmpty, "not shown as waiting for the turn to end")
  }

  func testAMessageToAnyOtherChatWhileItWorksWaitsForTheTurn() async throws {
    try await open(model)
    try startTurn(in: "s")
    try await send("Also check the logs")
    let intent = try await sentIntent()
    XCTAssertEqual(intent, "queue")
  }

  func testSendNowOnAWaitingMessageIsOneJoinTurnActAlsoWithAFileWhileATurnRuns() async throws {
    cloud.keep(
      #"{"messageId":"m5","sessionId":"s","state":"held","heldReason":"turn-running","intent":"queue","origin":"app","revision":1,"acceptedAt":1,"input":{"text":"Look at this","computerFiles":["/home/zuse/uploads/a.log"]}}"#
    )
    try await open(model)
    try startTurn(in: "s")
    try await until("waits in the queue") { model.queuedMessages.first?.row != nil }
    let row = try XCTUnwrap(model.queuedMessages.first?.row)
    let left = await model.act(.send, on: row)
    XCTAssertTrue(left)
    XCTAssertEqual(cloud.acts, ["m5 join-turn"])
  }

  func testSigningOutEndsTheReconnects() async throws {
    // A workspace no other test's model tries.
    model.openCloud(workspaceID: "signs-out", sessionID: "s")
    if model.selectedSession == nil { model.selectSession(chat("s")) }
    try await until("tries its computer again") { cloud.dials >= 2 }
    await model.signOut()
    XCTAssertNil(model.focused)
    // One on its way may still arrive.
    try await Task.sleep(for: .seconds(1))
    let dials = cloud.dials
    // An open chat is tried again at most 8 seconds later.
    try await Task.sleep(for: .seconds(10))
    XCTAssertEqual(cloud.dials, dials)
  }

  func testWithoutItsAnswersARequestFailsInsideTheTest() async throws {
    CloudPreview.answers = nil
    let client = model.cloud
    XCTAssertEqual(client.baseURL, CloudPreview.baseURL)
    // Nothing is asked of a real server to find out.
    guard client.baseURL == CloudPreview.baseURL else { return }
    do {
      _ = try await client.workspace(id: "w")
      XCTFail("something answered")
    } catch { XCTAssertEqual((error as? URLError)?.code, .timedOut, "\(error)") }
  }

  func testAMessageHeldForAPersonSaysWhyEvenWhenItIsNotInTheQueue() async throws {
    cloud.keep(
      #"{"messageId":"m7","sessionId":"s","state":"held","heldReason":"plan-or-credits-needed","intent":"run","origin":"app","revision":1,"acceptedAt":1,"input":{"text":"Needs credits"}}"#
    )
    try await open(model)
    try await until("says why") { model.heldMessages.count == 1 }
    XCTAssertEqual(
      model.heldMessages[0].waitText,
      "A plan or more credits are needed to run this. (plan-or-credits-needed) Reference: "
        + CloudMessages.reference(of: "m7"))
    XCTAssertTrue(model.queuedMessages.isEmpty, "placed to run: not a queue row")
  }

  func testADeletedChatSaysSoByItself() async throws {
    try await open(model)
    XCTAssertFalse(model.chatGone)
    // A chat on its way to another computer is not gone.
    cloud.unread = (409, #"{"reason":"conversation-unavailable","code":"cloud_handoff_in_progress"}"#)
    let reads = cloud.reads.count
    try await until("reads again") { cloud.reads.count > reads }
    try await Task.sleep(for: .milliseconds(200))
    XCTAssertFalse(model.chatGone)
    cloud.unread = (404, #"{"reason":"conversation-unavailable","code":"cloud_workspace_not_found"}"#)
    try await until("says so") { model.chatGone }
    XCTAssertTrue(cloud.submits.isEmpty)
    cloud.unread = nil
    try await until("takes it back") { !model.chatGone }
  }

  func testNothingThinksWhileAMessageWaitsForAPerson() async throws {
    func held(_ reason: String, _ revision: Int) -> String {
      #"{"messageId":"m7","sessionId":"s","state":"held","heldReason":"\#(reason)","intent":"run","origin":"app","revision":\#(revision),"acceptedAt":1,"input":{"text":"Run this"}}"#
    }
    cloud.keep(held("computer-asleep", 1))
    try await open(model)
    // Whatever its computer does meanwhile.
    model.previewCloudStartup = .waking
    try await until("its message shows") { model.sendingMessages.count == 1 }
    XCTAssertEqual(model.startingInChat, .line("Waking machine…"))
    cloud.keep(held("plan-or-credits-needed", 2))
    try await until("waits for a person") { model.heldMessages.count == 1 }
    XCTAssertNil(model.startingInChat)
  }

  func testAReportHeldForAPersonSaysWhyAndNeverItsWords() async throws {
    cloud.keep(
      #"{"messageId":"m8","sessionId":"s","state":"held","heldReason":"plan-or-credits-needed","intent":"run","origin":"report","revision":1,"acceptedAt":1,"input":{"text":"[Message from Zapper {}]\n\nDone"}}"#
    )
    try await open(model)
    try await until("says why") { model.heldMessages.count == 1 }
    XCTAssertNil(model.heldMessages[0].shownWords)
    XCTAssertEqual(
      model.heldMessages[0].waitText,
      "A plan or more credits are needed to run this. (plan-or-credits-needed) Reference: "
        + CloudMessages.reference(of: "m8"))
    XCTAssertTrue(model.sendingMessages.isEmpty && model.queuedMessages.isEmpty)
  }

  func testARefusalLooksDifferentFromUncertainty() async throws {
    cloud.mode = .submitsDown
    try await open(model)
    try await send("Hi")
    try await until("shows as unanswered") { model.unansweredMessages.count == 1 }
    XCTAssertTrue(model.refusedMessages.isEmpty)
    XCTAssertEqual(
      WorkspaceModel.status(of: model.unansweredMessages[0]), "Not delivered yet. Trying again…")
    XCTAssertEqual(texts(model.sendingMessages), ["Hi"])
    XCTAssertEqual(model.draft, "", "an unanswered message is never a draft")
    cloud.mode = .refuses(
      402, #"{"reason":"plan-or-credits-needed","code":"workspace_plan_required"}"#)
    try await until("says why") { model.refusedMessages.count == 1 }
    XCTAssertEqual(
      WorkspaceModel.status(of: model.refusedMessages[0]),
      "Not sent · A plan or more credits are needed to run this.")
    XCTAssertEqual(model.draft, "Hi")
    XCTAssertTrue(model.unansweredMessages.isEmpty && model.sendingMessages.isEmpty)
    let tries = cloud.submits.count
    try await Task.sleep(for: .seconds(2))
    XCTAssertEqual(cloud.submits.count, tries, "a refusal is final")
    XCTAssertTrue(cloud.accepted.isEmpty)
    await model.remove(model.refusedMessages[0])
    try await until("its notice goes") { model.refusedMessages.isEmpty }
  }

  /// The computer sleeps throughout; the choice is the cloud's to offer and the next message's to
  /// carry.
  func testTheModelIsChosenWhileTheComputerSleeps() async throws {
    cloud.offered =
      #"{"workspaceId":"w","policyRevision":1,"catalog":{"providers":[]},"offers":{"offers":[{"id":"claude-code:c1","agent":"claude-code","name":"Claude Code","payer":{"kind":"connection","connectionId":"c1","owner":"personal"},"defaultModel":"opus","models":[{"id":"opus","label":"Opus","reasoningLevels":["low","high"]},{"id":"haiku","label":"Haiku","reasoningLevels":[]}]}]}}"#
    try await open(model)
    try await until("lists the chat's models") {
      model.chatModels.flatMap(\.models).map(\.id) == ["opus", "haiku"]
    }
    XCTAssertNotEqual(model.connectionState, "Connected")
    // Until then a message leaves the settings to the chat and names no model.
    try await until("knows the chat's settings") { model.openChatSettings?.reasoning == "low" }
    // One message is on its way with the old settings when others are chosen.
    cloud.mode = .submitsDown
    try await send("First")
    try await until("is trying") { !cloud.submits.isEmpty }
    model.selectedModelOptions = ["reasoning": "high"]
    try await until("shows the level") { model.openChatSettings?.reasoning == "high" }
    cloud.mode = .takes
    try await until("sends it") { cloud.accepted.count == 1 }
    try await send("Second")
    try await until("sends the next") { cloud.accepted.count == 2 }
    model.setModel("haiku", agent: "claude-code", levels: [])
    try await until("shows the pick") { model.selectedSession?.model == "haiku" }
    try await send("Third")
    try await until("sends the last") { cloud.accepted.count == 3 }
    let sent = try cloud.accepted.map { id in
      try XCTUnwrap(
        cloud.submits.map { try JSONDecoder().decode(JSONValue.self, from: Data($0.utf8)) }
          .last { $0["messageId"].string == id })["settings"]
    }
    XCTAssertEqual(sent.map { $0["model"].string }, ["opus", "opus", "haiku"])
    XCTAssertEqual(sent.map { $0["reasoning"].string }, ["low", "high", nil])
    XCTAssertNil(model.error)
  }
  func testTheAccountPickedIsTheNextMessages() async throws {
    cloud.offered =
      #"{"offers":{"offers":[{"id":"claude-code:connection_1","agent":"claude-code","name":"Claude Code","payer":{"kind":"connection","connectionId":"connection_1","label":"Personal"},"models":[{"id":"opus","label":"Opus"},{"id":"haiku","label":"Haiku"}]},{"id":"claude-code:connection_2","agent":"claude-code","name":"Claude Code","payer":{"kind":"connection","connectionId":"connection_2","label":"Work"},"models":[{"id":"opus","label":"Opus"},{"id":"haiku","label":"Haiku"}]}]}}"#
    cloud.settings(
      #"{"harness":"claude-code","model":"opus","sandbox":"workspace-write","plan":false,"modelOptions":{"zuseAgentAccount":"connection_1"}}"#
    )
    try await open(model)
    try await until("lists the accounts") { model.chatLogins.map(\.name) == ["Personal", "Work"] }
    try await until("knows the chat's own") { model.chatAccount == "connection_1" }
    model.setAccount(model.chatLogins[1])
    // At once, and with another model of the same agent.
    model.setModel("haiku", agent: "claude-code", levels: [])
    try await send("On the work account")
    try await until("sends it") { cloud.accepted.count == 1 }
    XCTAssertEqual(try ranWith(0).account, "connection_2")
    XCTAssertEqual(try ranWith(0)["model"].string, "haiku")
    XCTAssertEqual(model.chatAccount, "connection_2")
    XCTAssertNil(model.error)
  }
  func testModelsThatCannotBeListedSaySoAndAreAskedForAgain() async throws {
    try await open(model)
    try await until("says so") { model.chatModelsProblem != nil }
    cloud.offered =
      #"{"catalog":{"providers":[{"id":"claude-code","name":"Claude Code","defaultModel":"opus","models":[{"id":"opus","label":"Opus"}]}]}}"#
    model.refreshChatModels()
    try await until("lists them") { !model.chatModels.isEmpty && model.chatModelsProblem == nil }
  }

  private static let two =
    #"{"catalog":{"providers":[{"id":"claude-code","name":"Claude Code","defaultModel":"opus","models":[{"id":"opus","label":"Opus","reasoningLevels":["low","high"]},{"id":"haiku","label":"Haiku"}]}]}}"#
  private func decoded(_ body: String) throws -> JSONValue {
    try JSONDecoder().decode(JSONValue.self, from: Data(body.utf8))
  }
  /// The settings the last request for the message accepted as number `at` named.
  private func ranWith(_ at: Int) throws -> JSONValue {
    let id = cloud.accepted[at]
    return try XCTUnwrap(cloud.submits.map(decoded).last { $0["messageId"].string == id })["settings"]
  }
  /// Passes once the settings were asked for a few more times, in vain.
  private func askedInVain() async throws {
    let reads = cloud.reads.count
    try await until("asks for the settings again") { cloud.reads.count > reads + 3 }
  }

  func testAModelPickedBeforeTheChatsSettingsArriveRunsTheMessage() async throws {
    cloud.offered = Self.two
    cloud.unread = (503, "{}")
    try await open(model)
    try await until("lists the chat's models") { !model.chatModels.isEmpty }
    model.setModel("haiku", agent: "claude-code", levels: [])
    // At once: whatever the change still waits for.
    try await send("With haiku")
    try await askedInVain()
    XCTAssertEqual(cloud.submits, [], "not sent on another model meanwhile")
    XCTAssertEqual(texts(model.sendingMessages), ["With haiku"], "it waits like any other")
    // A later pick is the next message's.
    model.setModel("opus", agent: "claude-code", levels: ["low", "high"])
    try await send("With opus")
    cloud.unread = nil
    try await until("sends both") { cloud.accepted.count == 2 }
    XCTAssertEqual(try ranWith(0)["model"].string, "haiku")
    XCTAssertEqual(try ranWith(0)["sandbox"].string, "workspace-write", "the chat's own")
    XCTAssertEqual(try ranWith(1)["model"].string, "opus")
    XCTAssertEqual(Set(cloud.submits).count, 2, "each as one request")
    XCTAssertNil(model.error)
  }

  func testAModelPickedEarlierRunsAMessageSentBeforeTheSettingsArriveAndAcrossARestart()
    async throws
  {
    cloud.offered = Self.two
    try await open(model)
    try await until("shows the chat's settings") { model.openChatSettings?.reasoning == "low" }
    model.setModel("haiku", agent: "claude-code", levels: [])
    try await until("shows the pick") { model.selectedSession?.model == "haiku" }
    cloud.unread = (503, "{}")
    // Opened again, its settings are still to be read.
    model.selectSession(chat("other"))
    try await until("the other chat is open") { model.selectedSession?.id == "other" }
    model.selectSession(chat("s"))
    try await until("the chat opens") { model.selectedSession?.id == "s" && model.canSend }
    try await send("Still with haiku")
    try await askedInVain()
    XCTAssertEqual(cloud.submits, [], "not sent on another model meanwhile")
    // The app dies; what it saved is all the next one has.
    await model.stopOutboxes()
    model.focused?.close()
    model = WorkspaceModel()
    cloud.unread = nil
    try await open(model)
    try await until("sends it") { cloud.accepted.count == 1 }
    XCTAssertEqual(try ranWith(0)["model"].string, "haiku")
  }

  func testALevelPickedBeforeTheChatsSettingsArriveGoesWithTheMessage() async throws {
    cloud.offered = Self.two
    cloud.unread = (503, "{}")
    try await open(model)
    model.selectedModelOptions = ["reasoning": "high"]
    try await send("Think harder")
    try await askedInVain()
    XCTAssertEqual(cloud.submits, [])
    cloud.unread = nil
    try await until("sends it") { cloud.accepted.count == 1 }
    XCTAssertEqual(try ranWith(0)["model"].string, "opus")
    XCTAssertEqual(try ranWith(0)["reasoning"].string, "high")
  }

  func testWithNothingPickedAMessageDoesNotWaitForTheSettings() async throws {
    cloud.unread = (503, "{}")
    try await open(model)
    try await send("Hi")
    try await until("sends it") { cloud.accepted.count == 1 }
    XCTAssertEqual(try ranWith(0), .null, "on the chat's own")
  }

  func testARefusedPickKeepsTheTextAndIsNeverSwapped() async throws {
    cloud.offered = Self.two
    cloud.unread = (503, "{}")
    cloud.mode = .refuses(422, #"{"reason":"model-not-offered","code":"cloud_task_model_not_installed"}"#)
    try await open(model)
    try await until("lists the chat's models") { !model.chatModels.isEmpty }
    model.setModel("haiku", agent: "claude-code", levels: [])
    try await send("With haiku")
    cloud.unread = nil
    try await until("keeps the text") { model.draft == "With haiku" }
    try await until("says so") {
      try await self.saved(model).outbox?.first?.refusal?.reason == "model-not-offered"
    }
    XCTAssertEqual(try cloud.submits.map { try decoded($0)["settings"]["model"].string }, ["haiku"])
  }

  func testSettingsAreFixedAtSend() async throws {
    cloud.mode = .submitsDown
    try await open(model)
    try await until("shows the chat's settings") { model.openChatSettings?.reasoning == "low" }
    try await send("Hi")
    try await until("is trying") { !cloud.submits.isEmpty }
    cloud.settings(
      #"{"harness":"codex","model":"codex-preview","reasoning":"high","sandbox":"workspace-write","plan":false,"modelOptions":{}}"#
    )
    try await until("shows the new settings") { model.openChatSettings?.reasoning == "high" }
    let tries = cloud.submits.count
    try await until("tries again") { cloud.submits.count > tries }
    cloud.mode = .takes
    try await until("sends it") { cloud.accepted.count == 1 }
    XCTAssertEqual(Set(cloud.submits).count, 1, "the bytes of the tap, every time")
    let sent = try JSONDecoder().decode(JSONValue.self, from: Data(cloud.submits[0].utf8))
    XCTAssertEqual(sent["settings"]["model"].string, "opus")
    XCTAssertEqual(sent["settings"]["reasoning"].string, "low")
  }

  func testRecordsComeFromTheRecordsReadNotHistory() async throws {
    cloud.keep(
      #"{"messageId":"m9","sessionId":"s","state":"delivered","revision":1,"acceptedAt":1,"input":{"text":"From the records"}}"#
    )
    try await open(model)
    try await until("the record shows") { model.sendingMessages.count == 1 }
    XCTAssertEqual(texts(model.sendingMessages), ["From the records"])
    XCTAssertTrue(model.queuedMessages.isEmpty, "nothing is read from the history reply")
    try await until("reads on from where it was") { cloud.reads.contains { $0.contains("since=") } }
  }
}
