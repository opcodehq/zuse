import Foundation

/// What a cloud chat asks of its computer other than a message (stopping, answering, a new
/// session): posted to the cloud API, which admits it durably and hands it to the computer.
public enum CloudTaskCommands {
  /// The request for one session command (what `QueueCommand` carries in `command`). None of
  /// them wakes a sleeping computer; only a message does, and messages don't come this way.
  public static func request(commandID: String, sessionID: String, command: JSONValue)
    -> JSONValue
  {
    .object([
      "commandId": .string(commandID), "sessionId": .string(sessionID),
      "action": .object([
        "type": .string("submit"),
        "messageId": .string(command["messageId"].string ?? "message:\(commandID)"),
        "payload": command,
      ]),
      "wake": .string("preserve-sleep"),
    ])
  }
}

extension CloudTaskCommands {
  /// Adds a session to a cloud chat. Its computer needn't be awake; it learns of the session with
  /// its first message.
  public static func createSession(commandID: String, sessionID: String) -> JSONValue {
    .object([
      "commandId": .string(commandID), "sessionId": .string(sessionID),
      "action": .object(["type": .string("create-session"), "title": JSONValue.null]),
      "wake": .string("preserve-sleep"),
    ])
  }
}

extension CloudClient {
  /// Posts one admission request. It succeeds only once the server confirms it durably admitted
  /// this very command, so a lost response can be retried under the same command id.
  public func submitTaskCommand(workspaceID: String, request body: JSONValue) async throws {
    let id = workspaceID.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
    let response = try await request(
      "/v1/cloud/workspaces/\(id)/task-commands?queueWhileWaiting=true", method: "POST",
      body: body)
    guard response["durablyAdmitted"].bool, response["commandId"] == body["commandId"] else {
      throw ClientError(
        "The cloud didn’t confirm this message. Check the chat before sending it again.")
    }
  }
}
