import Foundation

/// Delivery for cloud chats whose runtime only takes server-admitted commands. Such a runtime
/// refuses a direct `QueueCommand` with `cloud_server_command_admission_required`; the same
/// command is posted to the cloud API instead, which admits it durably and hands it to the
/// runtime, as desktop's cloud composer does.
public enum CloudTaskCommands {
  public static let admissionRequired = "cloud_server_command_admission_required"

  /// True for a runtime's refusal of a direct session command.
  public static func requiresAdmission(_ error: Error) -> Bool {
    if let failure = error as? ClientError {
      return failure.code == admissionRequired || failure.message.contains(admissionRequired)
    }
    return "\(error)".contains(admissionRequired)
  }

  /// The admission request for one session command (what `QueueCommand` carries in `command`).
  /// A run is made task-relative: a cloud run starts in its task's folder and never resumes a
  /// harness session from another computer. A new message may wake a sleeping cloud computer;
  /// answering or stopping never does.
  public static func request(commandID: String, sessionID: String, command: JSONValue)
    -> JSONValue
  {
    var payload = command
    if payload["kind"].string == "run", case .object(var run) = payload["request"] {
      run["cwd"] = .string(".")
      run["resume"] = JSONValue.null
      if (run["plan"] ?? .null).bool != true { run.removeValue(forKey: "plan") }
      payload = payload.setting("request", to: .object(run))
    }
    let messageID = payload["messageId"].string ?? "message:\(commandID)"
    let wakes = payload["kind"].string == "run"
    return .object([
      "commandId": .string(commandID), "sessionId": .string(sessionID),
      "action": .object([
        "type": .string("submit"), "messageId": .string(messageID), "payload": payload,
      ]),
      "wake": .string(wakes ? "explicit-resume" : "preserve-sleep"),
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
    // A run whose computer is still waking is queued for it instead of refused.
    let response = try await request(
      "/v1/cloud/workspaces/\(id)/task-commands?queueWhileWaiting=true", method: "POST",
      body: body)
    guard response["durablyAdmitted"].bool, response["commandId"] == body["commandId"] else {
      throw ClientError(
        "The cloud didn’t confirm this message. Check the chat before sending it again.")
    }
  }
}
