import Foundation
import Testing

@testable import ZuseShare

@Suite struct ShareInboxTests {
  private let root = FileManager.default.temporaryDirectory
    .appendingPathComponent("zuse-share-" + UUID().uuidString, isDirectory: true)
  private var inbox: ShareInbox { ShareInbox(directory: root.appendingPathComponent("Shares")) }

  private func source(_ text: String) throws -> URL {
    let url = root.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    try Data(text.utf8).write(to: url)
    return url
  }
  private func file(_ name: String) -> SharedFile {
    SharedFile(name: name, type: "public.plain-text")
  }

  @Test func aShareWaitsUntilAMessageHasAllOfIt() throws {
    let notes = file("notes.txt")
    let share = try inbox.begin(text: "Read this", files: [notes])
    #expect(inbox.shares().first?.arriving == true)
    try inbox.add(source("hello"), as: notes, to: share)
    inbox.finish(share)

    // Another process, or a later launch.
    let waiting = try #require(
      ShareInbox(directory: root.appendingPathComponent("Shares")).shares().first)
    #expect(!waiting.arriving)
    #expect(waiting.files.first?.bytes == 5)
    #expect(try String(contentsOf: inbox.url(of: notes, in: waiting), encoding: .utf8) == "hello")

    try inbox.update(share.id) { $0.target = "chat" }
    try inbox.update(share.id) { $0.text = "" }
    #expect(inbox.shares().map(\.target) == ["chat"])
    try inbox.update(share.id) { $0.files = [] }
    #expect(inbox.shares().isEmpty)
    #expect(try FileManager.default.contentsOfDirectory(atPath: root.path + "/Shares").isEmpty)
  }

  @Test func aShareCutShortKeepsWhatArrived() throws {
    let files = [file("first.txt"), file("second.txt")]
    let share = try inbox.begin(text: "", files: files)
    try inbox.add(source("one"), as: files[0], to: share)

    // The system ended the extension: nothing says it is still copying.
    let later = Date().addingTimeInterval(ShareInbox.patience + 1)
    let cut = try #require(inbox.shares(now: later).first)
    #expect(!cut.arriving)
    #expect(cut.files.map(\.problem) == [nil, ShareInbox.lost])

    // It was only held up, and goes on.
    inbox.keepArriving(share, now: later)
    #expect(inbox.shares(now: later).first?.arriving == true)
    try inbox.update(share.id) { $0.files[1].problem = ShareInbox.lost }
    try inbox.add(source("two"), as: files[1], to: share)
    #expect(inbox.shares(now: later).first?.files.map(\.problem) == [nil, nil])
  }

  @Test func aFileThatCannotBeReadIsSaidToBeMissing() throws {
    let files = [file("gone.txt"), file("folder")]
    let share = try inbox.begin(text: "Text", files: files)
    #expect(throws: (any Error).self) {
      try inbox.add(root.appendingPathComponent("nowhere"), as: files[0], to: share)
    }
    #expect(throws: (any Error).self) { try inbox.add(root, as: files[1], to: share) }
    inbox.finish(share)
    let waiting = try #require(inbox.shares().first)
    #expect(waiting.text == "Text")
    #expect(waiting.files.allSatisfy { !$0.ready && $0.problem == ShareInbox.lost })
  }

  @Test func aProblemStaysWithItsFileUntilItIsTriedAgain() throws {
    let notes = file("notes.txt")
    let share = try inbox.begin(text: "", files: [notes])
    try inbox.add(source("hello"), as: notes, to: share)
    inbox.finish(share)
    try inbox.update(share.id) { $0.files[0].problem = "Too large." }
    #expect(inbox.shares().first?.files.first?.problem == "Too large.")
    try inbox.update(share.id) { $0.files[0].problem = nil }
    #expect(inbox.shares().first?.files.first?.problem == nil)
  }

  @Test func aBrokenRecordIsClearedAway() throws {
    let kept = try inbox.begin(text: "Kept", files: [])
    let broken = root.appendingPathComponent("Shares/broken", isDirectory: true)
    try FileManager.default.createDirectory(at: broken, withIntermediateDirectories: true)
    try Data("{".utf8).write(to: broken.appendingPathComponent("share.json"))
    #expect(inbox.shares().map(\.id) == [kept.id])
    #expect(!FileManager.default.fileExists(atPath: broken.path))
  }

  @Test func sharedTextReadsAsPartOfAMessage() {
    let link = "https://example.com/a"
    #expect(SharedText.compose(title: "A page", text: link) == "A page\n" + link)
    #expect(SharedText.compose(title: "Title", text: "Some words") == "Title\n\nSome words")
    #expect(SharedText.compose(title: "Some", text: "Some words") == "Some words")
    #expect(SharedText.compose(title: nil, text: " words ") == "words")
    #expect(SharedText.append("shared", to: "") == "shared")
    #expect(SharedText.append("shared", to: "Look at this: \n") == "Look at this:\n\nshared")
    #expect(SharedText.append(" ", to: "Draft") == "Draft")
  }
}
