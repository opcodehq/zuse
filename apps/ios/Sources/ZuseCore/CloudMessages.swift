import Foundation

/// The message contract (crates/protocol/src/messages.rs), held to the same fixtures by
/// CloudMessageTests (crates/protocol/fixtures/messages). Every set of strings here can grow: an
/// unknown held reason reads as waiting, an unknown state as sent.
public enum CloudMessages {
  public static let recordVersion = 1
  public static let settingsVersion = 1

  public enum Intent: String, CaseIterable, Sendable {
    case run, queue
    case joinTurn = "join-turn"
  }
  /// What a person can do with a message that exists.
  public enum Verb: Sendable {
    case retry, dismiss, remove, sendNow, joinTurn
    case edit(JSONValue)
    case move(Int)
  }
  /// What a message carries. Without `settings` it runs on the chat's own.
  public static func input(text: String, files: [String] = [], settings: JSONValue? = nil)
    -> JSONValue
  {
    var fields: [String: JSONValue] = [
      "text": .string(text), "attachments": .array([]), "fileRefs": .array([]),
      "skillRefs": .array([]), "annotations": .array([]), "asGoal": .bool(false),
    ]
    if !files.isEmpty { fields["computerFiles"] = .array(files.map(JSONValue.string)) }
    if let settings { fields["runSelection"] = selection(settings) }
    return .object(fields)
  }
  /// A chat's config as a message names it: the server refuses what isn't a setting.
  static func selection(_ config: JSONValue) -> JSONValue? {
    guard config["harness"].string != nil, config["model"].string?.isEmpty == false else {
      return nil
    }
    var options = config["modelOptions"]
    if case .object = options {} else { options = .object([:]) }
    var fields: [String: JSONValue] = [
      "harness": config["harness"], "model": config["model"], "modelOptions": options,
      "sandbox": .string(AccessLevel.sandbox(config["sandbox"].string ?? AccessLevel.ask)),
      "plan": .bool(config["plan"].bool),
    ]
    if config["reasoning"].string != nil { fields["reasoning"] = config["reasoning"] }
    if case .object = config["payer"] { fields["payer"] = config["payer"] }
    return .object(fields)
  }
  /// The one request a message is sent as.
  public static func request(
    sessionID: String, messageID: String, input: JSONValue, intent: Intent
  ) -> JSONValue {
    var action: [String: JSONValue] = [
      "type": .string("queue"), "queueId": .string(messageID), "messageId": .string(messageID),
      "input": input, "holdForTurnEnd": .bool(intent == .queue),
    ]
    if intent == .joinTurn { action["joinTurn"] = .bool(true) }
    return .object([
      "commandId": .string(messageID), "sessionId": .string(sessionID),
      "wake": .string("explicit-resume"), "action": .object(action),
    ])
  }
  /// The one request an act is sent as. `commandID` is minted once per tap and kept while the
  /// request is sent again.
  public static func act(_ verb: Verb, on record: MessageRecord, commandID: String) -> JSONValue {
    let message: [String: JSONValue] = ["messageId": .string(record.messageID)]
    let row: [String: JSONValue] = [
      "queueId": .string(record.queueID ?? record.messageID),
      "revision": .number(Double(record.revision)),
    ]
    let (type, fields, wakes): (String, [String: JSONValue], Bool) =
      switch verb {
      case .retry: ("retry", message, true)
      case .dismiss: ("dismiss", message, false)
      case .remove: ("delete", row, false)
      case .edit(let input): ("edit", row.merging(["input": input]) { $1 }, false)
      case .move(let index):
        ("move", row.merging(["toIndex": .number(Double(index))]) { $1 }, false)
      case .sendNow: ("send-now", row, true)
      case .joinTurn: ("steer-now", row.merging(["explicit": .bool(true)]) { $1 }, false)
      }
    return .object([
      "commandId": .string(commandID), "sessionId": .string(record.sessionID),
      "wake": .string(wakes ? "explicit-resume" : "preserve-sleep"),
      "action": .object(fields.merging(["type": .string(type)]) { $1 }),
    ])
  }
  /// What changed between two configs of a chat, naming only that.
  public static func pick(from before: JSONValue, to after: JSONValue) -> JSONValue {
    var pick: [String: JSONValue] = [:]
    let model = ["harness", "model", "reasoning", "modelOptions"]
    if model.contains(where: { before[$0] != after[$0] }), let chosen = selection(after) {
      var fields: [String: JSONValue] = [:]
      for key in model where chosen[key] != .null { fields[key] = chosen[key] }
      // Who pays stays as it is for as long as the model does.
      if before["harness"] == after["harness"], before["model"] == after["model"],
        chosen["payer"] != .null
      {
        fields["payer"] = chosen["payer"]
      }
      pick["model"] = .object(fields)
    }
    if before["sandbox"] != after["sandbox"], after["sandbox"].string != nil {
      pick["access"] = after["sandbox"]
    }
    if before["plan"].bool != after["plan"].bool { pick["plan"] = .bool(after["plan"].bool) }
    return .object(pick)
  }
}

/// One message, from the moment the server accepted it. The server is its only writer.
public struct MessageRecord: Equatable, Sendable, Identifiable {
  public enum State: String, Sendable {
    case accepted, held, delivered, started, finished, failed, cancelled, interrupted, other
  }
  /// What an accepted message waits for. None of it is ever a refusal.
  public enum Wait: Sendable {
    /// Its computer: nothing to show but the thinking indicator.
    case computer
    /// The turn before it.
    case turn
    case person
  }
  public let messageID: String
  public let sessionID: String
  public let state: State
  public let heldReason: String?
  public let outcomeCode: String?
  /// It ended failed or interrupted, and nobody has retried or dismissed it.
  public let noticeOpen: Bool
  public let canRetry: Bool
  public let attempt: Int
  public let revision: Int
  public let position: Int?
  public let queueID: String?
  public let acceptedAt: Date
  public let text: String
  public let files: Int
  public var id: String { messageID }

  public init?(_ value: JSONValue) {
    guard let messageID = value["messageId"].string else { return nil }
    self.messageID = messageID
    sessionID = value["sessionId"].string ?? ""
    state = value["state"].string.flatMap(State.init(rawValue:)) ?? .other
    heldReason = value["heldReason"].string
    outcomeCode = value["outcomeCode"].string
    noticeOpen = value["noticeOpen"].bool
    canRetry = value["canRetry"].bool
    attempt = value["attempt"].int ?? 1
    revision = value["revision"].int ?? 0
    position = value["position"].int
    queueID = value["queueId"].string
    acceptedAt = Date(timeIntervalSince1970: Double(value["acceptedAt"].int ?? 0) / 1000)
    let input = value["input"]
    text = MessageQueue.written(input["text"].string ?? "")
    files = input["attachments"].array.count + input["computerFiles"].array.count
  }
  public var wait: Wait? {
    guard state == .held else { return state == .accepted ? .computer : nil }
    switch heldReason {
    case "computer-asleep", "computer-waking", "computer-updating", "agent-updating",
      "computer-restarting", "computer-recreating", "computer-starting",
      "moving-to-another-computer":
      return .computer
    case "computer-needs-attention", "plan-or-credits-needed", "sender-access-changed":
      return .person
    default: return .turn
    }
  }
  /// Sent, and on its way into the transcript.
  public var onItsWay: Bool { wait == .computer || state == .delivered || state == .started }
  /// What to say when it waits for a person.
  public var waitText: String? {
    switch heldReason {
    case "computer-needs-attention": "This computer needs attention"
    case "plan-or-credits-needed": "Needs a paid plan or credits"
    case "sender-access-changed": "The sender’s access to this chat changed"
    default: nil
    }
  }
  /// Why it ended, in the words of crates/protocol/src/failure_class.rs.
  public var endText: String {
    switch outcomeCode {
    case "model_capacity": "Model at capacity"
    case "cli_model_unsupported": "Model needs a newer Codex"
    case "auth_failed": "Agent sign-in failed"
    case "harness_crash": "Agent stopped unexpectedly"
    case "runtime_lost": "Computer lost this turn"
    case "network": "Agent couldn’t reach its provider"
    case "timeout": "Agent timed out"
    case "stalled": "Agent stopped responding"
    case "not_started": "Agent didn’t start"
    default: state == .failed ? "This message failed" : "This message was interrupted"
    }
  }
}

/// What a chat runs with, shared by everyone in it. A view with a lower revision is stale.
public struct CloudSettings: Equatable, Sendable {
  public let settings: JSONValue?
  public let revision: Int
  /// What nobody can change here: `access` for an Intern.
  public let fixed: [String]
  public init?(_ value: JSONValue) {
    guard let revision = value["revision"].int else { return nil }
    self.revision = revision
    if case .object = value["settings"] { settings = value["settings"] } else { settings = nil }
    fixed = value["fixed"].array.compactMap(\.string)
  }
}

/// What one read of a cloud chat says of its messages and settings. Each part is there only when
/// the server names it in this very read: either can be turned off at any time.
public struct CloudConversation: Equatable, Sendable {
  /// Nil when the server keeps no message records.
  public let records: [MessageRecord]?
  public private(set) var settings: CloudSettings?
  public let settingsKept: Bool
  public init(_ page: JSONValue) {
    records =
      (page["messageRecordVersion"].int ?? 0) >= CloudMessages.recordVersion
      ? page["messages"].array.compactMap(MessageRecord.init) : nil
    settingsKept =
      (page["conversationSettingsVersion"].int ?? 0) >= CloudMessages.settingsVersion
    settings = settingsKept ? CloudSettings(page["conversationSettings"]) : nil
  }
  public func record(of message: PendingMessage) -> MessageRecord? {
    records?.first { $0.messageID == message.messageID }
  }
  /// This read, with settings no older than those already known.
  public func after(_ earlier: CloudConversation?) -> CloudConversation {
    guard settingsKept, let known = earlier?.settings else { return self }
    return with(known)
  }
  public func with(_ view: CloudSettings) -> CloudConversation {
    guard settingsKept, view.revision > (settings?.revision ?? -1) else { return self }
    var next = self
    next.settings = view
    return next
  }
  /// The messages waiting for the turn before them, or for a person.
  public var queue: MessageQueue {
    var queue = MessageQueue()
    let waiting = (records ?? []).filter { $0.state == .held && $0.wait != .computer }
      .sorted { ($0.position ?? .max, $0.acceptedAt) < ($1.position ?? .max, $1.acceptedAt) }
    queue.rows = waiting.map(MessageQueue.Row.init)
    queue.paused = waiting.contains { $0.heldReason == "paused-by-person" }
    return queue
  }
  /// The newest message that ended without anybody having dealt with it.
  public var notice: MessageRecord? {
    records?.filter(\.noticeOpen).max { $0.acceptedAt < $1.acceptedAt }
  }
}

extension MessageQueue.Row {
  init(_ record: MessageRecord) {
    self.init(
      id: record.queueID ?? record.messageID, messageID: record.messageID, text: record.text,
      files: record.files, editing: record.heldReason == "being-edited",
      revision: record.revision, waitText: record.waitText)
  }
}

/// How a request to the cloud ended when it wasn't answered with a success.
public enum CloudSendFailure: LocalizedError, Equatable {
  /// Final: nothing was admitted.
  case refused(String)
  /// It may or may not have been admitted; the same request is safe.
  case noAnswer
  /// This device has no connection.
  case offline

  public var errorDescription: String? {
    switch self {
    case .refused(let reason): reason
    case .offline: "You’re offline."
    case .noAnswer: "Couldn’t reach the cloud. Try again."
    }
  }
  public init(_ error: Error) {
    if let failure = error as? CloudSendFailure {
      self = failure
    } else if let failure = error as? ClientError, let status = failure.status {
      let final = (400..<500).contains(status) && ![401, 408, 429].contains(status)
      // A new computer's chat may not be registered yet.
      let later = failure.code == "cloud_task_session_not_registered"
      self = final && !later ? .refused(failure.message) : .noAnswer
    } else if let failure = error as? URLError,
      [.notConnectedToInternet, .dataNotAllowed, .internationalRoamingOff].contains(failure.code)
    {
      self = .offline
    } else {
      self = .noAnswer
    }
  }
}

extension CloudClient {
  private func segment(_ value: String) -> String {
    value.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
  }
  /// Sends one request until the cloud answers it, for as long as a message gets (the numbers of
  /// crates/protocol/src/message_budget.rs). Throws a `CloudSendFailure`. `arrived` says that the
  /// cloud turned out to have it already, which is an answer too.
  public func deliver(
    workspaceID: String, request body: JSONValue, attempts: Int = 12,
    wait: @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) },
    arrived: @Sendable () async -> Bool = { false }
  ) async throws {
    for attempt in 1... {
      do {
        return try await submitTaskCommand(workspaceID: workspaceID, request: body)
      } catch is CancellationError {
        throw CancellationError()
      } catch {
        let failure = CloudSendFailure(error)
        guard failure == .noAnswer, attempt < attempts else { throw failure }
        try await wait(.milliseconds(min(500 << min(attempt - 1, 4), 5000)))
        if await arrived() { return }
      }
    }
  }
  /// Changes what a chat runs with, for everyone in it. It never wakes the computer.
  public func pickSettings(workspaceID: String, sessionID: String, pick: JSONValue) async throws
    -> CloudSettings?
  {
    CloudSettings(
      try await request(
        "/v1/cloud/workspaces/\(segment(workspaceID))/conversations/\(segment(sessionID))/settings",
        method: "POST", body: pick))
  }
}
