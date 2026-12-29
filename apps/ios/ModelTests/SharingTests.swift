import XCTest
import ZuseCore
import ZuseShare

@testable import Zuse_Native

/// How a share finds its way into a message, with a cloud chat whose computer is asleep.
@MainActor final class SharingTests: XCTestCase {
  private let directory = FileManager.default.temporaryDirectory
    .appendingPathComponent("ZuseSharingTests-" + UUID().uuidString)
  private var inbox: ShareInbox {
    ShareInbox(directory: directory.appendingPathComponent("Shares"))
  }
  private var model: WorkspaceModel!

  override func setUp() async throws {
    CloudPreview.answers = { _ in (503, "{}") }
    CloudPreview.archives = directory.appendingPathComponent("Archives")
    NewChatDraft.shared.erase()
    model = launched()
  }
  override func tearDown() async throws {
    await model.stopOutboxes()
    model.focused?.close()
    NewChatDraft.shared.erase()
    CloudPreview.answers = nil
    CloudPreview.archives = nil
  }
  private func launched() -> WorkspaceModel {
    let model = WorkspaceModel()
    model.sharing = Sharing(model, inbox: inbox)
    return model
  }
  @discardableResult private func share(_ text: String, file: String? = nil) throws -> Share {
    let files = file.map { [SharedFile(name: $0, type: "public.plain-text")] } ?? []
    let share = try inbox.begin(text: text, files: files)
    for file in files {
      let source = directory.appendingPathComponent(UUID().uuidString)
      try Data("contents".utf8).write(to: source)
      try inbox.add(source, as: file, to: share)
    }
    inbox.finish(share)
    model.sharing.refresh()
    return share
  }
  private var chat: Sharing.Chat {
    get throws {
      let cloud = try JSONDecoder().decode(
        CloudChat.self,
        from: Data(
          #"{"workspaceId":"w","projectId":"p","chatId":"c","initialSessionId":"s","title":"Fix the login","repositoryDisplayName":"web","state":"paused","runtimeState":"offline"}"#
            .utf8))
      return Sharing.Chat(row: ChatList.row(cloud: cloud), place: .cloud(cloud))
    }
  }
  private func open() {
    model.openCloud(workspaceID: "w", sessionID: "s")
    if model.selectedSession == nil {
      model.selectSession(
        SessionRow(id: "s", projectId: "p", title: "s", providerId: "", model: "", worktreeId: nil))
    }
  }
  private func until(_ what: String, _ condition: () -> Bool) async throws {
    for _ in 0..<500 {
      if condition() { return }
      try await Task.sleep(for: .milliseconds(20))
    }
    XCTFail("never: \(what); error=\(model.error ?? "-")")
    throw CancellationError()
  }

  func testAShareGoesIntoTheChosenChatsMessageAndIsNotSent() async throws {
    try share("https://example.com/report", file: "notes.txt")
    let sharing = model.sharing
    let asked = try XCTUnwrap(sharing.asking)
    sharing.choose(asked, for: try chat)
    XCTAssertNil(sharing.asking)
    XCTAssertEqual(sharing.waiting.count, 1, "its chat isn't open yet")

    open()
    try await until("the chat opens") { sharing.nextID != nil }
    model.draft = "Look at this"
    sharing.deliver()
    try await until("the text is in the message") {
      model.draft == "Look at this\n\nhttps://example.com/report"
    }
    // Its computer is asleep, so the file waits, and nothing is sent without it.
    try await until("only the file is left") { inbox.shares().first?.text == "" }
    XCTAssertEqual(sharing.here.map(\.file.name), ["notes.txt"])
    XCTAssertFalse(model.canSend)
    let sent = await model.send()
    XCTAssertNil(sent)

    sharing.remove(try XCTUnwrap(sharing.here.first))
    XCTAssertTrue(model.canSend)
    XCTAssertTrue(inbox.shares().isEmpty)
  }

  func testAShareForANewChatIsAskedAboutAgainWhenTheAppEndsFirst() async throws {
    let kept = try share("Read this", file: "notes.txt")
    model.sharing.chooseNewChat(try XCTUnwrap(model.sharing.asking))
    let draft = NewChatDraft.shared
    XCTAssertEqual(draft.text, "Read this")
    try await until("the file is in the message") { draft.files.map(\.name) == ["notes.txt"] }
    XCTAssertEqual(draft.files.first?.data, Data("contents".utf8))
    XCTAssertTrue(model.sharing.waiting.isEmpty)

    let next = launched()
    XCTAssertEqual(next.sharing.asking?.id, kept.id)

    // This time it is sent.
    next.sharing.chooseNewChat(try XCTUnwrap(next.sharing.asking))
    try await until("nothing is being added") { !draft.addingFiles }
    next.sharing.newChatDone()
    XCTAssertTrue(inbox.shares().isEmpty)
  }

  func testAShareThatIsPutOffIsAskedAboutAgain() throws {
    try share("Later")
    let sharing = model.sharing
    sharing.askLater(try XCTUnwrap(sharing.asking))
    XCTAssertNil(sharing.asking)
    XCTAssertEqual(sharing.waiting.map(\.text), ["Later"])
    sharing.askAgain()
    XCTAssertEqual(sharing.asking?.text, "Later")
    sharing.discard(try XCTUnwrap(sharing.asking))
    XCTAssertTrue(inbox.shares().isEmpty)
  }

  func testSigningOutTakesAlongWhatWasAimedAtTheAccountsChats() throws {
    let aimed = try share("For a chat")
    model.sharing.choose(aimed, for: try chat)
    try share("For nobody yet")
    model.sharing.signedOut()
    XCTAssertEqual(inbox.shares().map(\.text), ["For nobody yet"])
  }
}
