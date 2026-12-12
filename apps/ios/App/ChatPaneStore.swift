import SwiftUI
import ZuseCore

/// Every chat's opened panes, saved between launches, plus the live pieces behind them
/// (terminal sessions and file trees) for as long as the app runs.
@MainActor @Observable final class ChatPaneStore {
  private(set) var archive: ChatPaneArchive
  /// Chats whose panes are zoomed out to the overview.
  private(set) var overview: Set<String> = []
  /// Where between its pages a chat is while they scroll, 0 being the first. Only the dots read
  /// it: it changes every frame.
  private(set) var swipe: (chat: String, position: CGFloat)?
  /// Chats a session is being added to.
  var addingSession: Set<String> = []
  /// Bumped when a card is swiped away, for its haptic.
  private(set) var closedCount = 0
  @ObservationIgnored private var terminals: [String: TerminalSessionModel] = [:]
  @ObservationIgnored private var fileTrees: [String: FileTreeModel] = [:]
  @ObservationIgnored private let defaults: UserDefaults
  @ObservationIgnored private let key = "chat-panes.v1"
  @ObservationIgnored private var seeded = Set<String>()

  init(defaults: UserDefaults = .standard) {
    self.defaults = defaults
    archive = ChatPaneArchive.decode(defaults.data(forKey: key))
    #if DEBUG
      // Screenshots start from the same panes every launch.
      if ProcessInfo.processInfo.arguments.contains("--panes-preview")
        || ProcessInfo.processInfo.arguments.contains("--file-preview-fixture")
      {
        archive = ChatPaneArchive()
      }
    #endif
  }

  func deck(_ chat: String) -> ChatPaneDeck { archive.deck(chat) }

  func isOverview(_ chat: String) -> Bool { overview.contains(chat) }

  func setOverview(_ chat: String, _ on: Bool) {
    if on { overview.insert(chat) } else { overview.remove(chat) }
    spread = nil
    guard on else { return }
    Task {
      try? await Task.sleep(for: .milliseconds(500))
      if overview.contains(chat) { spread = chat }
    }
  }
  /// The chat whose cards have finished zooming out.
  private(set) var spread: String?
  /// The pages drawn in the open chat. Once drawn they stay, ready to swipe back to.
  private(set) var drawn: (chat: String, pages: Set<String>) = ("", [])
  @ObservationIgnored private var drawing: Task<Void, Never>?
  /// Draws the pages beside the one in front, once that one is in place.
  func drawAround(_ chat: String) {
    drawing?.cancel()
    drawing = Task { await drawPages(of: chat) }
  }
  private func drawPages(of chat: String) async {
    let opening = drawn.chat != chat
    let deck = deck(chat)
    if opening { drawn = (chat, []) }
    let pages = [0, 1, -1].map { deck.focusIndex + $0 }.filter(deck.pageIDs.indices.contains)
    for (step, page) in pages.map({ deck.pageIDs[$0] }).enumerated()
    where !drawn.pages.contains(page) {
      if step > 0 {
        try? await Task.sleep(for: .milliseconds(opening && step == 1 ? 900 : 300))
        while ScreenMotion.active, !Task.isCancelled {
          try? await Task.sleep(for: .milliseconds(50))
        }
      }
      guard !Task.isCancelled, drawn.chat == chat else { return }
      drawn.pages.insert(page)
    }
  }

  func swiping(_ chat: String, at position: CGFloat?) {
    if let position { swipe = (chat, position) } else if swipe != nil { swipe = nil }
  }
  func swipePosition(_ chat: String) -> CGFloat? { swipe?.chat == chat ? swipe?.position : nil }

  func focus(_ chat: String, _ page: String) {
    update(chat) { $0.focus(page) }
  }

  @discardableResult func open(
    _ chat: String, _ kind: ChatPaneKind, target: String? = nil, title: String,
    id: String = UUID().uuidString
  ) -> ChatPane {
    var opened: ChatPane?
    update(chat) { opened = $0.open(kind, target: target, title: title, id: id) }
    return opened ?? ChatPane(kind: kind, target: target, title: title)
  }

  /// The connection used to end shells whose panes close before they were shown this launch.
  @ObservationIgnored weak var rpc: RPCClient?

  func close(_ chat: String, _ pane: String, swiped: Bool = false) {
    if let terminal = terminals.removeValue(forKey: pane) {
      terminal.close()
    } else if let closed = deck(chat).pane(pane), closed.kind == .terminal,
      let id = closed.target, let rpc
    {
      Task { try? await TerminalClient(rpc: rpc).close(id) }
    }
    fileTrees.removeValue(forKey: pane)
    update(chat) { $0.close(pane) }
    if swiped { closedCount += 1 }
  }

  /// Follows the sessions a chat has.
  func sync(_ chat: String, sessions: [SessionRow], complete: Bool) {
    update(chat) { $0.sync(sessions: sessions, complete: complete) }
  }

  func setTarget(_ chat: String, _ pane: String, target: String?, title: String? = nil) {
    update(chat) { $0.setTarget(target, title: title, for: pane) }
  }

  private func update(_ chat: String, _ change: (inout ChatPaneDeck) -> Void) {
    // Writing it back unchanged would still redraw the chat.
    var next = archive
    next.update(chat, change)
    guard next != archive else { return }
    archive = next
    #if DEBUG
      if ProcessInfo.processInfo.arguments.contains("--panes-preview")
        || ProcessInfo.processInfo.arguments.contains("--file-preview-fixture")
      {
        return
      }
    #endif
    if let data = try? JSONEncoder().encode(archive) { defaults.set(data, forKey: key) }
  }

  // MARK: Live pane state

  /// The shell behind a terminal pane. It keeps running while you look at other pages and chats.
  func terminal(_ pane: ChatPane, chat: String) -> TerminalSessionModel {
    if let existing = terminals[pane.id] { return existing }
    let model = TerminalSessionModel(chatID: chat, terminalID: pane.target)
    model.onOpened = { [weak self] session in
      self?.setTarget(chat, pane.id, target: session.id, title: TerminalSessionModel.label(session))
    }
    terminals[pane.id] = model
    return model
  }

  func fileTree(_ pane: ChatPane, chat: String) -> FileTreeModel {
    if let existing = fileTrees[pane.id] { return existing }
    let model = FileTreeModel(chatID: chat)
    fileTrees[pane.id] = model
    return model
  }

  /// Terminal IDs already shown in one of this chat's panes.
  func attachedTerminals(_ chat: String) -> Set<String> {
    Set(deck(chat).panes.filter { $0.kind == .terminal }.compactMap(\.target))
  }

  #if DEBUG
    /// `--panes-preview` opens sample panes once per chat, `--pane=<kind>` brings one to the front
    /// (`--pane=selection` the picker) and `--pane-overview` zooms out to the overview.
    func seedPreview(_ chat: String, kinds: [(ChatPaneKind, String?, String)]) {
      let arguments = ProcessInfo.processInfo.arguments
      guard arguments.contains("--panes-preview"), seeded.insert(chat).inserted else { return }
      // Stable IDs, so UI tests can find each card.
      for (kind, target, title) in kinds {
        open(chat, kind, target: target, title: title, id: "preview-" + kind.rawValue)
      }
      if let value = arguments.first(where: { $0.hasPrefix("--pane=") })?.dropFirst(7) {
        if value == "selection" {
          focus(chat, ChatPaneDeck.selectionID)
        } else if value == "main" {
          focus(chat, ChatPaneDeck.mainID)
        } else if let kind = ChatPaneKind(rawValue: String(value)),
          let pane = deck(chat).panes.first(where: { $0.kind == kind })
        {
          focus(chat, pane.id)
        }
      } else {
        focus(chat, ChatPaneDeck.mainID)
      }
      if arguments.contains("--pane-overview") { setOverview(chat, true) }
    }
  #endif
}
