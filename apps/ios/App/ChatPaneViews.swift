import SwiftUI
import ZuseCore

/// Everything a chat's panes need from the chat page that hosts them.
@MainActor struct ChatPaneContext {
  let workspace: WorkspaceModel
  let store: ChatPaneStore
  let session: SessionRow
  /// The Intern whose coordinator conversation this is.
  let intern: Intern?
  /// The chat checkout's pull request.
  let pullRequest: PullRequestCheckoutSummary?
  let showsChanges: Bool
  /// Offline sample data (`--panes-preview` without a computer).
  let preview: Bool
  let push: (InternRoute) -> Void
  let closeIntern: () -> Void

  var chatID: String { session.id }
  var rpc: RPCClient? { workspace.rpc }
  var connected: Bool { workspace.connectionState == "Connected" && workspace.rpc != nil }

  func open(_ kind: ChatPaneKind, target: String? = nil, title: String) {
    withAnimation(.snappy(duration: 0.35)) {
      store.open(chatID, kind, target: target, title: title)
    }
    guard store.isOverview(chatID) else { return }
    // The card takes its place before it zooms in: scrolling to a page while every page changes
    // size stops between two of them.
    Task {
      try? await Task.sleep(for: .milliseconds(400))
      withAnimation(.spring(duration: 0.42, bounce: 0.12)) { store.setOverview(chatID, false) }
    }
  }

  func close(_ pane: String) {
    withAnimation(.snappy(duration: 0.3)) { store.close(chatID, pane) }
  }

  /// Whether this chat can have more sessions. An Intern's conversation is its only one.
  var addsSessions: Bool {
    preview ? intern == nil : connected && !workspace.interns.keepsChat(chatID)
  }

  /// Adds a session to this chat and brings its pane to the front.
  func newSession() {
    guard addsSessions, store.addingSession.insert(chatID).inserted else { return }
    Task {
      defer { store.addingSession.remove(chatID) }
      do {
        let added = try await workspace.createSession(in: session)
        open(.session, target: added.id, title: added.title)
      } catch {
        workspace.error = error.localizedDescription
      }
    }
  }

  /// Sessions without a pane.
  var closedSessions: [SessionRow] {
    let deck = store.deck(chatID)
    return workspace.addedSessions(to: session).filter { deck.pane(session: $0.id) == nil }
  }
}

/// What the pane picker knows beyond the chat itself, loaded from the computer.
struct ChatPaneSources: Equatable {
  var terminals: [TerminalSessionInfo] = []
  var documents: [InternFile] = []
  /// Terminals and files need the current engine protocol.
  var workspaceFiles = false

  @MainActor static func load(_ context: ChatPaneContext) async -> ChatPaneSources {
    var sources = ChatPaneSources()
    if context.preview {
      sources.workspaceFiles = true
      sources.terminals = [TerminalSessionInfo(id: "preview-terminal", cwd: "~", shell: "zsh")]
      if let intern = context.intern {
        sources.documents =
          (try? await context.workspace.interns.files(intern.id))?.filter(
            InternDrive.isDocument) ?? []
      }
      return sources
    }
    guard context.connected, let rpc = context.rpc, await rpc.canonical else { return sources }
    sources.workspaceFiles = true
    async let terminals = try? TerminalClient(rpc: rpc).list(chatID: context.chatID)
    if let intern = context.intern {
      sources.documents =
        (try? await context.workspace.interns.files(intern.id))?.filter(InternDrive.isDocument)
        ?? []
    }
    sources.terminals = await terminals ?? []
    return sources
  }
}

extension ChatPaneKind {
  var defaultTitle: String {
    switch self {
    case .session: return "Session"
    case .threads: return "Threads"
    case .pullRequests: return "Pull requests"
    case .issues: return "Issues"
    case .terminal: return "Terminal"
    case .files: return "Files"
    case .docs: return "Docs"
    case .overview: return "Overview"
    case .changes: return "Changes"
    case .pullRequest: return "Pull request"
    case .file: return "File"
    case .document: return "Document"
    case .filePreview: return "Preview"
    }
  }

  var symbol: String {
    switch self {
    case .session: return "bubble.left"
    case .threads: return "bubble.left.and.bubble.right"
    case .pullRequests, .pullRequest: return AppIcon.pullRequest
    case .issues: return "circle.dashed"
    case .terminal: return "terminal"
    case .files: return "doc.on.doc"
    case .docs, .document: return "doc.richtext"
    case .overview: return AppIcon.intern
    case .changes: return "plusminus"
    case .file, .filePreview: return "doc.text"
    }
  }
}

// MARK: - Picker

/// The last page: a grid of the panes this chat can open.
struct PaneSelectionView: View {
  let context: ChatPaneContext
  let sources: ChatPaneSources

  struct Tile: Identifiable {
    let kind: ChatPaneKind
    var title: String
    var count: Int?
    var target: String?
    var id: String { kind.rawValue }
  }

  var tiles: [Tile] {
    var tiles: [Tile] = []
    let files = sources.workspaceFiles
    if let intern = context.intern {
      tiles.append(Tile(kind: .threads, title: "Threads", count: intern.workers.count))
      let pulls = InternPullRequests.items(intern)
      if !pulls.isEmpty {
        tiles.append(Tile(kind: .pullRequests, title: "Pull requests", count: pulls.count))
      }
      let open = intern.issues.filter { !$0.details.status.terminal }.count
      tiles.append(Tile(kind: .issues, title: "Issues", count: open == 0 ? nil : open))
    } else {
      if context.showsChanges { tiles.append(Tile(kind: .changes, title: "Changes")) }
      if let pull = context.pullRequest {
        tiles.append(
          Tile(kind: .pullRequest, title: "Pull request #\(pull.number)", target: pull.url))
      }
    }
    if files {
      let live = sources.terminals.count
      tiles.append(Tile(kind: .terminal, title: "Terminals", count: live == 0 ? nil : live))
      tiles.append(Tile(kind: .files, title: "Files"))
    }
    if context.intern != nil {
      if !sources.documents.isEmpty {
        tiles.append(Tile(kind: .docs, title: "Docs", count: sources.documents.count))
      }
      tiles.append(Tile(kind: .overview, title: "Overview"))
    }
    return tiles
  }

  var body: some View {
    GeometryReader { proxy in
      ScrollView {
        rows
          .padding(.horizontal, 20).padding(.vertical, 24)
          .frame(maxWidth: 560).frame(maxWidth: .infinity)
          // The list sits centred on the page, as the cards do in the overview.
          .frame(minHeight: proxy.size.height)
      }
      .scrollIndicators(.hidden)
    }
  }

  private var rows: some View {
    VStack(spacing: 10) {
      if context.addsSessions {
        let adding = context.store.addingSession.contains(context.chatID)
        PaneTile(symbol: "plus", title: "New session", accent: true, busy: adding) {
          context.newSession()
        }
        .disabled(adding)
        .accessibilityIdentifier("pane-new-session")
      }
      ForEach(context.closedSessions, id: \.id) { session in
        PaneTile(
          symbol: ChatPaneKind.session.symbol,
          title: session.title.isEmpty ? "New chat" : session.title
        ) {
          context.open(.session, target: session.id, title: session.title)
        }
        .accessibilityIdentifier("pane-session-\(session.id)")
      }
      ForEach(tiles) { tile in
        Button {
          open(tile)
        } label: {
          PaneTile(symbol: tile.kind.symbol, title: tile.title, count: tile.count)
        }
        .buttonStyle(PaneTileButtonStyle())
        .accessibilityIdentifier("pane-tile-\(tile.kind.rawValue)")
      }
      if tiles.isEmpty && !(context.connected || context.preview) {
        Text("Connect to your computer to open terminals and files beside this chat.")
          .font(.subheadline).foregroundStyle(.secondary).frame(maxWidth: .infinity)
          .padding(.top, 40)
      }
    }
  }

  private func open(_ tile: Tile) {
    switch tile.kind {
    case .terminal:
      // Pick up a shell this chat already has before opening another.
      let attached = context.store.attachedTerminals(context.chatID)
      if let free = sources.terminals.first(where: { !attached.contains($0.id) }) {
        context.open(.terminal, target: free.id, title: TerminalSessionModel.label(free))
      } else {
        context.open(.terminal, title: "Terminal")
      }
    case .pullRequest:
      context.open(.pullRequest, target: tile.target, title: tile.title)
    default:
      context.open(tile.kind, title: tile.kind.defaultTitle)
    }
  }
}

/// One full-width picker row: an accent-tinted icon, the name, and an optional count.
/// With `action`, the row is its own button (the "New session" action); otherwise the
/// grid wraps it in one.
struct PaneTile: View {
  let symbol: String
  let title: String
  var count: Int?
  var accent = false
  var busy = false
  var action: (() -> Void)?
  var body: some View {
    if let action {
      Button(action: action) { content }.buttonStyle(PaneTileButtonStyle())
    } else {
      content
    }
  }
  private var content: some View {
    HStack(spacing: 14) {
      AppIcon(name: symbol, size: 18, weight: .semibold).foregroundStyle(AppTheme.accent)
        .opacity(busy ? 0 : 1)
        .overlay { if busy { ProgressView().controlSize(.small) } }
        .frame(width: 40, height: 40)
        .background(
          AppTheme.accent.opacity(0.14),
          in: RoundedRectangle(cornerRadius: 11, style: .continuous))
      Text(title).font(.system(size: 17, weight: .semibold))
        .foregroundStyle(accent ? AppTheme.accent : .primary).lineLimit(1)
      Spacer(minLength: 8)
      if let count {
        Text("\(count)").font(.system(size: 14, weight: .semibold)).monospacedDigit()
          .foregroundStyle(.secondary)
          .padding(.horizontal, 8).frame(minWidth: 24, minHeight: 22)
          .background(Color.primary.opacity(0.08), in: Capsule())
      }
    }
    .padding(.horizontal, 14).frame(maxWidth: .infinity, minHeight: 64, alignment: .leading)
    .background(
      Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 18, style: .continuous)
    )
    .contentShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
    .accessibilityElement(children: .ignore)
    .accessibilityLabel(count.map { "\(title), \($0)" } ?? title)
    .accessibilityAddTraits(.isButton)
  }
}

private struct PaneTileButtonStyle: ButtonStyle {
  func makeBody(configuration: Configuration) -> some View {
    configuration.label
      .scaleEffect(configuration.isPressed ? 0.96 : 1)
      .opacity(configuration.isPressed ? 0.85 : 1)
      .animation(.snappy(duration: 0.18), value: configuration.isPressed)
  }
}

// MARK: - Pane chrome

/// A pane's title row: what it is, its own actions, and a close button.
struct PaneHeader<Actions: View>: View {
  let pane: ChatPane
  let close: () -> Void
  @ViewBuilder var actions: Actions

  var body: some View {
    HStack(spacing: 10) {
      AppIcon(name: pane.kind.symbol, size: 15, weight: .medium).foregroundStyle(.secondary)
        .frame(width: 20)
      Text(pane.title).font(.system(size: 17, weight: .semibold)).lineLimit(1)
        .truncationMode(.middle)
        .accessibilityAddTraits(.isHeader)
      Spacer(minLength: 8)
      actions
      Button(action: close) {
        Image(systemName: "xmark").font(.system(size: 13, weight: .semibold))
          .foregroundStyle(.secondary)
          .frame(width: 32, height: 32)
          .background(Color.primary.opacity(0.07), in: Circle())
          .contentShape(Circle())
      }
      .buttonStyle(.plain)
      .accessibilityLabel("Close \(pane.title)")
      .accessibilityIdentifier("pane-close")
    }
    .padding(.leading, 22).padding(.trailing, 16)
    .frame(height: 56)
  }
}

extension PaneHeader where Actions == EmptyView {
  init(pane: ChatPane, close: @escaping () -> Void) {
    self.init(pane: pane, close: close) { EmptyView() }
  }
}

/// One opened pane: its header and content.
struct ChatPaneContent: View {
  let pane: ChatPane
  let context: ChatPaneContext
  let sources: ChatPaneSources
  @Environment(\.openURL) private var openURL

  var body: some View {
    VStack(spacing: 0) {
      PaneHeader(pane: pane, close: { context.close(pane.id) }) { actions }
      content.frame(maxWidth: .infinity, maxHeight: .infinity)
    }
    .background(AppTheme.surface)
  }

  @ViewBuilder private var actions: some View {
    if pane.kind == .pullRequest, let url = pane.target.flatMap(URL.init(string:)) {
      Button {
        openURL(url)
      } label: {
        Image(systemName: "safari").font(.system(size: 15)).frame(width: 32, height: 32)
      }
      .buttonStyle(.plain).foregroundStyle(.secondary)
      .accessibilityLabel("Open on GitHub")
    }
  }

  @ViewBuilder private var content: some View {
    let workspace = context.workspace
    switch pane.kind {
    case .session:
      // The chat page draws its conversations itself.
      EmptyView()
    case .threads:
      if let intern = context.intern { InternThreadsPane(context: context, intern: intern) }
    case .pullRequests:
      if let intern = context.intern { InternPullRequestsPane(context: context, intern: intern) }
    case .issues:
      if let intern = context.intern { InternIssuesPane(context: context, intern: intern) }
    case .terminal:
      TerminalPaneView(
        model: context.store.terminal(pane, chat: context.chatID), rpc: context.rpc,
        preview: context.preview)
    case .files:
      FilesPaneView(
        model: context.store.fileTree(pane, chat: context.chatID), rpc: context.rpc,
        preview: context.preview
      ) { entry in
        context.open(.file, target: entry.path, title: entry.name)
      }
    case .docs:
      if let intern = context.intern {
        InternDocsPane(context: context, intern: intern, documents: sources.documents)
      }
    case .overview:
      if let intern = context.intern {
        InternDetailView(
          workspace: workspace, internID: intern.id, push: context.push,
          close: context.closeIntern, sidePanel: true)
      }
    case .changes:
      if let rpc = context.rpc {
        DiffView(rpc: rpc, session: context.session, embedded: true)
      } else {
        PaneUnavailable(
          symbol: "plusminus", text: "Connect to your computer to see this chat’s changes.")
      }
    case .pullRequest:
      if let link = pane.target.flatMap(PullRequestLink.init) {
        PullRequestDetailView(store: workspace.pullRequests, link: link, embedded: true)
      }
    case .file:
      if let path = pane.target {
        FileContentsView(
          rpc: context.rpc, session: context.session, path: path, embedded: true,
          previewText: context.preview ? Self.sampleFile : nil)
      }
    case .filePreview:
      if let target = ChatFilePreviewTarget.decode(pane.target) {
        ChatFilePreviewPane(
          target: target, name: pane.title, chatID: context.chatID, rpc: context.rpc)
      }
    case .document:
      if let intern = context.intern, let path = pane.target {
        InternDocumentView(
          store: workspace.interns, internID: intern.id, path: path, embedded: true)
      }
    }
  }

  private static let sampleFile = """
    import SwiftUI

    /// The chat page: its transcript first, opened panes after it and the picker last.
    struct ChatPanes: View {
      let chat: String
      var body: some View {
        Text(chat)
      }
    }
    """
}

struct PaneUnavailable: View {
  let symbol: String
  let text: String
  var body: some View {
    VStack(spacing: 10) {
      Image(systemName: symbol).font(.system(size: 28)).foregroundStyle(.tertiary)
      Text(text).font(.subheadline).foregroundStyle(.secondary).multilineTextAlignment(.center)
    }
    .padding(32).frame(maxWidth: .infinity, maxHeight: .infinity)
  }
}

// MARK: - List panes

/// The pull requests an Intern's issues link to, newest issue first, each once.
enum InternPullRequests {
  struct Item: Identifiable, Hashable {
    let url: String
    let title: String
    let issue: String
    var id: String { url }
  }

  static func items(_ intern: Intern) -> [Item] {
    var seen = Set<String>()
    var items: [Item] = []
    for issue in intern.issues.sorted(by: { $0.updatedAt > $1.updatedAt }) {
      for pull in issue.pullRequests where seen.insert(pull.url).inserted {
        items.append(Item(url: pull.url, title: pull.title, issue: issue.code))
      }
    }
    return items
  }
}

/// One set of metrics every list pane (Files, Issues, Threads, Pull requests, Docs) shares, so
/// they read tight and line up: a compact row height, a single left inset, and a search field
/// with matching margins.
enum PaneMetrics {
  /// Row tap target: compact, never under the 44pt minimum.
  static let rowHeight: CGFloat = 44
  /// The left/right inset every row, header and the search field align to.
  static let inset: CGFloat = 16
  /// The gap under the search field before the list starts.
  static let searchGap: CGFloat = 8
  /// The search field's height.
  static let searchHeight: CGFloat = 40
  /// The icon column every row leads with, and its gap to the text.
  static let leading: CGFloat = 22
  static let gap: CGFloat = 10
  static let titleSize: CGFloat = 15
  static let detailSize: CGFloat = 13
}

private struct PaneList<Row: View, Empty: View>: View {
  @Binding var query: String
  let count: Int
  @ViewBuilder let rows: Row
  @ViewBuilder let empty: Empty
  var body: some View {
    VStack(spacing: 0) {
      PaneSearchField(text: $query)
        .padding(.horizontal, PaneMetrics.inset).padding(.bottom, PaneMetrics.searchGap)
      if count == 0 {
        empty.frame(maxWidth: .infinity, maxHeight: .infinity)
      } else {
        List { rows }.listStyle(.plain).scrollContentBackground(.hidden)
      }
    }
  }
}

private struct PaneRow<Leading: View>: View {
  let title: String
  let detail: String
  @ViewBuilder let leading: Leading
  var body: some View {
    HStack(spacing: PaneMetrics.gap) {
      leading.frame(width: PaneMetrics.leading)
      VStack(alignment: .leading, spacing: 2) {
        Text(title).font(.system(size: PaneMetrics.titleSize)).foregroundStyle(.primary)
          .lineLimit(1)
        if !detail.isEmpty {
          Text(detail).font(.system(size: PaneMetrics.detailSize)).foregroundStyle(.secondary)
            .lineLimit(1)
        }
      }
      Spacer(minLength: 0)
    }
    .frame(minHeight: PaneMetrics.rowHeight)
    .contentShape(Rectangle())
    .accessibilityElement(children: .combine)
  }
}

extension View {
  /// The shared list-row chrome: clear background, no separators, one left/right inset.
  fileprivate func paneRow() -> some View {
    listRowBackground(Color.clear)
      .listRowSeparator(.hidden)
      .listRowInsets(
        EdgeInsets(top: 0, leading: PaneMetrics.inset, bottom: 0, trailing: PaneMetrics.inset))
  }
}

private func matches(_ query: String, _ text: String...) -> Bool {
  let query = query.trimmingCharacters(in: .whitespaces)
  return query.isEmpty || text.contains { $0.localizedCaseInsensitiveContains(query) }
}

/// An Intern's threads; each opens its conversation.
struct InternThreadsPane: View {
  let context: ChatPaneContext
  let intern: Intern
  @State private var query = ""
  var body: some View {
    let store = context.workspace.interns
    let threads = store.orderedThreads(intern).filter {
      matches(query, store.title(of: $0.chatId, fallback: $0.objective), $0.objective)
    }
    PaneList(query: $query, count: threads.count) {
      ForEach(threads) { worker in
        let rank = store.rank(of: worker)
        let title = store.title(of: worker.chatId, fallback: worker.objective)
        Button {
          guard !worker.queued else { return }
          context.push(
            .chat(
              store.session(
                for: worker.chatId, fallbackTitle: worker.objective,
                known: context.workspace.sessions + context.workspace.archivedSessions)))
        } label: {
          PaneRow(
            title: title,
            detail: title == worker.objective ? rank.label : rank.label + " · " + worker.objective
          ) {
            InternThreadMark(rank: rank)
          }
        }
        .buttonStyle(.plain)
        .paneRow()
      }
    } empty: {
      PaneUnavailable(
        symbol: "bubble.left.and.bubble.right",
        text: query.isEmpty ? "No threads yet." : "No threads match “\(query)”.")
    }
  }
}

/// Pull requests linked from an Intern's issues; each opens as its own pane.
struct InternPullRequestsPane: View {
  let context: ChatPaneContext
  let intern: Intern
  @State private var query = ""
  @Environment(\.openURL) private var openURL
  var body: some View {
    let store = context.workspace.pullRequests
    let items = InternPullRequests.items(intern).filter { matches(query, $0.title, $0.url) }
    PaneList(query: $query, count: items.count) {
      ForEach(items) { item in
        let link = PullRequestLink(item.url)
        let known = store.known[item.url]
        Button {
          if let link, store.available || context.preview {
            context.open(.pullRequest, target: item.url, title: "#\(link.number)")
          } else if let url = URL(string: item.url) {
            openURL(url)
          }
        } label: {
          PaneRow(
            title: item.title.isEmpty ? (link?.shortLabel ?? item.url) : item.title,
            detail: [link?.shortLabel, item.issue].compactMap { $0 }.joined(separator: " · ")
          ) {
            PullRequestGlyph(
              state: known?.state ?? .open, draft: known?.isDraft ?? false, size: 15)
          }
        }
        .buttonStyle(.plain)
        .paneRow()
      }
    } empty: {
      PaneUnavailable(symbol: "arrow.triangle.pull", text: "No pull requests match.")
    }
  }
}

/// An Intern's issues by status; finished groups fold away.
struct InternIssuesPane: View {
  let context: ChatPaneContext
  let intern: Intern
  @State private var query = ""
  @State private var opened: Set<InternIssueStatus> = []
  var body: some View {
    let board = intern.issueBoard().map { group in
      (
        status: group.status,
        issues: group.issues.filter { matches(query, $0.details.title, $0.code) }
      )
    }.filter { !$0.issues.isEmpty }
    PaneList(query: $query, count: board.count) {
      ForEach(board, id: \.status) { group in
        let shows = !group.status.terminal || opened.contains(group.status) || !query.isEmpty
        Section {
          if shows {
            ForEach(group.issues) { issue in
              Button {
                context.push(.issue(intern: intern.id, issue: issue.id))
              } label: {
                IssueListRow(issue: issue, intern: intern, account: context.workspace.account)
                  .contentShape(Rectangle())
              }
              .buttonStyle(.plain)
              .paneRow()
            }
          }
        } header: {
          Button {
            guard group.status.terminal else { return }
            withAnimation(.snappy) {
              if opened.remove(group.status) == nil { opened.insert(group.status) }
            }
          } label: {
            HStack(spacing: 6) {
              Text(group.status.label)
              Text("\(group.issues.count)").monospacedDigit().foregroundStyle(.tertiary)
              if group.status.terminal && query.isEmpty {
                Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold))
                  .rotationEffect(.degrees(shows ? 90 : 0))
              }
            }
            .font(.system(size: 14, weight: .medium)).foregroundStyle(.secondary)
          }
          .buttonStyle(.plain)
          .accessibilityAddTraits(group.status.terminal ? .isButton : .isHeader)
        }
      }
    } empty: {
      PaneUnavailable(
        symbol: "circle.dashed",
        text: query.isEmpty ? "No issues for \(intern.config.name) yet." : "No issues match.")
    }
  }
}

/// An Intern's Drive documents; each opens as its own pane.
struct InternDocsPane: View {
  let context: ChatPaneContext
  let intern: Intern
  let documents: [InternFile]
  @State private var query = ""
  var body: some View {
    let shown = documents.filter { matches(query, InternDrive.title($0.path), $0.content) }
    PaneList(query: $query, count: shown.count) {
      ForEach(shown) { file in
        Button {
          context.open(.document, target: file.path, title: InternDrive.title(file.path))
        } label: {
          PaneRow(title: InternDrive.title(file.path), detail: InternDrive.preview(file.content)) {
            Image(systemName: "doc.richtext").font(.system(size: 15)).foregroundStyle(.secondary)
          }
        }
        .buttonStyle(.plain)
        .paneRow()
      }
    } empty: {
      PaneUnavailable(symbol: "doc.richtext", text: "Nothing in Drive yet.")
    }
  }
}

// MARK: - Host

/// A chat page with its panes: the chat itself first, then its other sessions, opened panes after
/// them, and the picker last.
struct ChatPaneHost<Conversation: View>: View {
  let context: ChatPaneContext
  /// The chat's own conversation, or the one in a session's pane.
  @ViewBuilder let conversation: (ChatPane?) -> Conversation
  @State private var sources = ChatPaneSources()

  var body: some View {
    let store = context.store
    let deck = store.deck(context.chatID)
    // The lead's chat has nothing to add, only what a link in it opened.
    ChatPanePager(
      store: store, chatID: context.chatID, adds: context.intern?.lead == nil, label: label
    ) { page in
      switch page {
      case .main: conversation(nil)
      case .pane(let pane) where pane.kind == .session: conversation(pane)
      case .pane(let pane): ChatPaneContent(pane: pane, context: context, sources: sources)
      case .selection: PaneSelectionView(context: context, sources: sources)
      }
    }
    // The picker's counts refresh whenever it comes into view.
    .task(id: refreshKey(deck)) {
      store.rpc = context.rpc
      sources = await ChatPaneSources.load(context)
    }
    #if DEBUG
      .task { seedPreview() }
    #endif
  }

  private func refreshKey(_ deck: ChatPaneDeck) -> String {
    [
      context.rpc.map { "\(ObjectIdentifier($0).hashValue)" } ?? "offline",
      context.connected ? "connected" : "offline",
      context.store.isOverview(context.chatID) ? "overview" : "pages",
      deck.focus == ChatPaneDeck.selectionID ? "picker" : "",
      "\(context.intern?.revision ?? 0)",
    ].joined(separator: "|")
  }

  private func label(_ page: ChatPanePage) -> (title: String, symbol: String)? {
    switch page {
    case .main:
      return (context.intern?.config.name ?? context.session.title, "bubble.left")
    case .pane(let pane):
      return (pane.title.isEmpty ? pane.kind.defaultTitle : pane.title, pane.kind.symbol)
    case .selection: return nil
    }
  }

  #if DEBUG
    private func seedPreview() {
      var kinds: [(ChatPaneKind, String?, String)] = []
      if context.preview, !context.workspace.pullRequests.preview {
        context.workspace.pullRequests.loadSamplePreview()
      }
      if context.intern != nil {
        kinds = [
          (.threads, nil, "Threads"), (.pullRequests, nil, "Pull requests"),
          (.issues, nil, "Issues"), (.terminal, nil, "Terminal"), (.files, nil, "Files"),
        ]
        if context.preview {
          kinds += [(.docs, nil, "Docs"), (.document, "NOTES.md", "Notes")]
        }
      } else {
        kinds = [(.terminal, nil, "Terminal"), (.files, nil, "Files")]
        if context.preview {
          kinds += [
            (.pullRequest, PullRequestPreview.readyURL, "Pull request #370"),
            (.file, "apps/ios/App/ChatPanes.swift", "ChatPanes.swift"),
          ]
        } else if context.showsChanges {
          kinds.insert((.changes, nil, "Changes"), at: 0)
        }
      }
      context.store.seedPreview(context.chatID, kinds: kinds)
    }
  #endif
}

#if DEBUG
  /// Offline samples for `--panes-preview`.
  enum PanePreview {
    /// The sample chat's checkout pull request.
    static let pullRequest = try? JSONValue.object([
      "number": .number(370), "title": .string("Preview HTML files from the remote computer"),
      "url": .string(PullRequestPreview.readyURL), "state": .string("OPEN"),
      "isDraft": .bool(false), "baseRef": .string("main"), "headRef": .string("remote-preview"),
    ]).decode(PullRequestCheckoutSummary.self)
  }
#endif
