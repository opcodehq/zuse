import Foundation
import Testing

@testable import ZuseCore

private let run: JSONValue = .object([
  "kind": .string("run"), "messageId": .string("m1"),
  "request": .object([
    "prompt": .string("Then the docs" + MessageQueue.attachmentNote + "- /uploads/a.png"),
    "attachments": .array([.string("/uploads/a.png")]), "harness": .string("claude-code"),
    "cwd": .string("/repo"), "model": .string("opus"), "reasoning": .null,
    "modelOptions": .object([:]), "sandbox": .string("workspace-write"),
  ]),
])

@Test func aComputersQueueShowsWhatWasWritten() {
  let queue = MessageQueue(
    .object([
      "paused": .bool(true),
      "items": .array([
        .object(["id": .string("a"), "text": .string("First"), "attachments": .array([])]),
        .object([
          "id": .string("b"), "text": run["request"]["prompt"],
          "attachments": .array([.string("/uploads/a.png")]),
          "deliveryGate": .object(["kind": .string("editing")]),
        ]),
      ]),
    ]))
  #expect(queue.paused)
  #expect(queue.rows.map(\.text) == ["First", "Then the docs"])
  #expect(queue.rows.map(\.messageID) == ["a", "b"])
  #expect(queue.rows.map(\.files) == [0, 1])
  #expect(queue.rows.map(\.editing) == [false, true])
}

private func entry(_ id: String, _ text: String) -> JSONValue {
  .object([
    "id": .string(id), "role": .string("user"), "createdAt": .number(1),
    "parts": .array([
      .object(["id": .string("t0"), "kind": .string("text"), "text": .string(text)])
    ]),
  ])
}
private func history(_ entries: [JSONValue]) -> JSONValue {
  .object([
    "source": .string("runtime"),
    "head": .object(["transcript": .object(["reset": .array(entries)])]),
  ])
}

@Test func aCloudChatsHistoryCarriesOnFromWhatIsSaved() {
  let saved = CloudHistory.messages(
    history([entry("1", "one"), entry("2", "two")]), sessionID: "s")
  let latest = CloudHistory.messages(
    history([entry("2", "two, edited"), entry("3", "three")]), sessionID: "s")
  let merged = CloudHistory.merge(cached: saved, latest: latest)
  #expect(merged.map { $0.content["text"].string } == ["one", "two, edited", "three"])
  // Nothing in common: what is newest. Nothing new: what was saved.
  #expect(CloudHistory.merge(cached: [saved[0]], latest: latest) == latest)
  #expect(CloudHistory.merge(cached: saved, latest: []) == saved)
}

@Test func aCloudChatWithoutHistoryHasNoMessages() {
  #expect(CloudHistory.messages(history([]), sessionID: "s").isEmpty)
  #expect(
    CloudHistory.messages(.object(["source": .string("object-fallback")]), sessionID: "s").isEmpty)
}
