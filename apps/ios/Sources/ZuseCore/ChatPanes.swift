import Foundation

/// What an opened pane beside a chat shows.
public enum ChatPaneKind: String, Codable, Sendable, CaseIterable {
  /// A further session of the chat, by its ID.
  case session
  /// An Intern's worker threads.
  case threads
  /// Pull requests linked from an Intern's issues.
  case pullRequests
  /// An Intern's issues.
  case issues
  /// One live shell on the chat's computer, in the chat's folder.
  case terminal
  /// The chat checkout's file tree.
  case files
  /// An Intern's Drive documents.
  case docs
  /// An Intern's overview page.
  case overview
  /// The chat checkout's uncommitted changes.
  case changes
  /// One pull request, by URL.
  case pullRequest
  /// One file from the checkout, read-only, by path.
  case file
  /// One Drive document, by path.
  case document
  /// A host file or message attachment, previewed beside the conversation.
  case filePreview

  /// Lists and whole-chat views open once; asking again focuses the open one. Terminals are
  /// always new, and one-item panes are unique per target.
  public var isSingleton: Bool {
    switch self {
    case .session, .terminal, .pullRequest, .file, .document, .filePreview: return false
    default: return true
    }
  }
}

/// One opened pane. `target` names the item a one-item pane shows (a path, a URL or a
/// terminal ID); terminals learn theirs once the computer opens the shell.
public struct ChatPane: Codable, Sendable, Hashable, Identifiable {
  public var id: String
  public var kind: ChatPaneKind
  public var target: String?
  public var title: String
  public init(
    id: String = UUID().uuidString, kind: ChatPaneKind, target: String? = nil, title: String
  ) {
    self.id = id
    self.kind = kind
    self.target = target
    self.title = title
  }
}

/// One page of a chat's pager: the chat itself first, opened panes after it, and the pane
/// picker last. The chat and the picker are always there.
public enum ChatPanePage: Hashable, Sendable, Identifiable {
  case main
  case pane(ChatPane)
  case selection
  public var id: String {
    switch self {
    case .main: return ChatPaneDeck.mainID
    case .pane(let pane): return pane.id
    case .selection: return ChatPaneDeck.selectionID
    }
  }
  public var isClosable: Bool {
    if case .pane = self { return true }
    return false
  }
}

/// The panes opened beside one chat and which page is in front.
public struct ChatPaneDeck: Codable, Sendable, Equatable {
  public static let mainID = "main"
  public static let selectionID = "selection"
  public private(set) var panes: [ChatPane]
  public private(set) var focus: String
  /// Sessions whose panes were closed. They stay in the chat and open again from the picker.
  private var closedSessions: Set<String>?

  public init(panes: [ChatPane] = [], focus: String = ChatPaneDeck.mainID) {
    self.panes = panes
    self.focus = focus
    if !pageIDs.contains(focus) { self.focus = Self.mainID }
  }

  public var pages: [ChatPanePage] { [.main] + panes.map { .pane($0) } + [.selection] }
  public var pageIDs: [String] { [Self.mainID] + panes.map(\.id) + [Self.selectionID] }
  public var focusIndex: Int { pageIDs.firstIndex(of: focus) ?? 0 }
  public var focusedPane: ChatPane? { panes.first { $0.id == focus } }

  public func pane(_ id: String) -> ChatPane? { panes.first { $0.id == id } }
  public func pane(session id: String) -> ChatPane? {
    panes.first { $0.kind == .session && $0.target == id }
  }

  /// Brings a page to the front. Unknown pages are ignored.
  public mutating func focus(_ id: String) {
    if pageIDs.contains(id) { focus = id }
  }

  /// Opens a pane after the others and brings it to the front. A list that is already open, or
  /// the same file, document or pull request, comes to the front instead of opening twice.
  @discardableResult public mutating func open(
    _ kind: ChatPaneKind, target: String? = nil, title: String, id: String = UUID().uuidString
  ) -> ChatPane {
    if let existing = panes.first(where: { pane in
      guard pane.kind == kind else { return false }
      if kind.isSingleton || (target != nil && pane.target == target) { return true }
      return false
    }) {
      focus = existing.id
      return existing
    }
    let pane = ChatPane(id: id, kind: kind, target: target, title: title)
    add(pane)
    focus = pane.id
    return pane
  }
  /// Sessions follow the chat, ahead of everything else.
  private mutating func add(_ pane: ChatPane) {
    guard pane.kind == .session else { return panes.append(pane) }
    if let target = pane.target { closedSessions?.remove(target) }
    panes.insert(pane, at: panes.firstIndex { $0.kind != .session } ?? panes.endIndex)
  }

  /// Gives each of the chat's sessions a pane, unless it was closed, and keeps their names current.
  /// `complete` says the chat has no others, so panes of sessions that are gone close.
  public mutating func sync(sessions: [SessionRow], complete: Bool) {
    for session in sessions {
      if let index = panes.firstIndex(where: { $0.kind == .session && $0.target == session.id }) {
        panes[index].title = session.title
      } else if closedSessions?.contains(session.id) != true {
        add(ChatPane(kind: .session, target: session.id, title: session.title))
      }
    }
    guard complete else { return }
    let known = Set(sessions.map(\.id))
    retain { $0.kind != .session || $0.target.map(known.contains) == true }
    if let closedSessions { self.closedSessions = closedSessions.intersection(known) }
  }

  /// Closes a pane. The chat and the picker stay. Closing the page in front brings the one
  /// before it forward, so the view doesn't jump past what you were looking at.
  public mutating func close(_ id: String) {
    guard let index = panes.firstIndex(where: { $0.id == id }) else { return }
    let closed = panes.remove(at: index)
    if closed.kind == .session, let target = closed.target {
      closedSessions = (closedSessions ?? []).union([target])
    }
    if focus == id { focus = index == 0 ? Self.mainID : panes[index - 1].id }
  }

  /// Records what a pane shows once it is known, like the ID of a terminal the computer opened.
  public mutating func setTarget(_ target: String?, title: String? = nil, for id: String) {
    guard let index = panes.firstIndex(where: { $0.id == id }) else { return }
    panes[index].target = target
    if let title { panes[index].title = title }
  }

  /// Closes every pane that no longer passes `keep`, such as panes of a kind this chat can't
  /// show any more.
  public mutating func retain(where keep: (ChatPane) -> Bool) {
    for pane in panes where !keep(pane) { close(pane.id) }
  }
}

/// Every chat's panes, saved between launches. Chats untouched the longest are forgotten past
/// `limit`.
public struct ChatPaneArchive: Codable, Sendable, Equatable {
  public private(set) var decks: [String: ChatPaneDeck]
  /// Chat IDs, least recently changed first.
  public private(set) var order: [String]
  public let limit: Int

  public init(limit: Int = 40) {
    decks = [:]
    order = []
    self.limit = limit
  }

  public func deck(_ chat: String) -> ChatPaneDeck { decks[chat] ?? ChatPaneDeck() }

  public mutating func update(_ chat: String, _ change: (inout ChatPaneDeck) -> Void) {
    var deck = self.deck(chat)
    change(&deck)
    guard deck != decks[chat] else { return }
    decks[chat] = deck
    order.removeAll { $0 == chat }
    order.append(chat)
    while order.count > limit { decks.removeValue(forKey: order.removeFirst()) }
  }

  public static func decode(_ data: Data?) -> ChatPaneArchive {
    guard let data, let archive = try? JSONDecoder().decode(ChatPaneArchive.self, from: data)
    else { return ChatPaneArchive() }
    return archive
  }
}

/// A stable pane identity. The display name stays in the pane title, so renaming a card
/// does not open another copy of the same target.
public struct ChatFilePreviewTarget: Codable, Sendable, Equatable {
  public let path: String
  public let attachment: Bool
  public init(path: String, attachment: Bool = false) {
    self.path = path
    self.attachment = attachment
  }
  public var identity: String {
    let encoder = JSONEncoder()
    encoder.outputFormatting = .sortedKeys
    return (try? encoder.encode(self)).flatMap { String(data: $0, encoding: .utf8) } ?? ""
  }
  public static func decode(_ identity: String?) -> Self? {
    identity.flatMap { $0.data(using: .utf8) }.flatMap {
      try? JSONDecoder().decode(Self.self, from: $0)
    }
  }
}
