import Foundation

#if canImport(CryptoKit)
  import CryptoKit
#else
  import Crypto
#endif
#if canImport(FoundationNetworking)
  import FoundationNetworking
#endif

/// The message contract (crates/protocol/src/messages.rs): three routes, and every shape that goes
/// over them, here and nowhere else. Every set of strings can grow: an unknown held reason reads
/// as waiting, an unknown state as sent, an unknown refusal says so in general words.
public enum CloudMessages {
  public enum Intent: String, CaseIterable, Sendable {
    case run, queue
    case joinTurn = "join-turn"
  }
  /// What a person can do with a message the server has.
  public enum Verb: String, Sendable {
    case cancel, retry, dismiss
    case sendNow = "send-now"
    case joinTurn = "join-turn"
  }
  static func segment(_ value: String) -> String {
    value.addingPercentEncoding(
      withAllowedCharacters: CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-._~")))
      ?? ""
  }
  /// What support asks for: the same eight characters the server's log has for the message
  /// (the first 40 bits of its id's SHA-256, in Crockford base 32).
  public static func reference(of messageID: String) -> String {
    let alphabet = Array("0123456789ABCDEFGHJKMNPQRSTVWXYZ")
    let bits = SHA256.hash(data: Data(messageID.utf8)).prefix(5).reduce(UInt64(0)) {
      $0 << 8 | UInt64($1)
    }
    return String((0..<8).map { alphabet[Int(bits >> UInt64(35 - 5 * $0) & 31)] })
  }
  /// `POST` submits a message; `GET` reads the conversation's records.
  public static func path(workspaceID: String, sessionID: String) -> String {
    "/v1/cloud/workspaces/\(segment(workspaceID))/conversations/\(segment(sessionID))/messages"
  }
  public static func actPath(workspaceID: String, sessionID: String, messageID: String) -> String {
    path(workspaceID: workspaceID, sessionID: sessionID) + "/\(segment(messageID))/act"
  }
  /// Records changed after `since`; without it, all that matter now.
  public static func recordsPath(workspaceID: String, sessionID: String, since: Int? = nil)
    -> String
  {
    path(workspaceID: workspaceID, sessionID: sessionID) + (since.map { "?since=\($0)" } ?? "")
  }
  /// Where a message's files are on the chat's computer.
  public static func files(_ attachments: [JSONValue]) throws -> [String] {
    try attachments.map { ref in
      guard let path = ref["path"].string ?? ref["id"].string, path.hasPrefix("/") else {
        throw ClientError("Upload this attachment to the connected host again.")
      }
      return path
    }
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
  /// The bytes a message is sent as, every time. `settings` is what the chat showed when Send was
  /// tapped; without it the message runs on the chat's own.
  public static func submit(
    messageID: String, text: String, files: [String] = [], settings: JSONValue? = nil,
    intent: Intent
  ) throws -> String {
    var fields: [String: JSONValue] = [
      "messageId": .string(messageID), "intent": .string(intent.rawValue),
      "content": .object([
        "text": .string(text.isEmpty && !files.isEmpty ? "Please review the attached files." : text),
        "attachments": .array([]), "fileRefs": .array([]), "skillRefs": .array([]),
        "annotations": .array([]), "asGoal": .bool(false),
      ].merging(files.isEmpty ? [:] : ["computerFiles": .array(files.map(JSONValue.string))]) {
        $1
      }),
    ]
    if let settings = settings.flatMap(selection) { fields["settings"] = settings }
    return String(decoding: try encoded(.object(fields)), as: UTF8.self)
  }
  public static func act(_ verb: Verb) -> Data {
    (try? encoded(.object(["verb": .string(verb.rawValue)]))) ?? Data()
  }
  private static func encoded(_ value: JSONValue) throws -> Data {
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
    return try encoder.encode(value)
  }

  /// The server has the message: it is the server's from here on.
  public struct Receipt: Equatable, Sendable {
    public let messageID: String
    public let state: MessageRecord.State
    /// Why the chat kept its own settings instead of those the message named, in the server's word.
    public var settingsKept: String? = nil
    public var cancelled: Bool { state == .cancelled }
  }
  /// The server will not take it. Final.
  public struct Refusal: Codable, Equatable, Sendable {
    public let reason: String
    public let code: String
    public init(reason: String, code: String) {
      self.reason = reason
      self.code = code
    }
    /// What the row shows under its words, for whoever is asked about it.
    public func detail(of messageID: String) -> String {
      MessageCodes.reference(reason, of: messageID)
    }
    /// A listed code's sentence wins over its reason's.
    public var words: String { MessageCodes.texts[code] ?? MessageCodes.text(reason) }
  }
  public enum Answer: Equatable, Sendable {
    case receipt(Receipt)
    case refusal(Refusal)
    /// A timeout, an error without a refusal in it, or anything unreadable: nothing is known, and
    /// the same bytes go again.
    case none
  }
  /// What the server said of `messageID`, if it said anything.
  public static func answer(_ reply: (status: Int, body: Data)?, messageID: String) -> Answer {
    guard let reply, let body = try? JSONDecoder().decode(JSONValue.self, from: reply.body) else {
      return .none
    }
    if reply.status == 200, body["messageId"].string == messageID,
      let state = body["state"].string
    {
      return .receipt(
        Receipt(
          messageID: messageID, state: MessageRecord.State(rawValue: state) ?? .other,
          settingsKept: body["settingsKept"].string))
    }
    if (400..<500).contains(reply.status), let reason = body["reason"].string,
      let code = body["code"].string
    {
      return .refusal(Refusal(reason: reason, code: code))
    }
    return .none
  }
}

/// One message, from the moment the server accepted it. The server is its only writer.
public struct MessageRecord: Equatable, Sendable, Identifiable {
  public enum State: String, Sendable {
    case accepted, held, delivered, started, finished, failed, cancelled, interrupted, other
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
  /// Its files on the chat's computer: what a phone can put back into its composer.
  public let paths: [String]
  /// Who sent it, in the server's word for it; nil for one stored before that was kept.
  public let origin: String?
  /// Where the server placed it: in the queue, rather than next to run.
  public let queued: Bool
  /// Set when it ran on the chat's own settings instead of those it named: the server's word for
  /// why, which can be one this app doesn't know.
  public let settingsKept: String?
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
    paths = input["computerFiles"].array.compactMap(\.string)
    files = input["attachments"].array.count + paths.count
    origin = value["origin"].string
    queued = value["intent"].string == "queue"
    settingsKept = value["settingsKept"].string
  }
  /// It waits in the queue: a queue row.
  public var inQueue: Bool { state == .held && queued }
  /// Held for anything but what passes by itself, so a reason this app has never heard of is
  /// never hidden. A pause and another device's edit are the queue's own matters.
  public var needsPerson: Bool {
    guard state == .held, let heldReason else { return false }
    return !MessageCodes.waiting.contains(heldReason)
      && !["paused-by-person", "being-edited"].contains(heldReason)
  }
  /// Sent, and about to run or running: on its way into the transcript, its computer's wait
  /// included.
  public var onItsWay: Bool {
    [.accepted, .delivered, .started].contains(state) || (state == .held && !queued)
  }
  /// Why a message held for a person waits, with what to quote when asking about it.
  public var waitText: String? {
    guard needsPerson, let heldReason else { return nil }
    return MessageCodes.text(heldReason) + " " + MessageCodes.reference(heldReason, of: messageID)
  }
  /// Why it ended, in the words of crates/protocol/src/failure_class.rs.
  public var endText: String {
    switch outcomeCode {
    case "model_capacity": "Model at capacity"
    case "cli_model_unsupported": "Model needs a newer Codex"
    case "auth_failed": "Agent sign-in failed"
    case "network": "Agent couldn’t reach its provider"
    case "timeout": "Agent timed out"
    case "not_started": "Agent didn’t start"
    default: MessageCodes.text(outcomeCode ?? "")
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

/// A cloud chat's messages and settings as the server says, built up from its records reads.
public struct CloudConversation: Equatable, Sendable {
  public private(set) var records: [MessageRecord] = []
  public private(set) var settings: CloudSettings?
  /// Where the next read starts.
  public private(set) var revision: Int?
  /// The queue is paused, as the last read said.
  public private(set) var paused = false
  /// Messages that are drafts again. A read that left the server before that still has them.
  private var takenBack = Set<String>()
  public init() {}
  /// The server cancelled a message and its text is a draft again: it shows nowhere else.
  public mutating func takeBack(_ messageID: String) {
    takenBack.insert(messageID)
    records.removeAll { $0.messageID == messageID }
  }
  /// The messages that ran on the chat's own settings instead of those they named.
  public var settingsKept: Set<String> {
    Set(records.filter { $0.settingsKept != nil }.map(\.messageID))
  }
  /// Takes in one records read; true when the server has more after it.
  @discardableResult public mutating func merge(_ read: JSONValue) -> Bool {
    guard case .object(let fields) = read else { return false }
    // Said anew by every read: absent is not paused.
    if case .object? = fields["paused"] { paused = true } else { paused = false }
    for record in read["records"].array.compactMap(MessageRecord.init)
    where !takenBack.contains(record.messageID) {
      if let index = records.firstIndex(where: { $0.messageID == record.messageID }) {
        if record.revision >= records[index].revision { records[index] = record }
      } else {
        records.append(record)
      }
    }
    if let next = read["revision"].int { revision = max(revision ?? next, next) }
    if let view = CloudSettings(read["settings"]), view.revision >= (settings?.revision ?? -1) {
      settings = view
    }
    return read["more"].bool
  }
  public func record(_ messageID: String) -> MessageRecord? {
    records.first { $0.messageID == messageID }
  }
  /// The messages the server placed in the queue.
  public var queue: MessageQueue {
    var queue = MessageQueue()
    queue.rows = records.filter(\.inQueue)
      .sorted { ($0.position ?? .max, $0.acceptedAt) < ($1.position ?? .max, $1.acceptedAt) }
      .map(MessageQueue.Row.init)
    queue.paused = paused
    return queue
  }
  /// Messages placed to run that only a person can get going again.
  public var held: [MessageRecord] { records.filter { $0.needsPerson && !$0.queued } }
  /// The newest message that ended without anybody having dealt with it.
  public var notice: MessageRecord? {
    records.filter(\.noticeOpen).max { $0.acceptedAt < $1.acceptedAt }
  }
}

extension MessageQueue.Row {
  init(_ record: MessageRecord) {
    self.init(
      id: record.queueID ?? record.messageID, messageID: record.messageID, text: record.text,
      // Another device's edit never blocks a row here: phones hold no leases.
      files: record.files, editing: false,
      revision: record.revision, waitText: record.waitText)
  }
}

extension CloudClient {
  /// One request whose answer is read as it is: nil when there was none. Nothing here throws on a
  /// refusal or an error, because only the caller knows what either means for its message.
  public func raw(_ method: String, _ path: String, body: Data? = nil) async -> (
    status: Int, body: Data
  )? {
    guard baseURL.scheme == "https", let url = URL(string: path, relativeTo: baseURL)?.absoluteURL,
      url.host == baseURL.host, url.port == baseURL.port, let token = try? await resolvedToken()
    else { return nil }
    var request = URLRequest(url: url)
    request.httpMethod = method
    request.timeoutInterval = 20
    request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
    if let organizationID {
      request.setValue("organization:" + organizationID, forHTTPHeaderField: "x-zuse-workspace")
    }
    if let body {
      request.httpBody = body
      request.setValue("application/json", forHTTPHeaderField: "Content-Type")
    }
    guard let (data, response) = try? await session.data(for: request),
      let status = (response as? HTTPURLResponse)?.statusCode
    else { return nil }
    ZuseTrace.log("cloud-http", "\(method) \(url.path) → \(status)")
    return (status, data)
  }
  /// One read of a chat's records, for `CloudConversation.merge`.
  public func records(workspaceID: String, sessionID: String, since: Int?) async throws
    -> JSONValue
  {
    try await request(
      CloudMessages.recordsPath(workspaceID: workspaceID, sessionID: sessionID, since: since))
  }
  /// Acts on a message the server has, asking again while there is no answer, for about as long
  /// as a person waits for a tap.
  public func act(
    _ verb: CloudMessages.Verb, workspaceID: String, sessionID: String, messageID: String,
    attempts: Int = 6,
    wait: @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }
  ) async throws -> CloudMessages.Receipt {
    let path = CloudMessages.actPath(
      workspaceID: workspaceID, sessionID: sessionID, messageID: messageID)
    for attempt in 1...attempts {
      switch CloudMessages.answer(
        await raw("POST", path, body: CloudMessages.act(verb)), messageID: messageID)
      {
      case .receipt(let receipt): return receipt
      case .refusal(let refusal): throw ClientError(refusal.words, code: refusal.reason)
      case .none:
        if attempt < attempts { try await wait(.milliseconds(min(500 << (attempt - 1), 5000))) }
      }
    }
    throw ClientError("Couldn’t reach the cloud. Try again.")
  }
}
