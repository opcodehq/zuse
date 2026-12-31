import Foundation

// The lead: the one Intern per computer that answers the owner's own chats when they stop.
// Mirrored from `crates/protocol/src/lead.rs`.

public enum LeadMode: String, Codable, Sendable, Hashable, CaseIterable {
  case ask, auto, off
  public var label: String {
    switch self {
    case .ask: return "Ask first"
    case .auto: return "Auto"
    case .off: return "Off"
    }
  }
  public var note: String {
    switch self {
    case .ask: return "You send every reply"
    case .auto: return "Asks only when unsure"
    case .off: return "Leaves your chats alone"
    }
  }
}

/// A picture a chat's agent made. `reply` picks this one, when the pictures are versions to
/// choose from.
public struct LeadImage: Codable, Sendable, Hashable, Identifiable {
  public var name: String
  public var path: String
  public var reply: String?
  public var id: String { path }
  public init(name: String, path: String, reply: String? = nil) {
    self.name = name
    self.path = path
    self.reply = reply
  }
}

/// A stopped chat, what it needs, and what the lead would answer.
public struct LeadCase: Codable, Sendable, Hashable, Identifiable {
  public var id: String
  public var chatId: String
  public var title: String
  public var ask: String
  public var images: [LeadImage]
  public var reply: String
  /// Unix milliseconds.
  public var stoppedAt: Int64
  public init(
    id: String, chatId: String, title: String, ask: String, images: [LeadImage] = [],
    reply: String, stoppedAt: Int64
  ) {
    self.id = id
    self.chatId = chatId
    self.title = title
    self.ask = ask
    self.images = images
    self.reply = reply
    self.stoppedAt = stoppedAt
  }
  private enum Keys: String, CodingKey { case id, chatId, title, ask, images, reply, stoppedAt }
  public init(from decoder: Decoder) throws {
    let c = try decoder.container(keyedBy: Keys.self)
    id = try c.decode(String.self, forKey: .id)
    chatId = try c.decode(String.self, forKey: .chatId)
    title = try c.decode(String.self, forKey: .title)
    ask = try c.decode(String.self, forKey: .ask)
    images = try c.decodeIfPresent([LeadImage].self, forKey: .images) ?? []
    reply = try c.decode(String.self, forKey: .reply)
    stoppedAt = try c.decode(Int64.self, forKey: .stoppedAt)
  }
  /// What the card suggests with this picture on top.
  public func suggestion(_ image: Int) -> String {
    images.indices.contains(image) ? images[image].reply ?? reply : reply
  }
}

public struct Lead: Codable, Sendable, Hashable {
  /// Advertised in `EngineInfo.capabilities` by computers that can run one.
  public static let capability = "lead-v1"
  /// The Intern every client means by the lead. The engine makes it the first time its mode is
  /// set.
  public static let internID = "lead"
  public static let avatar = InternAvatar(mascot: "hex", color: "violet")

  public var mode: LeadMode
  /// Longest waiting first, so nothing sinks to the bottom.
  public var cases: [LeadCase]
  public init(mode: LeadMode, cases: [LeadCase] = []) {
    self.mode = mode
    self.cases = cases.sorted { $0.stoppedAt < $1.stoppedAt }
  }
  private enum Keys: String, CodingKey { case mode, cases }
  public init(from decoder: Decoder) throws {
    let c = try decoder.container(keyedBy: Keys.self)
    self.init(
      mode: try c.decode(LeadMode.self, forKey: .mode),
      cases: try c.decodeIfPresent([LeadCase].self, forKey: .cases) ?? [])
  }

  /// What the lead was told about shows as cards, so the message that told it draws nothing. Its
  /// answers in other chats carry no source, and show.
  static func isNotice(_ source: JSONValue) -> Bool {
    guard ["intern", "zapper", "zot"].contains(source["_tag"].string ?? ""), !source["typed"].bool
    else { return false }
    let sender = source["sender"]
    return ["internId", "zapperId", "zotId"].contains { sender[$0].string == internID }
  }

  /// Whether the lead or its owner has said anything yet. Until then its chat is only cards.
  public static func talked(_ messages: [ChatMessage]) -> Bool {
    messages.contains { message in
      if ChatTimeline.startsTurn(message) { return !ChatTimeline.isUnwritten(message) }
      guard message.kind == "text" || message.kind == "assistant" else { return false }
      return !message.text.allSatisfy(\.isWhitespace)
    }
  }
}

/// What the owner tells the lead. Internally tagged by `kind`.
public enum LeadCommand: Sendable, Hashable {
  case setMode(LeadMode)
  case send(caseID: String, text: String)
  case skip(caseID: String)
  public var json: JSONValue {
    switch self {
    case .setMode(let mode):
      return .object(["kind": .string("setMode"), "mode": .string(mode.rawValue)])
    case .send(let id, let text):
      return .object(["kind": .string("send"), "caseId": .string(id), "text": .string(text)])
    case .skip(let id): return .object(["kind": .string("skip"), "caseId": .string(id)])
    }
  }
}
