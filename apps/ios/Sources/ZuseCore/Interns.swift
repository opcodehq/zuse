import Foundation

/// Intern contracts mirrored from `crates/protocol/src/interns.rs`. Field names match the
/// Rust serde output (camelCase); optionals Rust omits are omitted here too.
public enum InternProtocol {
  /// Advertised in `ControlInfo.capabilities` when the engine hosts Interns.
  public static let capability = "interns.v1"
  /// Every name an engine may advertise Interns under: engines from before Zappers were
  /// renamed Interns only advertise `zappers.v1`.
  public static let capabilities = [capability, Legacy.capability]
  /// Coordinator chats are `intern-<intern>-<n>`; `zapper-` and `zot-` ids predate the renames.
  public static let coordinatorPrefixes = ["intern-", "zapper-", "zot-"]
  /// Delegated threads are `intern-worker-<commandId>`; `zapper-worker-` and `zot-worker-`
  /// predate the renames.
  public static let workerPrefixes = ["intern-worker-", "zapper-worker-", "zot-worker-"]

  /// Names from before Zappers were renamed Interns. This app can reach an engine that
  /// predates the rename, and every engine accepts the old names, so calls and request
  /// fields go out under them. Mirrors `zuse_protocol::interns::legacy`.
  /// Legacy, remove after one release.
  public enum Legacy {
    public static let capability = "zappers.v1"
    public static let idField = "zapperId"
    public static let watch = "WatchZappers"
    public static let command = "ZapperCommand"
    public static let files = "ZapperFiles"
    public static let events = "ZapperEvents"
    public static let ackEvents = "AckZapperEvents"
    /// Issue owner tag for the Intern itself.
    public static let ownerType = "zapper"
  }
}

public enum InternStatus: String, Codable, Sendable, CaseIterable {
  case active, paused, stopped, archived
}

public struct InternRepository: Codable, Sendable, Hashable {
  public var deviceId: String
  public var spaceId: String
  public init(deviceId: String, spaceId: String) {
    self.deviceId = deviceId
    self.spaceId = spaceId
  }
}

public struct InternModel: Codable, Sendable, Hashable {
  public var harness: String
  public var model: String?
  public init(harness: String, model: String? = nil) {
    self.harness = harness
    self.model = model
  }
}

public struct InternAvatar: Codable, Sendable, Hashable {
  public var mascot: String
  public var color: String
  public init(mascot: String, color: String) {
    self.mascot = mascot
    self.color = color
  }
}

public struct InternConfig: Codable, Sendable, Hashable {
  public var name: String
  public var purpose: String
  public var homeDeviceId: String
  public var repositories: [InternRepository]
  public var coordinatorModel: InternModel
  public var workerDeviceId: String
  public var maxConcurrentWorkers: Int
  public var maxFollowups: Int
  public var avatar: InternAvatar?
  /// A small square `data:` URL picture shown instead of the mascot.
  public var avatarImage: String?
  public init(
    name: String, purpose: String, homeDeviceId: String, repositories: [InternRepository],
    coordinatorModel: InternModel, workerDeviceId: String, maxConcurrentWorkers: Int,
    maxFollowups: Int, avatar: InternAvatar? = nil, avatarImage: String? = nil
  ) {
    self.name = name
    self.purpose = purpose
    self.homeDeviceId = homeDeviceId
    self.repositories = repositories
    self.coordinatorModel = coordinatorModel
    self.workerDeviceId = workerDeviceId
    self.maxConcurrentWorkers = maxConcurrentWorkers
    self.maxFollowups = maxFollowups
    self.avatar = avatar
    self.avatarImage = avatarImage
  }
}

public struct InternWorker: Codable, Sendable, Hashable, Identifiable {
  public var chatId: String
  public var deviceId: String
  public var spaceId: String
  public var objective: String
  public var followups: Int
  /// One-based place in the start queue; absent once the thread started.
  public var queuePosition: Int?
  public var id: String { chatId }
  public var queued: Bool { queuePosition != nil }
  public init(
    chatId: String, deviceId: String, spaceId: String, objective: String, followups: Int = 0,
    queuePosition: Int? = nil
  ) {
    self.chatId = chatId
    self.deviceId = deviceId
    self.spaceId = spaceId
    self.objective = objective
    self.followups = followups
    self.queuePosition = queuePosition
  }
}

public struct InternDecision: Codable, Sendable, Hashable, Identifiable {
  public var id: String
  public var workerChatId: String?
  public var question: String
  public var answer: String?
  public init(id: String, workerChatId: String? = nil, question: String, answer: String? = nil) {
    self.id = id
    self.workerChatId = workerChatId
    self.question = question
    self.answer = answer
  }
}

/// Unknown values decode as the Rust default, so a newer engine cannot blank the list.
public enum InternIssueStatus: String, Codable, Sendable, CaseIterable {
  case backlog, todo, inProgress, needsYou, blocked, inReview, done, canceled
  /// Board order: what needs the user first, then live work, then queued, then finished.
  public static let board: [InternIssueStatus] = [
    .needsYou, .inProgress, .inReview, .blocked, .todo, .backlog, .done, .canceled,
  ]
  public var label: String {
    switch self {
    case .backlog: return "Backlog"
    case .todo: return "Todo"
    case .inProgress: return "In progress"
    case .needsYou: return "Needs you"
    case .blocked: return "Blocked"
    case .inReview: return "In review"
    case .done: return "Done"
    case .canceled: return "Canceled"
    }
  }
  public var terminal: Bool { self == .done || self == .canceled }
  public init(from decoder: Decoder) throws {
    self = Self(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .backlog
  }
}

public enum InternIssuePriority: String, Codable, Sendable, CaseIterable {
  case urgent, high, normal, low
  public var label: String {
    switch self {
    case .urgent: return "Urgent"
    case .high: return "High"
    case .normal: return "Normal"
    case .low: return "Low"
    }
  }
  public init(from decoder: Decoder) throws {
    self = Self(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .normal
  }
}

/// Internally tagged: `{"type":"intern"}`, `{"type":"user"}`, `{"type":"thread","chatId":…}`.
public enum InternIssueOwner: Codable, Sendable, Hashable {
  case intern
  case user
  case thread(chatId: String)
  private enum Keys: String, CodingKey { case type, chatId }
  public init(from decoder: Decoder) throws {
    let container = try decoder.container(keyedBy: Keys.self)
    switch try container.decode(String.self, forKey: .type) {
    case "intern", InternProtocol.Legacy.ownerType: self = .intern
    case "user": self = .user
    case "thread": self = .thread(chatId: try container.decode(String.self, forKey: .chatId))
    case let other:
      throw DecodingError.dataCorruptedError(
        forKey: .type, in: container, debugDescription: "Unknown issue owner \(other)")
    }
  }
  public func encode(to encoder: Encoder) throws {
    var container = encoder.container(keyedBy: Keys.self)
    switch self {
    // Engines from before the rename only read the old tag; newer ones read both.
    case .intern: try container.encode(InternProtocol.Legacy.ownerType, forKey: .type)
    case .user: try container.encode("user", forKey: .type)
    case .thread(let chatId):
      try container.encode("thread", forKey: .type)
      try container.encode(chatId, forKey: .chatId)
    }
  }
  public var label: String {
    switch self {
    case .intern: return "Intern"
    case .user: return "You"
    case .thread: return "Thread"
    }
  }
}

public enum InternIssueOutcome: String, Codable, Sendable {
  case merged, dropped
}

public struct InternIssueDetails: Codable, Sendable, Hashable {
  public var title: String
  public var description: String
  public var status: InternIssueStatus
  public var priority: InternIssuePriority
  public var assigned: Bool
  /// ISO calendar date (`YYYY-MM-DD`).
  public var dueDate: String?
  public var labels: [String]
  public var relations: [String]
  public var owner: InternIssueOwner?
  public var doneCriteria: String
  public var outOfScope: String
  public var parent: String?
  public init(
    title: String, description: String = "", status: InternIssueStatus = .backlog,
    priority: InternIssuePriority = .normal, assigned: Bool = false, dueDate: String? = nil,
    labels: [String] = [], relations: [String] = [], owner: InternIssueOwner? = nil,
    doneCriteria: String = "", outOfScope: String = "", parent: String? = nil
  ) {
    self.title = title
    self.description = description
    self.status = status
    self.priority = priority
    self.assigned = assigned
    self.dueDate = dueDate
    self.labels = labels
    self.relations = relations
    self.owner = owner
    self.doneCriteria = doneCriteria
    self.outOfScope = outOfScope
    self.parent = parent
  }
  private enum Keys: String, CodingKey {
    case title, description, status, priority, assigned, dueDate, labels, relations, owner
    case doneCriteria, outOfScope, parent
  }
  public init(from decoder: Decoder) throws {
    let c = try decoder.container(keyedBy: Keys.self)
    title = try c.decode(String.self, forKey: .title)
    description = try c.decode(String.self, forKey: .description)
    status = try c.decodeIfPresent(InternIssueStatus.self, forKey: .status) ?? .backlog
    priority = try c.decodeIfPresent(InternIssuePriority.self, forKey: .priority) ?? .normal
    assigned = try c.decodeIfPresent(Bool.self, forKey: .assigned) ?? false
    dueDate = try c.decodeIfPresent(String.self, forKey: .dueDate)
    labels = try c.decodeIfPresent([String].self, forKey: .labels) ?? []
    relations = try c.decodeIfPresent([String].self, forKey: .relations) ?? []
    owner = try c.decodeIfPresent(InternIssueOwner.self, forKey: .owner)
    doneCriteria = try c.decodeIfPresent(String.self, forKey: .doneCriteria) ?? ""
    outOfScope = try c.decodeIfPresent(String.self, forKey: .outOfScope) ?? ""
    parent = try c.decodeIfPresent(String.self, forKey: .parent)
  }
  /// The owner, reading issues saved before owners existed (`assigned` meant the Intern).
  public var currentOwner: InternIssueOwner? { owner ?? (assigned ? .intern : nil) }
}

public struct InternIssuePullRequest: Codable, Sendable, Hashable {
  public var url: String
  public var title: String
  public init(url: String, title: String) {
    self.url = url
    self.title = title
  }
}

public struct InternIssueActivity: Codable, Sendable, Hashable, Identifiable {
  public var actor: String?
  public var id: String
  /// Unix milliseconds.
  public var createdAt: Int64
  public var kind: String
  public var text: String
  public var replyTo: String?
  public init(
    id: String, actor: String? = nil, createdAt: Int64, kind: String, text: String,
    replyTo: String? = nil
  ) {
    self.id = id
    self.actor = actor
    self.createdAt = createdAt
    self.kind = kind
    self.text = text
    self.replyTo = replyTo
  }
}

public struct InternIssue: Codable, Sendable, Hashable, Identifiable {
  public var id: String
  public var number: Int
  public var details: InternIssueDetails
  /// Unix milliseconds.
  public var createdAt: Int64
  public var updatedAt: Int64
  public var threads: [String]
  public var pullRequests: [InternIssuePullRequest]
  public var activity: [InternIssueActivity]
  public var code: String { "ZAP-\(number)" }
  public init(
    id: String, number: Int, details: InternIssueDetails, createdAt: Int64, updatedAt: Int64,
    threads: [String] = [], pullRequests: [InternIssuePullRequest] = [],
    activity: [InternIssueActivity] = []
  ) {
    self.id = id
    self.number = number
    self.details = details
    self.createdAt = createdAt
    self.updatedAt = updatedAt
    self.threads = threads
    self.pullRequests = pullRequests
    self.activity = activity
  }
}

public struct Intern: Codable, Sendable, Hashable, Identifiable {
  public var id: String
  public var revision: Int
  public var activityRevision: Int
  public var config: InternConfig
  public var status: InternStatus
  public var coordinatorChatId: String
  public var previousCoordinatorChats: [String]
  public var workers: [InternWorker]
  public var decisions: [InternDecision]
  public var issues: [InternIssue]
  /// Set on the one Intern that answers the owner's own chats.
  public var lead: Lead?
  public init(
    id: String, revision: Int, activityRevision: Int = 0, config: InternConfig,
    status: InternStatus, coordinatorChatId: String, previousCoordinatorChats: [String] = [],
    workers: [InternWorker] = [], decisions: [InternDecision] = [], issues: [InternIssue] = [],
    lead: Lead? = nil
  ) {
    self.id = id
    self.revision = revision
    self.activityRevision = activityRevision
    self.config = config
    self.status = status
    self.coordinatorChatId = coordinatorChatId
    self.previousCoordinatorChats = previousCoordinatorChats
    self.workers = workers
    self.decisions = decisions
    self.issues = issues
    self.lead = lead
  }
  /// A new Intern speaks first: until its hello is on its way its empty chat shows it at work,
  /// as on the desktop, and doesn't ask for a message. A conversation started fresh waits for
  /// its owner.
  public var speaksFirst: Bool {
    lead == nil && status == .active && previousCoordinatorChats.isEmpty
  }
  private enum Keys: String, CodingKey {
    case id, revision, activityRevision, config, status, coordinatorChatId
    case previousCoordinatorChats, workers, decisions, issues, lead
  }
  public init(from decoder: Decoder) throws {
    let c = try decoder.container(keyedBy: Keys.self)
    id = try c.decode(String.self, forKey: .id)
    revision = try c.decode(Int.self, forKey: .revision)
    activityRevision = try c.decodeIfPresent(Int.self, forKey: .activityRevision) ?? 0
    config = try c.decode(InternConfig.self, forKey: .config)
    status = try c.decode(InternStatus.self, forKey: .status)
    coordinatorChatId = try c.decode(String.self, forKey: .coordinatorChatId)
    previousCoordinatorChats = try c.decode([String].self, forKey: .previousCoordinatorChats)
    workers = try c.decode([InternWorker].self, forKey: .workers)
    decisions = try c.decode([InternDecision].self, forKey: .decisions)
    issues = try c.decodeIfPresent([InternIssue].self, forKey: .issues) ?? []
    lead = try c.decodeIfPresent(Lead.self, forKey: .lead)
  }

  /// Decodes a `WatchInterns` snapshot. An Intern this client cannot read is skipped instead
  /// of hiding every other one.
  public static func snapshot(_ value: JSONValue) -> [Intern] {
    value.array.compactMap { try? $0.decode(Intern.self) }
  }
}

public struct InternFile: Codable, Sendable, Hashable, Identifiable {
  public var path: String
  public var version: Int
  public var content: String
  public var id: String { path + "@" + String(version) }
  public init(path: String, version: Int, content: String) {
    self.path = path
    self.version = version
    self.content = content
  }
}

public struct InternEvent: Codable, Sendable, Hashable, Identifiable {
  public var id: String
  public var internId: String
  public var workerChatId: String
  /// `settled`, `needsInput`, `failed`, `interrupted`, `deliveryPending`, …
  public var kind: String
  public var summary: String
  public var acknowledged: Bool
  public init(
    id: String, internId: String, workerChatId: String, kind: String, summary: String,
    acknowledged: Bool
  ) {
    self.id = id
    self.internId = internId
    self.workerChatId = workerChatId
    self.kind = kind
    self.summary = summary
    self.acknowledged = acknowledged
  }
  private enum Keys: String, CodingKey {
    case id, internId, zapperId, zotId, workerChatId, kind, summary, acknowledged
  }
  public init(from decoder: Decoder) throws {
    let c = try decoder.container(keyedBy: Keys.self)
    id = try c.decode(String.self, forKey: .id)
    // Engines answer the old method names with `zapperId`; older ones send `zotId`.
    internId =
      try c.decodeIfPresent(String.self, forKey: .internId)
      ?? c.decodeIfPresent(String.self, forKey: .zapperId)
      ?? c.decode(String.self, forKey: .zotId)
    workerChatId = try c.decode(String.self, forKey: .workerChatId)
    kind = try c.decode(String.self, forKey: .kind)
    summary = try c.decode(String.self, forKey: .summary)
    acknowledged = try c.decode(Bool.self, forKey: .acknowledged)
  }
  public func encode(to encoder: Encoder) throws {
    var c = encoder.container(keyedBy: Keys.self)
    try c.encode(id, forKey: .id)
    try c.encode(internId, forKey: .internId)
    try c.encode(workerChatId, forKey: .workerChatId)
    try c.encode(kind, forKey: .kind)
    try c.encode(summary, forKey: .summary)
    try c.encode(acknowledged, forKey: .acknowledged)
  }
}

/// `InternAction`: internally tagged by `type`, fields camelCase, no content wrapper.
public enum InternAction: Sendable, Hashable {
  case create(config: InternConfig)
  case configure(config: InternConfig)
  case setStatus(InternStatus)
  case adoptWorker(InternWorker)
  case delegate(issueId: String?, worker: InternWorker, model: InternModel, base: String)
  case messageWorker(chatId: String, text: String, automatic: Bool)
  case stopWorker(chatId: String)
  case archiveWorker(chatId: String)
  case releaseWorker(chatId: String)
  case decide(InternDecision)
  case writeFile(path: String, content: String, expectedVersion: Int)
  case restoreFile(path: String, version: Int, expectedVersion: Int)
  case createIssue(issueId: String, details: InternIssueDetails)
  case editIssue(issueId: String, details: InternIssueDetails)
  case linkIssueThread(issueId: String, chatId: String)
  case unlinkIssueThread(issueId: String, chatId: String)
  case linkIssuePullRequest(issueId: String, url: String, title: String)
  case unlinkIssuePullRequest(issueId: String, url: String)
  case commentIssue(issueId: String, text: String, replyTo: String?)
  case askUser(issueId: String, question: String, recommendation: String?)
  case closeIssue(issueId: String, outcome: InternIssueOutcome, note: String)
  case freshConversation
  case lead(LeadCommand)
  case delete

  /// The wire `type`.
  public var type: String {
    switch self {
    case .create: return "create"
    case .configure: return "configure"
    case .setStatus: return "setStatus"
    case .adoptWorker: return "adoptWorker"
    case .delegate: return "delegate"
    case .messageWorker: return "messageWorker"
    case .stopWorker: return "stopWorker"
    case .archiveWorker: return "archiveWorker"
    case .releaseWorker: return "releaseWorker"
    case .decide: return "decide"
    case .writeFile: return "writeFile"
    case .restoreFile: return "restoreFile"
    case .createIssue: return "createIssue"
    case .editIssue: return "editIssue"
    case .linkIssueThread: return "linkIssueThread"
    case .unlinkIssueThread: return "unlinkIssueThread"
    case .linkIssuePullRequest: return "linkIssuePullRequest"
    case .unlinkIssuePullRequest: return "unlinkIssuePullRequest"
    case .commentIssue: return "commentIssue"
    case .askUser: return "askUser"
    case .closeIssue: return "closeIssue"
    case .freshConversation: return "freshConversation"
    case .lead: return "lead"
    case .delete: return "delete"
    }
  }

  public func json() throws -> JSONValue {
    var fields: [String: JSONValue] = [:]
    switch self {
    case .create(let config), .configure(let config): fields["config"] = try .encoding(config)
    case .setStatus(let status): fields["status"] = .string(status.rawValue)
    case .adoptWorker(let worker): fields["worker"] = try .encoding(worker)
    case .delegate(let issueId, let worker, let model, let base):
      if let issueId { fields["issueId"] = .string(issueId) }
      fields["worker"] = try .encoding(worker)
      fields["model"] = try .encoding(model)
      fields["base"] = .string(base)
    case .messageWorker(let chatId, let text, let automatic):
      fields = ["chatId": .string(chatId), "text": .string(text), "automatic": .bool(automatic)]
    case .stopWorker(let chatId), .archiveWorker(let chatId), .releaseWorker(let chatId):
      fields["chatId"] = .string(chatId)
    case .decide(let decision): fields["decision"] = try .encoding(decision)
    case .writeFile(let path, let content, let expected):
      fields = [
        "path": .string(path), "content": .string(content),
        "expectedVersion": .number(Double(expected)),
      ]
    case .restoreFile(let path, let version, let expected):
      fields = [
        "path": .string(path), "version": .number(Double(version)),
        "expectedVersion": .number(Double(expected)),
      ]
    case .createIssue(let issueId, let details), .editIssue(let issueId, let details):
      fields = ["issueId": .string(issueId), "details": try .encoding(details)]
    case .linkIssueThread(let issueId, let chatId), .unlinkIssueThread(let issueId, let chatId):
      fields = ["issueId": .string(issueId), "chatId": .string(chatId)]
    case .linkIssuePullRequest(let issueId, let url, let title):
      fields = ["issueId": .string(issueId), "url": .string(url), "title": .string(title)]
    case .unlinkIssuePullRequest(let issueId, let url):
      fields = ["issueId": .string(issueId), "url": .string(url)]
    case .commentIssue(let issueId, let text, let replyTo):
      fields = ["issueId": .string(issueId), "text": .string(text)]
      if let replyTo { fields["replyTo"] = .string(replyTo) }
    case .askUser(let issueId, let question, let recommendation):
      fields = ["issueId": .string(issueId), "question": .string(question)]
      if let recommendation { fields["recommendation"] = .string(recommendation) }
    case .closeIssue(let issueId, let outcome, let note):
      fields = [
        "issueId": .string(issueId), "outcome": .string(outcome.rawValue), "note": .string(note),
      ]
    case .lead(let command): fields["lead"] = command.json
    case .freshConversation, .delete: break
    }
    fields["type"] = .string(type)
    return .object(fields)
  }
}

extension JSONValue {
  static func encoding<T: Encodable>(_ value: T) throws -> JSONValue {
    try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(value))
  }
}
