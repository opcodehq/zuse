import Foundation
import Testing

@testable import ZuseCore

struct ArchiveTests {
  func directory() -> URL {
    FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  }
  let key = Data(repeating: 42, count: 32)

  @Test func restartPreservesDraftAndExactCommandIdentity() async throws {
    let directory = directory()
    defer { try? FileManager.default.removeItem(at: directory) }
    let first = try ArchiveStore(directory: directory, key: key)
    let message = PendingMessage(sessionID: "session", text: "Do the work")
    try await first.enqueue(message)
    _ = try await first.markAttempted(message.id, sessionID: "session")
    try await first.saveDraft("Next message", sessionID: "session")
    let restarted = try ArchiveStore(directory: directory, key: key)
    let restored = try await restarted.load("session")
    #expect(restored.draft == "Next message")
    #expect(restored.pending.first?.id == message.id)
    #expect(restored.pending.first?.messageID == message.messageID)
    #expect(restored.pending.first?.delivery == .uncertain)
  }
  @Test func wrongKeyCannotReadArchive() async throws {
    let directory = directory()
    defer { try? FileManager.default.removeItem(at: directory) }
    let first = try ArchiveStore(directory: directory, key: key)
    try await first.saveDraft("private content", sessionID: "session")
    let other = try ArchiveStore(directory: directory, key: Data(repeating: 43, count: 32))
    await #expect(throws: (any Error).self) { _ = try await other.load("session") }
    let bytes = try Data(
      contentsOf: #require(
        FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)
          .first))
    #expect(!String(decoding: bytes, as: UTF8.self).contains("private content"))
  }
  @Test func cancelledDraftAndCheckpointTasksCannotOverwriteNewerSavedState() async throws {
    let directory = directory()
    defer { try? FileManager.default.removeItem(at: directory) }
    let store = try ArchiveStore(directory: directory, key: key)
    try await store.saveDraft("Current draft", sessionID: "session")
    try await store.saveMetadata(.string("Current session"), sessionID: "session")
    for operation in 0..<3 {
      let cancelled = Task {
        withUnsafeCurrentTask { $0?.cancel() }
        switch operation {
        case 0: try await store.saveDraft("Obsolete draft", sessionID: "session")
        case 1: try await store.saveMetadata(.string("Obsolete session"), sessionID: "session")
        default:
          try await store.saveMessages(
            [
              ChatMessage(
                id: "obsolete", sessionId: "session", role: "user",
                content: .string("Obsolete checkpoint"), createdAt: "now")
            ], sessionID: "session")
        }
      }
      await #expect(throws: CancellationError.self) { try await cancelled.value }
    }
    let restarted = try ArchiveStore(directory: directory, key: key)
    let record = try await restarted.load("session")
    #expect(record.draft == "Current draft")
    #expect(record.metadata == .string("Current session"))
    #expect(record.messages.isEmpty)
  }
  @Test func observedMessageSettlesUncertainOutboxEntry() async throws {
    let directory = directory()
    defer { try? FileManager.default.removeItem(at: directory) }
    let store = try ArchiveStore(directory: directory, key: key)
    let pending = PendingMessage(sessionID: "session", text: "Hello")
    try await store.enqueue(pending)
    let message = ChatMessage(
      id: pending.messageID, sessionId: "session", role: "user",
      content: .object(["_tag": .string("user"), "text": .string("Hello")]), createdAt: "now")
    try await store.saveMessages([message], sessionID: "session")
    #expect(try await store.load("session").pending.isEmpty)
  }
  @Test func erasedArchiveCannotBeResurrectedByAnOldTask() async throws {
    let directory = directory()
    defer { try? FileManager.default.removeItem(at: directory) }
    let store = try ArchiveStore(directory: directory, key: key)
    try await store.saveDraft("private", sessionID: "session")
    try await store.erase()
    await #expect(throws: ClientError.self) {
      try await store.saveDraft("stale", sessionID: "session")
    }
    #expect(!FileManager.default.fileExists(atPath: directory.path))
  }
}

extension ArchiveTests {
  @Test func interactionRetryAfterRestartKeepsExactCommandAndDecision() async throws {
    let directory = directory()
    defer { try? FileManager.default.removeItem(at: directory) }
    let first = try ArchiveStore(directory: directory, key: key)
    let fields: [String: JSONValue] = [
      "outcome": .string("approved"), "feedback": .string("Use this plan"),
    ]
    let response = try await first.prepareInteractionResponse(
      method: "session.plan.respond", itemID: "plan", sessionID: "session", fields: fields)
    let restarted = try ArchiveStore(directory: directory, key: key)
    let retry = try await restarted.prepareInteractionResponse(
      method: response.method, itemID: response.itemID, sessionID: response.sessionID,
      fields: fields)
    #expect(retry.payload == response.payload)
    #expect(retry.payload["toolCallId"]?.string == "plan")
    #expect(retry.payload["commandId"]?.string == response.commandID)
    await #expect(throws: ClientError.self) {
      _ = try await restarted.prepareInteractionResponse(
        method: response.method, itemID: response.itemID,
        sessionID: response.sessionID, fields: ["outcome": .string("cancelled")])
    }
    try await restarted.confirmInteractionResponse(retry)
    let reopened = try ArchiveStore(directory: directory, key: key)
    #expect(
      try await reopened.interactionResponse(
        method: response.method, itemID: response.itemID, sessionID: response.sessionID)?.confirmed
        == true)
  }
}
