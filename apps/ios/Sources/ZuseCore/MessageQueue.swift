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

  /// A `WatchQueue` frame or the cloud's queue page.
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
  /// Into the turn that is running.
  case steer
  /// As the next turn, now.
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
      case .steer: "SteerQueuedMessageNow"
      case .send: "SendQueuedMessageNow"
      case .remove: "RemoveQueuedMessage"
      }
    let reply = try await rpc.call(method, ["chatId": .string(chatID), "id": .string(row.id)])
    return reply[action == .remove ? "removed" : "sent"].bool
  }
}

extension CloudTaskCommands {
  /// A follow-up for the cloud's queue, from the run it would have started.
  public static func queue(commandID: String, sessionID: String, run: JSONValue) -> JSONValue {
    let request = run["request"]
    let message = run["messageId"]
    return .object([
      "commandId": .string(commandID), "sessionId": .string(sessionID),
      "action": .object([
        "type": .string("queue"), "queueId": message, "messageId": message,
        "holdForTurnEnd": .bool(true),
        "input": .object([
          "text": request["prompt"], "computerFiles": request["attachments"],
          "runSelection": .object([
            "harness": request["harness"], "model": request["model"],
            "reasoning": request["reasoning"], "modelOptions": request["modelOptions"],
            "sandbox": request["sandbox"],
          ]),
        ]),
      ]),
      "wake": .string("explicit-resume"),
    ])
  }
  public static func act(
    _ action: QueueAction, on row: MessageQueue.Row, commandID: String, sessionID: String
  ) -> JSONValue {
    let type =
      switch action {
      case .steer: "steer-now"
      case .send: "send-now"
      case .remove: "delete"
      }
    return .object([
      "commandId": .string(commandID), "sessionId": .string(sessionID),
      "action": .object([
        "type": .string(type), "queueId": .string(row.id),
        "revision": .number(Double(row.revision)),
      ]),
      "wake": .string(action == .send ? "explicit-resume" : "preserve-sleep"),
    ])
  }
}

extension CloudClient {
  public func messageQueue(workspaceID: String, sessionID: String) async throws -> MessageQueue {
    let id = workspaceID.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
    let session = sessionID.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
    return MessageQueue(
      try await request("/v1/cloud/workspaces/\(id)/task-commands/queue?sessionId=\(session)"))
  }
}
