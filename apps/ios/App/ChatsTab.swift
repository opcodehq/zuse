import SwiftUI
import ZuseCore

/// What the Chats list shows: everything, one project, or the archive.
enum ChatsView: Hashable {
  case all
  case project(String)
  case archived
  var title: String {
    switch self {
    case .all: return "All chats"
    case .project(let name): return name
    case .archived: return "Archived"
    }
  }
  var isProject: Bool {
    if case .project = self { return true }
    return false
  }
}

extension WorkspaceModel {
  /// Every chat the list can show: the open computer's, active and archived, then Zuse Cloud's.
  /// Cloud chats are always listed, so a computer that is connecting or unreachable never hides
  /// them (`ChatList.homeRows`), and they sit in the computer's project on the same repository.
  var homeRows: [ChatListRow] {
    let excluded = Set(
      (listedSessions + listedArchivedSessions).filter {
        internKeepsChat($0.id, threadId: $0.threadId)
      }.map(\.id))
    return ChatList.homeRows(
      projects: listedProjects,
      sessions: listedSessions, archivedSessions: listedArchivedSessions,
      excludedChatIDs: excluded, lastActivity: listedActivity,
      includesComputerChats: listsComputerChats, cloudChats: cloudChats)
  }
}

/// The Chats tab: every ordinary chat on the open computer and in Zuse Cloud, most recent first.
/// Intern conversations and their threads live under the Interns tab instead.
struct ChatsListView: View {
  @Bindable var workspace: WorkspaceModel
  @Binding var selection: SessionRow?
  let openChat: (SessionRow) -> Void
  let connect: () -> Void
  /// Opens a new chat, with any text already typed into the ask field.
  let newChat: (String) -> Void
  let newCloudChat: () -> Void
  let addProject: () -> Void
  let openComputers: () -> Void
  /// The ask field under the list; the wide layout starts chats from the detail column.
  var showsAsk = true
  /// The Lead above the chats; the wide layout has it in the sidebar.
  var showsLead = true
  /// Highlights the open chat, for layouts that show it beside the list.
  var highlightsSelection = false
  @Environment(\.tabletLists) private var tablet
  @State private var view: ChatsView = .all
  @State private var ask = ""
  @State private var cloudConfirmation: CloudActionSelection?
  @State private var signingIn = false
  /// Project sections folded under their header, remembered across launches (`ChatListFolds`).
  @AppStorage("chats.folded-sections") private var foldedSections = ""
  /// Sections opened past their first chats with "Show N more", until "Show less".
  @State private var expandedSections: Set<String> = []
  @FocusState private var askFocused: Bool
  private struct CloudActionSelection {
    let chat: CloudChat
    let action: CloudWorkspaceAction
  }
  private static let computerPlace = ChatList.computerPlace
  private static func key(_ session: SessionRow) -> String { computerPlace + "|" + session.id }
  private static func key(_ chat: CloudChat) -> String { ChatList.cloudPlace + "|" + chat.id }

  var body: some View {
    let all = workspace.homeRows
    // Archived chats show only in the Archived view; "All chats" means every project.
    let sections: [ChatListSection] = {
      switch view {
      case .all: return ChatList.sections(all, archive: .active)
      case .project(let name): return ChatList.sections(all, archive: .active, project: name)
      case .archived: return ChatList.sections(all, archive: .archived)
      }
    }()
    let sessionsByKey = Dictionary(
      (workspace.listedSessions + workspace.listedArchivedSessions).map { (Self.key($0), $0) },
      uniquingKeysWith: { first, _ in first })
    let cloudByKey = Dictionary(
      workspace.cloudChats.map { (Self.key($0), $0) }, uniquingKeysWith: { first, _ in first })
    let projects = ChatList.projectNames(all.filter { !$0.archived })
    // Narrowing to one project shows it even when it is folded in the full list.
    let folds = view.isProject ? [] : ChatListFolds.decode(foldedSections)
    let kept = selection.map(Self.key)
    let computers = workspace.chatComputers
    List(selection: $selection) {
      if showsConnectionBanner {
        ConnectionBanner(workspace: workspace, pairAgain: connect).chatsRow(minHeight: 0)
          .padding(.vertical, 4)
        if sections.isEmpty && !workspace.connectionIssue {
          LoadingRows(count: 5, tile: 18, circle: true).chatsRow(minHeight: 0).padding(.top, 10)
        }
      }
      ShareBanner(sharing: workspace.sharing)
      if let problem = workspace.catalogProblem {
        ChatsNotice(text: problem, icon: "arrow.clockwise")
      }
      if let problem = workspace.cloudCatalogProblem {
        ChatsNotice(text: problem, icon: "cloud.bolt")
      }
      if showsLead, view == .all, workspace.lead.lead != nil, workspace.lead.leadMode != .off {
        LeadRow(store: workspace.lead) {
          if let chat = workspace.leadChat { openChat(chat) }
        }
        .padding(.vertical, 6).chatsRow(minHeight: 0)
      }
      ForEach(Array(sections.enumerated()), id: \.element.id) { index, section in
        let folded = folds.contains(section.id)
        let page = section.page(
          folded: folded, expanded: expandedSections.contains(section.id), keeping: kept)
        // One computer is named once, in the heading; several, on each chat.
        let owners = section.rows.compactMap { computers[$0.chatID] }
        let onlyOwner = owners.first.flatMap { first in
          owners.allSatisfy { $0 === first } ? first : nil
        }
        ChatsSectionHeader(
          id: section.id, title: section.title, avatar: section.avatarURL, cloud: section.isCloud,
          computer: onlyOwner, folded: folded, first: index == 0, compose: compose(section)
        ) {
          withAnimation(.snappy(duration: 0.25)) {
            foldedSections = ChatListFolds.toggling(section.id, in: foldedSections)
          }
        }
        ForEach(page.rows) { row in
          if row.archived {
            ArchivedChatRow(
              title: row.title, cloud: row.isCloud, trailing: row.trailing(), marksPlace: true,
              busy: restoring(row, chat: cloudByKey[row.id])
            ) { open in
              restore(row, open: open)
            }
            .chatsRow(minHeight: ChatsMetrics.rowHeight(tablet))
          } else if row.isCloud, let chat = cloudByKey[row.id] {
            cloudRow(chat, row: row)
          } else if let session = sessionsByKey[row.id] {
            SessionListRow(
              workspace: workspace, session: session, row: row,
              computer: onlyOwner == nil ? computers[session.id] : nil,
              selected: highlightsSelection && selection?.id == session.id
            )
            .swipeActions {
              Button("Archive", systemImage: "archivebox") {
                Task { await workspace.archiveChat(session) }
              }
              .tint(.gray)
            }
          }
        }
        if let title = page.toggleTitle {
          ChatsShowMoreRow(id: section.id, title: title, expanded: page.canShowLess) {
            withAnimation(.snappy(duration: 0.25)) {
              if page.canShowLess {
                expandedSections.remove(section.id)
              } else {
                expandedSections.insert(section.id)
              }
            }
          }
        }
      }
      if sections.isEmpty { emptyState.chatsRow(minHeight: 0).padding(.top, 64) }
    }
    .listStyle(.plain)
    .environment(\.defaultMinListRowHeight, 28)
    .contentMargins(.top, 2, for: .scrollContent)
    .scrollContentBackground(.hidden)
    .background(AppTheme.surface)
    .navigationTitle("Chats")
    .compactNavigationTitle()
    // A project picked in one workspace would hide every chat of the next.
    .onChange(of: workspace.selectedWorkspace.id) { if view.isProject { view = .all } }
    .toolbar {
      if workspace.account.signedIn && workspace.accountWorkspaces.count > 1 {
        ToolbarItem(placement: .workspaceSwitcher) { WorkspaceSwitcher(workspace: workspace) }
      }
      ToolbarItem(placement: .primaryAction) {
        Menu {
          Button("New chat", systemImage: "square.and.pencil") { newChat(ask) }
          if workspace.account.signedIn {
            Button("New cloud chat", systemImage: "cloud") { newCloudChat() }
          }
          if workspace.connectionState == "Connected" && !workspace.isCloudActive {
            Button("Add project", systemImage: "folder.badge.plus", action: addProject)
          }
          Divider()
          Button("Computers", systemImage: "desktopcomputer", action: openComputers)
        } label: {
          Label("More", systemImage: "ellipsis")
        }
        .accessibilityIdentifier("chats-more")
      }
    }
    .tint(.primary)
    // The view chip stays above the list: a menu inside a selectable list row won't open.
    .topBar {
      chips(projects: projects)
        .padding(.horizontal, 16).padding(.top, 2).padding(.bottom, 6)
    }
    .safeAreaInset(edge: .bottom) { if showsAsk { askField } }
    .confirmationDialog(
      cloudConfirmation?.action == .archive ? "Archive cloud workspace?" : "Pause cloud workspace?",
      isPresented: Binding(
        get: { cloudConfirmation != nil }, set: { if !$0 { cloudConfirmation = nil } })
    ) {
      if let selection = cloudConfirmation {
        Button(selection.action.title, role: selection.action == .archive ? .destructive : nil) {
          cloudConfirmation = nil
          Task { await workspace.controlCloud(selection.chat, action: selection.action) }
        }
      }
    } message: {
      Text(
        cloudConfirmation?.action == .archive
          ? "The workspace will stop and move to Archived. Available archives can be restored later."
          : "Active agent and terminal work may be interrupted. You can wake this workspace later.")
    }
    .refreshable {
      // Cloud refresh runs even with no computer connected; a failure stays as a retryable
      // notice in the list rather than a one-shot alert.
      await workspace.refreshCloud(reportErrors: false)
      await workspace.refreshSessionCatalog()
    }
  }

  // MARK: Header

  /// One choice in the view menu, checked when it is the current one.
  private func choice(_ option: ChatsView, symbol: String) -> some View {
    Button {
      view = option
    } label: {
      Label(option.title, systemImage: view == option ? "checkmark" : symbol)
    }
  }

  private func chips(projects: [String]) -> some View {
    HStack(spacing: 8) {
      if tablet {
        tabletChips(projects: projects)
      } else {
        Menu {
          Section { choice(.all, symbol: "bubble.left.and.bubble.right") }
          if !projects.isEmpty {
            Section("Projects") {
              ForEach(projects, id: \.self) { name in choice(.project(name), symbol: "folder") }
            }
          }
          Section { choice(.archived, symbol: "archivebox") }
        } label: {
          FilterChip(title: view.title, prominent: true, showsChevron: true)
        }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden)
        .accessibilityLabel("Showing \(view.title)")
        .accessibilityIdentifier("archive-filter")
      }
      if view != .all {
        Button {
          view = .all
        } label: {
          Image(systemName: "xmark").font(.system(size: 12, weight: .semibold))
            .foregroundStyle(.secondary).frame(width: 34, height: 34)
            .background(Color.primary.opacity(0.06), in: Circle())
        }
        .buttonStyle(.plain).accessibilityLabel("Show all chats")
      }
      Spacer(minLength: 0)
    }
  }

  /// iPad keeps the view and the project filter apart: which chats, then a Filter chip that
  /// narrows them to one project.
  @ViewBuilder private func tabletChips(projects: [String]) -> some View {
    let archived = view == .archived
    Menu {
      choice(.all, symbol: "bubble.left.and.bubble.right")
      choice(.archived, symbol: "archivebox")
    } label: {
      FilterChip(title: archived ? "Archived" : "All chats", prominent: true, showsChevron: true)
    }
    .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden)
    .accessibilityLabel("Showing \(archived ? "Archived" : "All chats")")
    .accessibilityIdentifier("archive-filter")
    if case .project(let name) = view {
      FilterChip(title: name, systemImage: "folder")
    } else if !projects.isEmpty {
      Menu {
        Section("Project") {
          ForEach(projects, id: \.self) { name in choice(.project(name), symbol: "folder") }
        }
      } label: {
        FilterChip(title: "Filter", systemImage: "plus")
      }
      .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden)
      .accessibilityLabel("Filter by project")
      .accessibilityIdentifier("chats-project-filter")
    }
  }

  /// The active source's connection progress, shown as its own row above the list so it never
  /// hides the cloud chats below it. First connections show progress; later reconnects only
  /// surface once they become a problem.
  private var showsConnectionBanner: Bool {
    !workspace.anotherComputerConnected
      && (workspace.connectionIssue || workspace.connectionNoticeVisible
        || workspace.showsLinkInterruption)
  }

  // MARK: Ask

  private var askField: some View {
    let canSend = !ask.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    return HStack(spacing: 4) {
      Menu {
        Button("New chat", systemImage: "square.and.pencil") { newChat(ask) }
        if workspace.account.signedIn {
          Button("New cloud chat", systemImage: "cloud") { newCloudChat() }
        }
      } label: {
        Image(systemName: "plus").font(.system(size: 17, weight: .medium))
          .foregroundStyle(.primary).frame(width: 34, height: 34)
          .background(Color.primary.opacity(0.07), in: Circle())
          .frame(width: 44, height: 44).contentShape(Rectangle())
      }
      .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden)
      .accessibilityLabel("New chat options")
      TextField("Ask anything", text: $ask)
        .font(.system(size: 17)).focused($askFocused).submitLabel(.send)
        .onSubmit { submitAsk() }
        .accessibilityIdentifier("ask-anything")
      if canSend {
        Button(action: submitAsk) {
          ComposerSendGlyph(symbol: "arrow.up", enabled: true, busy: false)
        }
        .buttonStyle(.plain).accessibilityLabel("Start chat")
      }
    }
    .padding(.leading, 2).padding(.trailing, canSend ? 2 : 14)
    .frame(minHeight: 48)
    .composerGlass(radius: 24)
    .composerDrop(enabled: { hasPlaceToWork && !NewChatDraft.shared.addingFiles }) { load in
      NewChatDraft.shared.add(load)
      submitAsk()
    }
    // iPad's ask field runs the width of the list, like the rows above it.
    .frame(maxWidth: tablet ? .infinity : 640).frame(maxWidth: .infinity)
    .padding(.horizontal, tablet ? 24 : 12).padding(.bottom, 6).padding(.top, 4)
  }

  private func submitAsk() {
    let text = ask
    ask = ""
    askFocused = false
    newChat(text)
  }

  // MARK: Empty

  /// A computer or Zuse Cloud is open, so a new chat is one message away.
  private var hasPlaceToWork: Bool {
    workspace.isCloudActive || workspace.connectionState == "Connected"
      || (workspace.connectionState == "Preview · offline" && !workspace.listedProjects.isEmpty)
  }

  @ViewBuilder private var emptyState: some View {
    if view == .archived {
      InternsEmptyState(
        symbol: "archivebox", title: "No archived chats",
        detail: "Chats you archive show up here, ready to restore.")
    } else if case .project(let name) = view {
      InternsEmptyState(
        symbol: "folder", title: "No chats in \(name)",
        detail: "Start one from the field below.")
    } else if !showsConnectionBanner && hasPlaceToWork {
      InternsEmptyState(
        symbol: "bubble.left.and.bubble.right", title: "No chats yet",
        detail:
          "Ask anything below to start one. Chats you start on your computer show up here too."
      )
    } else if !showsConnectionBanner {
      InternsEmptyState(
        symbol: "bubble.left.and.bubble.right", title: "No chats yet",
        detail: workspace.account.signedIn
          ? "Ask anything below, or connect a computer to see its chats."
          : "Connect a computer or sign in for cloud chats."
      ) {
        VStack(spacing: 10) {
          if !workspace.account.signedIn {
            Button {
              signingIn = true
              Task {
                defer { signingIn = false }
                do { try await workspace.signIn() } catch {
                  workspace.error = error.localizedDescription
                }
              }
            } label: {
              Text(signingIn ? "Signing In…" : "Sign In").frame(maxWidth: 260)
            }
            .brandProminentButton().disabled(signingIn)
          }
          if let computer = workspace.recentComputer,
            workspace.isCloudActive || workspace.rpc == nil
          {
            Button {
              workspace.openRemote(computer)
            } label: {
              Label("Reconnect to \(computer.displayName)", systemImage: "arrow.clockwise")
                .lineLimit(1).frame(maxWidth: 300)
            }
            .buttonStyle(.bordered)
          } else if workspace.savedConnections.isEmpty && workspace.environments.isEmpty {
            Button(action: connect) {
              Label("Add computer", systemImage: "desktopcomputer").frame(maxWidth: 260)
            }
            .buttonStyle(.bordered)
          }
        }
        .controlSize(.large).buttonBorderShape(.capsule)
      }
    }
  }

  // MARK: New chat in a project

  /// The header's compose button: a new chat in that project. A project the open computer lists
  /// opens the new chat page with it picked; otherwise a section with cloud chats opens cloud
  /// launch. Archived lists, and projects with neither, get no button.
  private func compose(_ section: ChatListSection) -> (() -> Void)? {
    guard view != .archived else { return nil }
    if let id = section.localProjectID,
      workspace.listedProjects.contains(where: { $0.id == id })
    {
      return { if workspace.chooseProject(id) { newChat("") } }
    }
    return section.hasCloudChats && workspace.account.signedIn ? newCloudChat : nil
  }

  // MARK: Cloud

  /// A cloud chat is an ordinary chat in its project; the cloud beside its age says where it runs.
  private func cloudRow(_ chat: CloudChat, row: ChatListRow) -> some View {
    let busy = workspace.cloudRequestsBusy.contains(chat.workspaceId)
    let pending = workspace.pendingCloudActions[chat.workspaceId]
    let status = pending.map { $0.title + " pending" }
    return Button {
      if let pending {
        requestCloudAction(chat, action: pending)
      } else {
        workspace.openCloud(chat)
      }
    } label: {
      CompactChatRow(
        title: row.title, trailing: row.trailing(status: status),
        emphasized: row.activeStatus(status) != nil, place: .cloud(online: row.online)
      ) {
        if busy {
          ProgressView().controlSize(.mini)
        } else {
          BranchLead(info: .null)
        }
      } accessory: {
        EmptyView()
      }
    }
    .buttonStyle(.plain)
    .disabled(busy)
    .accessibilityElement(children: .combine)
    .accessibilityLabel(
      ([row.title, "Zuse Cloud"] + [row.branch, row.trailing(status: status)].compactMap { $0 })
        .filter { !$0.isEmpty }.joined(separator: ", ")
    )
    .chatsRow(minHeight: ChatsMetrics.rowHeight(tablet))
    .contextMenu { cloudActions(chat) }
    .swipeActions { cloudActions(chat) }
  }
  @ViewBuilder private func cloudActions(_ chat: CloudChat) -> some View {
    if let pending = workspace.pendingCloudActions[chat.workspaceId] {
      Button("Retry " + pending.title.lowercased() + " request", systemImage: "arrow.clockwise") {
        requestCloudAction(chat, action: pending)
      }.disabled(workspace.cloudRequestsBusy.contains(chat.workspaceId))
    } else {
      ForEach(chat.availableActions, id: \.rawValue) { action in
        Button(role: action == .archive ? .destructive : nil) {
          requestCloudAction(chat, action: action)
        } label: {
          Label(action.title, systemImage: action.symbol)
        }
        .disabled(workspace.cloudRequestsBusy.contains(chat.workspaceId))
      }
    }
  }
  private func requestCloudAction(_ chat: CloudChat, action: CloudWorkspaceAction) {
    if action.stopsWork {
      cloudConfirmation = CloudActionSelection(chat: chat, action: action)
    } else {
      Task { await workspace.controlCloud(chat, action: action) }
    }
  }
  private func restoring(_ row: ChatListRow, chat: CloudChat?) -> Bool {
    if let chat { return workspace.cloudRequestsBusy.contains(chat.workspaceId) }
    return workspace.restoringChats.contains(row.chatID)
  }
  /// Restores an archived chat where it lives, then opens it when asked.
  private func restore(_ row: ChatListRow, open: Bool) {
    Task {
      if row.isCloud {
        guard let chat = workspace.cloudChats.first(where: { Self.key($0) == row.id }),
          await workspace.controlCloud(chat, action: .unarchive), open
        else { return }
        view = .all
        // A workspace still coming back from the archive opens once it is ready.
        if let fresh = workspace.cloudChats.first(where: { $0.id == chat.id }), !fresh.isArchived {
          workspace.openCloud(fresh)
        }
      } else {
        guard let session = workspace.listedArchivedSessions.first(where: { $0.id == row.chatID }),
          await workspace.restoreChat(session), open
        else { return }
        view = .all
        selection = workspace.listedSessions.first { $0.id == session.id } ?? session
      }
    }
  }
}

// MARK: - Rows

/// Sizes shared by the Chats list's compact rows.
enum ChatsMetrics {
  static func rowHeight(_ tablet: Bool) -> CGFloat { tablet ? 44 : 40 }
  /// Extra inset past the list's own margin, so headings and rows don't hug the edge.
  static let indent: CGFloat = 4
  /// The project picture, and the slot each row's leading glyph sits in under it.
  static let avatar: CGFloat = 22
  /// Between the picture (or a row's glyph) and the text, so titles line up with the name.
  static let gap: CGFloat = 10
}

/// Where a chat runs, marked beside its age like the desktop sidebar's rows.
enum ChatPlace: Equatable {
  case computer
  /// Zuse Cloud; `online` while its cloud computer is up.
  case cloud(online: Bool)
}

/// The dithered monitor or cloud beside a row's age.
private struct ChatPlaceMark: View {
  let place: ChatPlace
  var body: some View {
    switch place {
    case .computer:
      DitherGlyph(solid: DitherMonitor.solid, faint: DitherMonitor.faint, size: 14)
        .foregroundStyle(.tertiary)
        .accessibilityElement().accessibilityLabel("Runs on your computer")
    case .cloud(let online):
      DitherGlyph(solid: DitherCloud.solid, faint: DitherCloud.faint, size: 14)
        .foregroundStyle(online ? AnyShapeStyle(Color.green) : AnyShapeStyle(.tertiary))
        .accessibilityElement().accessibilityLabel("Zuse Cloud")
    }
  }
}

/// The glyph at the start of a row, under the project's picture: the chat's branch, coloured
/// by its pull request when it has one.
struct BranchLead: View {
  let info: JSONValue
  var dimmed = false
  var body: some View {
    GitStatusGlyph(info: info).scaleEffect(0.8)
      .opacity(dimmed ? 0.45 : info["number"].int == nil ? 0.6 : 1)
      .accessibilityHidden(info["number"].int == nil)
  }
}

/// A project's picture: its repository owner's GitHub picture, rounded like the desktop's, or
/// a folder (a cloud for a Zuse Cloud repository) when there is none or it can't load.
struct ProjectAvatar: View {
  let url: URL?
  let cloud: Bool
  var size: CGFloat = ChatsMetrics.avatar
  private var store: AccountPictureStore { .projects }
  var body: some View {
    let shape = RoundedRectangle(cornerRadius: size * 0.22, style: .continuous)
    ZStack {
      if let url, let image = store.images[url] {
        Image(nativeImage: image).resizable().scaledToFill()
          .frame(width: size, height: size).clipShape(shape)
          .overlay { shape.strokeBorder(Color.primary.opacity(0.1), lineWidth: 0.5) }
      } else if cloud {
        DitherCloudIcon(size: 16)
      } else {
        Image(systemName: "folder").font(.system(size: 14, weight: .medium))
          .foregroundStyle(.secondary)
      }
    }
    .frame(width: size, height: size)
    .task(id: url) { if let url { await store.load(url) } }
    .accessibilityHidden(true)
  }
}

/// A project's header over its chats: its picture, its name and a chevron. Tapping folds the
/// section; the trailing button starts a new chat in the project.
private struct ChatsSectionHeader: View {
  let id: String
  let title: String
  let avatar: URL?
  /// A Zuse Cloud repository with no project on the computer.
  let cloud: Bool
  /// The one computer these chats are on, when the list mixes several.
  let computer: ComputerConnection?
  let folded: Bool
  /// The first section sits right under the filter chips; later ones leave a gap above.
  let first: Bool
  let compose: (() -> Void)?
  let toggle: () -> Void
  @Environment(\.tabletLists) private var tablet
  var body: some View {
    HStack(spacing: 0) {
      Button(action: toggle) {
        HStack(spacing: ChatsMetrics.gap) {
          ProjectAvatar(url: avatar, cloud: cloud)
          Text(title).font(.system(size: tablet ? 16 : 15, weight: .medium))
            .foregroundStyle(.primary.opacity(0.88)).lineLimit(1)
          if let computer { ComputerLabel(computer: computer) }
          Image(systemName: "chevron.down").font(.system(size: 10, weight: .semibold))
            .foregroundStyle(.tertiary)
            .rotationEffect(.degrees(folded ? -90 : 0))
          Spacer(minLength: 8)
        }
        .frame(maxHeight: .infinity)
        .contentShape(Rectangle())
      }
      .buttonStyle(.plain)
      .accessibilityLabel(cloud ? title + ", Zuse Cloud" : title)
      .accessibilityValue(folded ? "Collapsed" : "Expanded")
      .accessibilityHint(folded ? "Shows this project's chats" : "Hides this project's chats")
      .accessibilityAddTraits(.isHeader)
      .accessibilityIdentifier("chats-section-" + id)
      if let compose {
        Button(action: compose) {
          Image(systemName: "square.and.pencil").font(.system(size: 15, weight: .regular))
            .foregroundStyle(.secondary)
            .frame(width: 40, height: 36, alignment: .trailing)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("New chat in \(title)")
        .accessibilityIdentifier("chats-section-new-" + id)
      }
    }
    // The same height with or without the compose button, so sections line up.
    .frame(minHeight: 36)
    .padding(.leading, ChatsMetrics.indent)
    .padding(.top, first ? 0 : 14)
    .chatsRow(minHeight: 0)
  }
}

/// Which computer chats are on, where several are listed, and whether it is out of reach.
private struct ComputerLabel: View {
  let computer: ComputerConnection
  var body: some View {
    Text(computer.shortName + (computer.status == .unreachable ? " · offline" : ""))
      .font(.system(size: 12)).lineLimit(1).foregroundStyle(.tertiary)
      .accessibilityIdentifier("chat-computer")
  }
}

/// "Show N more" under a section's first chats, or "Show less" once it is open.
private struct ChatsShowMoreRow: View {
  let id: String
  let title: String
  let expanded: Bool
  let action: () -> Void
  var body: some View {
    Button(action: action) {
      HStack(spacing: 5) {
        Text(title).font(.system(size: 13, weight: .medium))
        Image(systemName: expanded ? "chevron.up" : "chevron.down")
          .font(.system(size: 9, weight: .bold))
        Spacer(minLength: 0)
      }
      .foregroundStyle(.secondary)
      .frame(maxHeight: .infinity)
      // Under the chats' titles, like the desktop's "Show more".
      .padding(.leading, ChatsMetrics.indent + ChatsMetrics.avatar + ChatsMetrics.gap)
      .contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .accessibilityIdentifier("chats-show-more-" + id)
    .chatsRow(minHeight: 34)
  }
}

/// One chat as a single compact line, like the desktop sidebar's rows under a project: a glyph
/// under the project's picture, the title, then where it runs and a short label (how long ago
/// it was active, or a state worth knowing like "Paused").
struct CompactChatRow<Lead: View, Accessory: View>: View {
  let title: String
  var trailing: String = ""
  /// The trailing label is a state rather than an age, so it reads a little stronger.
  var emphasized = false
  var dimmed = false
  var place: ChatPlace? = nil
  /// What the chat is doing, shown in place of `trailing`.
  var status: InternRunStatus? = nil
  @ViewBuilder var lead: Lead
  @ViewBuilder var accessory: Accessory
  @Environment(\.tabletLists) private var tablet
  var body: some View {
    HStack(spacing: 0) {
      lead.frame(width: ChatsMetrics.avatar, height: ChatsMetrics.avatar)
        .padding(.trailing, ChatsMetrics.gap)
      Text(title).font(.system(size: tablet ? 16 : 15.5))
        .foregroundStyle(
          dimmed ? AnyShapeStyle(.secondary) : AnyShapeStyle(.primary.opacity(0.92))
        )
        .lineLimit(1)
        .frame(maxWidth: tablet ? TabletMeasure.line : nil, alignment: .leading)
      Spacer(minLength: 8)
      HStack(spacing: 6) {
        accessory
        if let place { ChatPlaceMark(place: place) }
        if let status {
          ChatRunMark(status: status)
        } else if !trailing.isEmpty {
          Text(trailing).font(.system(size: 12.5)).monospacedDigit().lineLimit(1)
            .foregroundStyle(emphasized ? AnyShapeStyle(.secondary) : AnyShapeStyle(.tertiary))
        }
      }
      .layoutPriority(1)
    }
    .padding(.leading, ChatsMetrics.indent)
    .frame(maxHeight: .infinity)
    .contentShape(Rectangle())
  }
}

/// A chat row: where it runs, its title, then its project and age.
struct ChatRowLabel<Leading: View, Trailing: View>: View {
  let title: String
  var meta: String = ""
  var dimmed = false
  @ViewBuilder let leading: Leading
  @ViewBuilder var trailing: Trailing
  /// iPad's full-width lists: a roomier title kept to a readable measure.
  @Environment(\.tabletLists) private var tablet
  var body: some View {
    HStack(alignment: .firstTextBaseline, spacing: tablet ? 14 : 11) {
      leading.frame(width: 18, height: 18).alignmentGuide(.firstTextBaseline) { $0[.bottom] - 3 }
      VStack(alignment: .leading, spacing: tablet ? 3 : 2) {
        Text(title).font(.system(size: tablet ? 17 : 16))
          .foregroundStyle(
            dimmed ? AnyShapeStyle(.secondary) : AnyShapeStyle(.primary.opacity(0.92))
          )
          .lineLimit(1)
          .frame(maxWidth: tablet ? TabletMeasure.line : nil, alignment: .leading)
        if !meta.isEmpty {
          Text(meta).font(.system(size: 13)).foregroundStyle(.secondary).lineLimit(1)
        }
      }
      Spacer(minLength: 6)
      trailing
    }
    .padding(.vertical, tablet ? 9 : 7).contentShape(Rectangle())
  }
}

extension ChatRowLabel where Trailing == EmptyView {
  init(
    title: String, meta: String = "", dimmed: Bool = false, @ViewBuilder leading: () -> Leading
  ) {
    self.init(title: title, meta: meta, dimmed: dimmed, leading: leading, trailing: { EmptyView() })
  }
}

private struct SessionListRow: View {
  let workspace: WorkspaceModel
  let session: SessionRow
  /// The chat's place in the list, for its age; the section header names the project.
  let row: ChatListRow
  /// The computer it is on, when the list mixes several.
  let computer: ComputerConnection?
  var selected = false
  @Environment(\.tabletLists) private var tablet
  private var context: String {
    (workspace.operationScope ?? "") + workspace.connectionState
      + workspace.account.generation.uuidString
  }
  var body: some View {
    let info = workspace.gitState(for: session)
    // A hidden link keeps split-view selection while omitting the disclosure chevron.
    ZStack {
      NavigationLink(value: session) { EmptyView() }.opacity(0)
      CompactChatRow(
        title: session.title.isEmpty ? "New chat" : session.title, trailing: row.trailing(),
        place: .computer, status: workspace.runStatus(of: session.id)
      ) {
        BranchLead(info: info)
      } accessory: {
        if let computer { ComputerLabel(computer: computer) }
        if let number = info["number"].int {
          Text("#\(number)").font(.system(size: 12)).monospacedDigit()
            .foregroundStyle(.secondary)
            .accessibilityIdentifier("git-status-\(session.id)")
        }
      }
    }
    .chatsRow(minHeight: ChatsMetrics.rowHeight(tablet), selected: selected)
    .task(id: context) {
      workspace.requestGitState(session)
      while !Task.isCancelled && workspace.connectionState == "Connected" {
        do { try await Task.sleep(for: .seconds(60)) } catch { return }
        workspace.requestGitState(session, refresh: true)
      }
    }
    .contextMenu {
      if let value = info["url"].string, let url = URL(string: value), url.scheme == "https" {
        Link(destination: url) {
          Label("Open pull request", systemImage: "arrow.up.right.square")
        }
      }
      Button("Copy title", systemImage: "doc.on.doc") { NativePlatform.copy(session.title) }
      Button("Archive", systemImage: "archivebox") {
        Task { await workspace.archiveChat(session) }
      }
    }
  }
}

/// An archived chat: quieter, and tapping offers to bring it back rather than opening it.
struct ArchivedChatRow: View {
  let title: String
  let cloud: Bool
  var project: String? = nil
  /// Replaces the project-and-place line, for lists whose sections already name the project.
  var meta: String? = nil
  /// Draws the chat as one compact line ending in this label (`CompactChatRow`), for lists whose
  /// sections already name the project.
  var trailing: String? = nil
  /// The compact line marks where the chat runs beside its age, for lists that mix places.
  var marksPlace = false
  let busy: Bool
  let restore: (Bool) -> Void
  var body: some View {
    Menu {
      Button("Restore and open", systemImage: "arrow.up.bin") { restore(true) }
      Button("Restore", systemImage: "arrow.uturn.backward") { restore(false) }
    } label: {
      if let trailing {
        CompactChatRow(
          title: title, trailing: busy ? "" : trailing, dimmed: true,
          place: marksPlace ? (cloud ? .cloud(online: false) : .computer) : nil
        ) {
          if busy {
            ProgressView().controlSize(.mini)
          } else {
            BranchLead(info: .null, dimmed: true)
          }
        } accessory: {
          EmptyView()
        }
      } else {
        ChatRowLabel(
          title: title,
          meta: meta
            ?? [project, cloud ? "Cloud" : nil, "Archived"].compactMap { $0 }.joined(
              separator: " · "), dimmed: true
        ) {
          if busy {
            ProgressView().controlSize(.mini)
          } else if cloud {
            DitherCloudIcon()
          } else {
            Image(systemName: "archivebox").font(.system(size: 14)).foregroundStyle(.secondary)
          }
        }
      }
    }
    .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden)
    .disabled(busy)
    .accessibilityLabel(title + ", archived" + (cloud ? ", Zuse Cloud" : ""))
    .accessibilityHint("Shows restore options")
  }
}

/// The dithered cloud that marks Zuse Cloud chats, drawn from the shared icon's cells.
struct DitherCloudIcon: View {
  var size: CGFloat = 16
  var body: some View {
    DitherGlyph(solid: DitherCloud.solid, faint: DitherCloud.faint, size: size)
      .foregroundStyle(.secondary)
      .accessibilityElement()
      .accessibilityLabel("Zuse Cloud")
  }
}

/// One of the desktop's dithered icons, drawn from its cells on a 16x16 grid in the current
/// foreground style.
struct DitherGlyph: View {
  let solid: [DitherCloud.Cell]
  let faint: [DitherCloud.Cell]
  var size: CGFloat = 16
  var body: some View {
    Canvas { context, canvas in
      let cell = canvas.width / CGFloat(DitherCloud.gridSize)
      func path(_ cells: [DitherCloud.Cell]) -> Path {
        var path = Path()
        for item in cells {
          path.addRect(
            CGRect(
              x: CGFloat(item.x) * cell, y: CGFloat(item.y) * cell,
              width: CGFloat(item.width) * cell, height: cell))
        }
        return path
      }
      context.fill(path(solid), with: .foreground)
      context.opacity = DitherCloud.faintOpacity
      context.fill(path(faint), with: .foreground)
    }
    .frame(width: size, height: size)
  }
}

struct GitStatusGlyph: View {
  let info: JSONValue
  private var color: Color {
    if info["checks"].string == "failure" || info["mergeable"].string == "conflicting" {
      return .red
    }
    switch info["state"].string {
    case "merged": return .purple
    case "open": return info["isDraft"].bool ? .secondary : .green
    case "closed": return .red
    default: return .secondary
    }
  }
  var body: some View {
    GitBranchShape(pullRequest: info["number"].int != nil, merged: info["state"].string == "merged")
      .stroke(color, style: StrokeStyle(lineWidth: 1.35, lineCap: .round, lineJoin: .round))
      .frame(width: 16, height: 16)
      .accessibilityLabel(
        info["number"].int.map { "Pull request #\($0), " + (info["state"].string ?? "") }
          ?? "Git branch")
  }
}
private struct GitBranchShape: Shape {
  let pullRequest: Bool
  let merged: Bool
  func path(in rect: CGRect) -> Path {
    var p = Path()
    p.addEllipse(in: CGRect(x: 1, y: 1, width: 4, height: 4))
    p.addEllipse(in: CGRect(x: 1, y: 11, width: 4, height: 4))
    p.move(to: CGPoint(x: 3, y: 5))
    p.addLine(to: CGPoint(x: 3, y: 11))
    p.addEllipse(in: CGRect(x: 11, y: pullRequest ? 11 : 1, width: 4, height: 4))
    p.move(to: CGPoint(x: 13, y: pullRequest ? 11 : 5))
    if pullRequest && !merged {
      p.addLine(to: CGPoint(x: 13, y: 5))
      p.addQuadCurve(to: CGPoint(x: 8, y: 2), control: CGPoint(x: 13, y: 2))
    } else {
      p.addQuadCurve(to: CGPoint(x: 3, y: 9), control: CGPoint(x: 13, y: 9))
    }
    return p
  }
}

/// Connecting progress, or why the computer can't be reached, with a retry.
struct ConnectionBanner: View {
  let workspace: WorkspaceModel
  /// Opens pairing, offered when the computer's saved address no longer answers.
  var pairAgain: (() -> Void)?
  private var connecting: Bool { !workspace.connectionIssue }
  var body: some View {
    HStack(alignment: .top, spacing: 10) {
      Group {
        if connecting {
          ProgressView().controlSize(.small)
        } else {
          Image(systemName: "wifi.exclamationmark").foregroundStyle(.orange)
        }
      }.frame(width: 20, height: 20)
      VStack(alignment: .leading, spacing: 2) {
        Text(
          connecting
            ? workspace.connectedComputer.map { "Connecting to \($0)…" } ?? "Connecting…"
            : "Can’t reach \(workspace.connectedComputer ?? "your computer")"
        ).font(.subheadline.weight(.semibold)).lineLimit(1)
        if let problem = workspace.connectionProblem, !connecting {
          Text(problem).font(.footnote).foregroundStyle(.secondary).lineLimit(3)
            .textSelection(.enabled)
        }
      }
      Spacer(minLength: 4)
      if !connecting {
        VStack(alignment: .trailing, spacing: 8) {
          if workspace.pairingAgainHelps, let pairAgain {
            Button("Pair again", action: pairAgain).font(.subheadline.weight(.semibold))
              .buttonStyle(.borderless).tint(AppTheme.accent)
              .accessibilityIdentifier("connection-pair-again")
          }
          Button("Retry") { workspace.retry() }.font(.subheadline.weight(.medium))
            .buttonStyle(.borderless)
            .tint(workspace.pairingAgainHelps ? .secondary : AppTheme.accent)
        }
      }
    }
    .padding(12).frame(maxWidth: .infinity, alignment: .leading)
    .background(AppTheme.card, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
  }
}

private struct ChatsNotice: View {
  let text: String
  let icon: String
  var body: some View {
    Label(text, systemImage: icon).font(.footnote).foregroundStyle(.secondary)
      .chatsRow(minHeight: 32)
  }
}

extension View {
  /// Row metrics for the Chats list.
  func chatsRow(minHeight: CGFloat = 44, selected: Bool = false) -> some View {
    frame(minHeight: minHeight)
      .listRowInsets(EdgeInsets(top: 0, leading: 16, bottom: 0, trailing: 16))
      .listRowSeparator(.hidden).listRowBackground(SelectedRowBackground(selected: selected))
  }
}

extension View {
  /// Pins controls under the navigation bar, inside its scroll edge effect where available.
  @ViewBuilder func topBar<Bar: View>(@ViewBuilder _ bar: () -> Bar) -> some View {
    if #available(iOS 26, macOS 26, *) {
      safeAreaBar(edge: .top, spacing: 0, content: bar)
    } else {
      safeAreaInset(edge: .top, spacing: 0) { bar().background(AppTheme.surface) }
    }
  }
}
