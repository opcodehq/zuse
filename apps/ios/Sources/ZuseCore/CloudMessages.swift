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
  /// A message's bytes, naming `settings` as well.
  static func naming(_ body: String, settings: JSONValue) throws -> String {
    let sent = try JSONDecoder().decode(JSONValue.self, from: Data(body.utf8))
    guard let settings = selection(settings) else { return body }
    return String(decoding: try encoded(sent.setting("settings", to: settings)), as: UTF8.self)
  }
  /// What a chat is saved with, from a read of its records: empty for a chat that was opened
  /// empty and has none yet, nil when that was no answer.
  static func savedSettings(_ reply: (status: Int, body: Data)?) -> JSONValue? {
    guard let reply, reply.status == 200,
      let view = try? JSONDecoder().decode(JSONValue.self, from: reply.body)["settings"],
      case .object = view
    else { return nil }
    if case .object = view["settings"] { return view["settings"] }
    return .object([:])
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
  /// Nil for one no agent ever started on.
  public let startedAt: Int?
  public let text: String
  public let files: Int
  public let fileNames: [String]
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
    startedAt = value["startedAt"].int
    let input = value["input"]
    text = MessageQueue.written(input["text"].string ?? "")
    paths = input["computerFiles"].array.compactMap(\.string)
    files = input["attachments"].array.count + paths.count
    fileNames =
      paths.map { TimelineAttachment.name(of: $0) }
      + input["attachments"].array.map { $0["originalName"].string ?? "Attachment" }
    origin = value["origin"].string
    queued = value["intent"].string == "queue"
    settingsKept = value["settingsKept"].string
  }
  /// It failed or was lost before it ran: no transcript has it, so its words are only here
  /// (`MessageRecord::settled` in crates/protocol/src/messages.rs).
  public var endedUnrun: Bool {
    [.failed, .interrupted].contains(state) && startedAt == nil && !(text.isEmpty && files == 0)
  }
  /// An Intern, its worker thread or a computer sent it by itself. Nobody wrote it, so it is no
  /// queue row, and nobody is asked about it when it ends. Any other origin is shown, also one
  /// this app doesn't know and none at all.
  public var isInternal: Bool {
    ["report", "own-thread", "self-started"].contains(origin)
  }
  /// It carries files and no words of the person's.
  private var wordless: Bool {
    files > 0 && ["", "Please review the attached files."].contains(text)
  }
  private var names: String { fileNames.joined(separator: ", ") }
  /// What a person sees of its words: nothing of an internal one, whose text is for the agent.
  public var shownWords: String? { isInternal ? nil : wordless ? names : text }
  /// On its way, as its chat shows it until the transcript has it.
  public func sendingMessage(in sessionID: String) -> ChatMessage? {
    guard let words = shownWords, !words.isEmpty else { return nil }
    return ChatMessage(
      id: messageID + ":t0", sessionId: sessionID, role: "user",
      content: .object([
        "_tag": .string("text"), "id": .string("t0"), "text": .string(words),
        "_entryId": .string(messageID), "_sending": .bool(true),
        "_files": .string(wordless ? "" : names),
      ]),
      createdAt: acceptedAt.formatted(.iso8601))
  }
  /// One that never ran, as its chat shows it: what was written, and why it ended.
  func endedMessage(in sessionID: String) -> ChatMessage {
    ChatMessage(
      id: messageID + ":t0", sessionId: sessionID, role: "user",
      content: .object([
        "_tag": .string("text"), "id": .string("t0"), "text": .string(wordless ? names : text),
        "_entryId": .string(messageID),
        "_createdAt": .number((acceptedAt.timeIntervalSince1970 * 1000).rounded()),
        "_ended": .object([
          "files": .string(wordless ? "" : names), "reason": .string(endText),
          "reference": .string(MessageCodes.reference(outcomeCode, of: messageID)),
          "retry": .bool(canRetry), "dismiss": .bool(noticeOpen),
        ]),
      ]),
      createdAt: acceptedAt.formatted(.iso8601))
  }
  /// It waits in the queue: a queue row.
  public var inQueue: Bool { state == .held && queued }
  /// It goes on only once a person does something, so nothing is at work on it.
  public var waitsForPerson: Bool {
    guard state == .held, let heldReason else { return false }
    return !MessageCodes.waiting.contains(heldReason)
  }
  /// Held for anything but what passes by itself, so a reason this app has never heard of is
  /// never hidden. A pause and another device's edit are the queue's own matters.
  public var needsPerson: Bool {
    waitsForPerson && !["paused-by-person", "being-edited"].contains(heldReason)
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
    case "stopped": "Message stopped\nIt was stopped before the agent read it. Retry to send it again."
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
    if case .object = value["settings"] {
      // Listed apart, for apps that don't know it; here it is one of the settings.
      settings =
        value["account"].string.map { value["settings"].settingAccount(to: $0) }
        ?? value["settings"]
    } else {
      settings = nil
    }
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
  /// The messages the server placed in the queue, but for internal ones.
  public var queue: MessageQueue {
    var queue = MessageQueue()
    queue.rows = records.filter { $0.inQueue && !$0.isInternal }
      .sorted { ($0.position ?? .max, $0.acceptedAt) < ($1.position ?? .max, $1.acceptedAt) }
      .map(MessageQueue.Row.init)
    queue.paused = paused
    return queue
  }
  /// Messages about to run or running that a person can see on their way.
  public var onTheirWay: [MessageRecord] { records.filter { $0.onItsWay && $0.shownWords != nil } }
  /// A message about to run waits for a person, so nothing is at work after it.
  public var waitsForPerson: Bool { records.contains { $0.onItsWay && $0.waitsForPerson } }
  /// Messages placed to run that only a person can get going again.
  public var held: [MessageRecord] { records.filter { $0.needsPerson && !$0.queued } }
  /// Every message that ended without anybody having dealt with it, oldest first.
  public var notices: [MessageRecord] {
    Self.inOrder(records.filter { $0.noticeOpen && !$0.isInternal })
  }
  private static func inOrder(_ records: [MessageRecord]) -> [MessageRecord] {
    records.enumerated().sorted {
      ($0.element.acceptedAt, $0.offset) < ($1.element.acceptedAt, $1.offset)
    }.map(\.element)
  }
  /// The chat as it shows: `messages`, which its transcript has, with every message that never
  /// ran where it was sent. `after` are those sent since the last turn began, and `sending`,
  /// which are on their way, in the order the server took them.
  public func placed(
    in messages: [ChatMessage], sending: [ChatMessage] = [], sessionID: String,
    except shown: (MessageRecord) -> Bool = { _ in false }
  ) -> (messages: [ChatMessage], after: [ChatMessage]) {
    let ended = Self.inOrder(records.filter { $0.endedUnrun && !$0.isInternal })
    guard !ended.isEmpty else { return (messages, sending) }
    let rows = Set(messages.flatMap { [$0.id, $0.content["_entryId"].string ?? ""] })
    let placed = ChatTimeline.placing(
      ended.filter { !rows.contains($0.messageID) && !shown($0) }
        .map { $0.endedMessage(in: sessionID) }, in: messages)
    let order = Dictionary(
      uniqueKeysWithValues: Self.inOrder(records).enumerated().map { ($1.messageID, $0) })
    func place(_ message: ChatMessage) -> Int {
      order[message.content["_entryId"].string ?? ""] ?? .max
    }
    return (placed.messages, (placed.after + sending).sorted { place($0) < place($1) })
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
  /// Whether a records read failed because the chat was deleted or is no longer shared. Only
  /// that: a computer that moves is refused under the same reason.
  public static func chatIsGone(_ error: any Error) -> Bool {
    guard let error = error as? ClientError else { return false }
    return error.status == 404 && error.reason == "conversation-unavailable"
  }
  /// What a chat can run, whether or not its computer is awake; asking doesn't wake it.
  public func models(workspaceID: String) async throws -> (
    agents: [ModelProvider], logins: [AgentLogin]
  ) {
    let answer = try await request(
      "/v1/cloud/workspaces/\(CloudMessages.segment(workspaceID))/model-catalog")
    let models = try answer.decode(CloudChatModels.self)
    return (ModelProvider.cloud(models.listed), models.logins)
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
