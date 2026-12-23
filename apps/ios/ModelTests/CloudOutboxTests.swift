import XCTest
import ZuseCore

@testable import Zuse_Native

/// What the open cloud chat does with messages this device still holds, against a cloud that
/// answers from this file. Its computer is asleep throughout.
@MainActor final class CloudOutboxTests: XCTestCase {
  private final class Cloud: @unchecked Sendable {
    private let lock = NSLock()
    private var records = "[]"
    /// What it refuses messages with; nil while it takes them.
    private var refusal: (Int, String)?
    private var received: [JSONValue] = []
    var sent: [JSONValue] { lock.withLock { received } }
    func keep(_ records: String) { lock.withLock { self.records = records } }
    func refuse(_ status: Int, _ body: String = "{}") {
      lock.withLock { refusal = (status, body) }
    }
    func take() { lock.withLock { refusal = nil } }
    func handle(_ request: URLRequest) -> (Int, String)? {
      let path = request.url?.path ?? ""
      if path.hasSuffix("/task-history") {
        let records = lock.withLock { self.records }
        return (
          200,
          #"{"source":"admission","queuePaused":false,"messageRecordVersion":1,"messages":\#(records)}"#
        )
      }
      guard request.httpMethod == "POST", path.hasSuffix("commands") else { return nil }
      guard let body = try? JSONDecoder().decode(JSONValue.self, from: Self.body(of: request))
      else { return nil }
      return lock.withLock {
        received.append(body)
        return refusal
          ?? (200, #"{"durablyAdmitted":true,"commandId":"\#(body["commandId"].string ?? "")"}"#)
      }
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
  private var archive: ArchiveStore!

  override func setUp() async throws {
    let cloud = cloud
    CloudPreview.answers = { cloud.handle($0) }
    AIConsent.shared.allowed = true
    model = WorkspaceModel()
    archive = try model.makeArchive(for: .cloud("w"))
  }
  override func tearDown() async throws { CloudPreview.answers = nil }

  private func chat(_ id: String) -> SessionRow {
    SessionRow(id: id, projectId: "p", title: id, providerId: "", model: "", worktreeId: nil)
  }
  private func open(_ pending: PendingMessage) async throws {
    try await archive.enqueue(pending)
    model.openCloud(workspaceID: "w", sessionID: "s")
    if model.selectedSession == nil { model.selectSession(chat("s")) }
    XCTAssertNil(model.error)
  }
  private func attempted(_ message: PendingMessage) throws -> PendingMessage {
    var message = message
    message.delivery = .uncertain
    message.request = try message.cloudRequest(settings: nil)
    return message
  }
  private func record(_ id: String, _ state: String, _ more: String = "") -> String {
    #"[{"messageId":"\#(id)","sessionId":"s","state":"\#(state)","queueId":"\#(id)","revision":4,"acceptedAt":1,"input":{"text":"Hi"}\#(more)}]"#
  }
  private func saved() async throws -> [PendingMessage] { try await archive.load("s").pending }
  private func until(
    _ what: String, line: UInt = #line, _ condition: () async throws -> Bool
  ) async throws {
    for _ in 0..<1_500 {
      if try await condition() { return }
      try await Task.sleep(for: .milliseconds(20))
    }
    XCTFail(
      "\(what); error=\(model.error ?? "-") outbox=\(model.outbox) sent=\(cloud.sent.count)",
      line: line)
    throw CancellationError()
  }

  func testAMessageTheServerHasLeavesTheOutboxAndShowsOnce() async throws {
    let message = try attempted(PendingMessage(sessionID: "s", text: "Hi", messageID: "m1"))
    cloud.keep(record("m1", "delivered"))
    try await open(message)
    try await until("the server's own shows") { model.sendingMessages.count == 1 }
    try await until("its copy goes") { try await self.saved().isEmpty }
    XCTAssertTrue(model.waitingMessages.isEmpty)
    XCTAssertEqual(model.sendingMessages.count, 1)
    XCTAssertTrue(cloud.sent.isEmpty)
  }

  func testAMessageThatNeverLandedGoesAgainByItselfAsTheSameRequest() async throws {
    let message = try attempted(PendingMessage(sessionID: "s", text: "Hi", messageID: "m1"))
    try await open(message)
    try await until("sends it") { try await self.saved().isEmpty }
    XCTAssertEqual(Set(cloud.sent.map(\.description)).count, 1)
    XCTAssertEqual(cloud.sent.first, message.request)
  }

  func testOpeningAnotherChatDoesNotStopASend() async throws {
    cloud.refuse(503)
    try await open(PendingMessage(sessionID: "s", text: "Hi", messageID: "m1"))
    try await until("is trying") { !cloud.sent.isEmpty }
    model.selectSession(chat("other"))
    cloud.take()
    try await until("sends it") { try await self.saved().isEmpty }
    XCTAssertNil(model.error)
  }

  func testARefusalSaysWhyAndCanBeTriedAgain() async throws {
    cloud.refuse(402, #"{"error":"workspace_plan_required","message":"Needs a paid plan"}"#)
    try await open(PendingMessage(sessionID: "s", text: "Hi", messageID: "m1"))
    try await until("says why") { model.waitingMessages.first?.rejected != nil }
    XCTAssertEqual(model.waitingMessages.first?.delivery, .queued)
    let tries = cloud.sent.count
    try await Task.sleep(for: .seconds(4))
    XCTAssertEqual(cloud.sent.count, tries, "a refused message waits for the person")
    cloud.take()
    await model.flushOutbox(retryID: model.waitingMessages.first?.id)
    try await until("sends it") { try await self.saved().isEmpty }
  }

  func testRemovingAMessageThatLandedStopsItOnTheServer() async throws {
    // It went out through the computer, so there is no request to repeat.
    var message = PendingMessage(sessionID: "s", text: "Hi", messageID: "m1")
    message.delivery = .uncertain
    try await open(message)
    try await until("reads") { model.cloudTakesMessages }
    cloud.keep(record("m1", "held", #","heldReason":"turn-running""#))
    await model.removePending(message)
    try await until("removes it there") {
      cloud.sent.contains { $0["action"]["type"].string == "delete" }
    }
    try await until("and here") { try await self.saved().isEmpty }
  }
}
