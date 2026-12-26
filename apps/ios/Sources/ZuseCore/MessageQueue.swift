import Foundation

/// Messages waiting for the agent to finish its turn, as the chat's computer or the cloud keeps
/// them. Both send the first one by themselves when the turn ends.
public struct MessageQueue: Equatable, Sendable {
  public struct Row: Identifiable, Equatable, Sendable {
    public let id: String
    /// The message this becomes in the chat.
    public let messageID: String
    public let text: String
    public let files: Int
    /// Being rewritten on another device.
    public let editing: Bool
    /// The version a cloud change must name.
    let revision: Int
    /// Set when it waits for a person rather than for the turn.
    public var waitText: String? = nil
  }
  public var rows: [Row] = []
  /// Stopping the agent holds the queue until the next message.
  public var paused = false
  public init() {}

  /// A `WatchQueue` frame.
  public init(_ value: JSONValue) {
    paused = value["paused"].bool
    rows = value["items"].array.compactMap { item in
      guard let id = item["id"].string else { return nil }
      var gated = false
      for key in ["deliveryGate", "editing"] {
        if case .object = item[key] { gated = true }
      }
      return Row(
        id: id, messageID: item["messageId"].string ?? id,
        text: Self.written(item["text"].string ?? ""),
        files: item["attachments"].array.count + item["computerFiles"].array.count,
        editing: gated, revision: item["revision"].int ?? 0)
    }
  }

  static let attachmentNote = "\n\nAttached images (local files — open them to view):\n"
  /// What the person wrote, without the note that tells the agent where its files are.
  static func written(_ text: String) -> String {
    text.range(of: attachmentNote).map { String(text[..<$0.lowerBound]) } ?? text
  }
}

/// What can be done with a waiting message.
public enum QueueAction: Sendable {
  /// "Send now": into the turn that is running, or as the next one. It never stops a turn.
  case send
  case remove
}

extension CanonicalWorkspace {
  /// Queues a follow-up, from the run it would have started.
  public func queueMessage(chatID: String, run: JSONValue) async throws {
    let request = run["request"]
    _ = try await rpc.call(
      "QueueMessage",
      [
        "chatId": .string(chatID),
        // The computer adds its own note about the files.
        "text": .string(MessageQueue.written(request["prompt"].string ?? "")),
        "attachments": request["attachments"], "holdForTurnEnd": .bool(true),
      ])
  }
  /// False when the message had already left the queue.
  public func act(_ action: QueueAction, on row: MessageQueue.Row, chatID: String) async throws
    -> Bool
  {
    let method =
      switch action {
      // Computers not yet updated stop the turn for `SendQueuedMessageNow`.
      case .send: "SteerQueuedMessageNow"
      case .remove: "RemoveQueuedMessage"
      }
    let reply = try await rpc.call(method, ["chatId": .string(chatID), "id": .string(row.id)])
    return reply[action == .remove ? "removed" : "sent"].bool
  }
}
