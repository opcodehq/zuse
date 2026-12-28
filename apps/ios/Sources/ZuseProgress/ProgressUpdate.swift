import Foundation

/// What a running chat is doing, as the server says it (`zuse_protocol::phone_progress`).
public enum ProgressState: String, Codable, Sendable {
  case waiting, failed, working, done
  public var live: Bool { self == .waiting || self == .working }
  /// The same words as Zuse's notifications.
  public var text: String {
    switch self {
    case .waiting: "Waiting on your input"
    case .failed: "Run failed"
    case .working: "Working"
    case .done: "Run finished"
    }
  }
}

public struct ProgressChat: Codable, Hashable, Identifiable, Sendable {
  public let id: String
  public let state: ProgressState
  /// Milliseconds since 1970.
  public let since: Int64
  /// Plain for a cloud chat.
  public let title: String?
  /// For a chat on your own computer, closed with this phone's `ProgressKey`.
  public let sealed: String?

  public init(
    id: String, state: ProgressState, since: Date, title: String? = nil, sealed: String? = nil
  ) {
    self.id = id
    self.state = state
    self.since = since.milliseconds
    self.title = title
    self.sealed = sealed
  }
  public var began: Date { Date(milliseconds: since) }
  /// Opens the chat in Zuse.
  public var link: URL { ChatLink.url(chat: id) }
}

/// The chats a phone shows: the first few, those that need you first, and how many there are.
public struct ProgressPicture: Codable, Hashable, Sendable {
  public var chats: [ProgressChat]
  public var working: Int
  public var waiting: Int

  public init(chats: [ProgressChat], working: Int, waiting: Int) {
    self.chats = chats
    self.working = working
    self.waiting = waiting
  }
  public static let none = ProgressPicture(chats: [], working: 0, waiting: 0)
  /// Made up, for the widget gallery and Settings.
  public static func sample(at now: Date, names: Bool = true) -> ProgressPicture {
    func chat(_ title: String, _ state: ProgressState, _ minutes: Double) -> ProgressChat {
      ProgressChat(
        id: title, state: state, since: now.addingTimeInterval(-minutes * 60),
        title: names ? title : nil)
    }
    return ProgressPicture(
      chats: [
        chat("Move the settings page", .waiting, 1), chat("Fix the login test", .working, 4),
        chat("Update the release notes", .working, 12),
      ], working: 2, waiting: 1)
  }

  public var live: Bool { working + waiting > 0 }
  /// Running chats that have no row of their own.
  public var more: Int { max(0, working + waiting - chats.count(where: \.state.live)) }
  /// "1 needs you, 2 working"
  public var summary: String {
    switch (waiting, working) {
    case (0, 0): chats.first?.state.text ?? "Nothing running"
    case (0, 1): "1 chat working"
    case (0, _): "\(working) chats working"
    case (1, 0): "1 chat needs you"
    case (_, 0): "\(waiting) chats need you"
    case (1, _): "1 needs you, \(working) working"
    default: "\(waiting) need you, \(working) working"
    }
  }
}

/// A picture and when it was true.
public struct ProgressUpdate: Codable, Equatable, Sendable {
  /// Without news for this long, a phone no longer says work is running now. The server repeats
  /// itself sooner.
  public static let stale: TimeInterval = 10 * 60
  /// Results leave after this long.
  public static let result: TimeInterval = 10 * 60
  /// Older than this, nothing in it is worth showing.
  static let forgotten: TimeInterval = 60 * 60

  public let picture: ProgressPicture
  let at: Int64

  public init(picture: ProgressPicture, at: Date) {
    self.picture = picture
    self.at = at.milliseconds
  }
  public var date: Date { Date(milliseconds: at) }

  public var withoutNames: ProgressUpdate {
    var picture = picture
    picture.chats = picture.chats.map { ProgressChat(id: $0.id, state: $0.state, since: $0.began) }
    return ProgressUpdate(picture: picture, at: date)
  }

  public enum Shown: Equatable, Sendable {
    case nothing
    /// `asOf` is set once the news is too old to call anything running now.
    case chats(ProgressPicture, asOf: Date?)
    /// Work was running when Zuse last heard of it, too long ago to say more.
    case outdated
  }

  public func shown(at now: Date) -> Shown {
    let age = now.timeIntervalSince(date)
    if picture.live, age >= Self.forgotten { return .outdated }
    var picture = picture
    picture.chats.removeAll {
      !$0.state.live && now.timeIntervalSince($0.began) >= Self.result
    }
    if picture.live { return .chats(picture, asOf: age >= Self.stale ? date : nil) }
    return picture.chats.isEmpty ? .nothing : .chats(picture, asOf: nil)
  }

  /// When what is shown changes without another update.
  public var changes: [Date] {
    let results = picture.chats.filter { !$0.state.live }.map {
      $0.began.addingTimeInterval(Self.result)
    }
    let ages = picture.live ? [Self.stale, Self.forgotten].map(date.addingTimeInterval) : []
    return Array(Set(results + ages)).filter { $0 > date }.sorted()
  }
}

/// `zuse://chat/<id>` opens a chat from the lock screen or a widget.
public enum ChatLink {
  public static func url(chat id: String) -> URL {
    var link = URLComponents()
    link.scheme = "zuse"
    link.host = "chat"
    link.path = "/" + id
    return link.url!
  }
  public static func chat(in url: URL) -> String? {
    guard url.scheme == "zuse", url.host() == "chat" else { return nil }
    let id = url.path(percentEncoded: false).dropFirst()
    return id.isEmpty ? nil : String(id)
  }
}

extension Date {
  init(milliseconds: Int64) { self.init(timeIntervalSince1970: Double(milliseconds) / 1000) }
  var milliseconds: Int64 { Int64((timeIntervalSince1970 * 1000).rounded()) }
}
