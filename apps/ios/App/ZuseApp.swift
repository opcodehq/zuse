import SwiftUI
import UniformTypeIdentifiers
import ZuseCore
import ZuseProgress
import ZuseShare

@main struct ZuseApp: App {
  @State private var workspace = WorkspaceModel()
  @AppStorage("native.appearance") private var appearance = "system"
  #if os(iOS)
    @UIApplicationDelegateAdaptor private var pushes: Pushes
  #endif
  init() {
    #if os(iOS)
      HangReports.shared.start()
    #endif
    if let supportDir = FileManager.default.urls(
      for: .applicationSupportDirectory, in: .userDomainMask
    ).first {
      TailnetManager.shared.restoreIfEnabled(
        stateDirectory: supportDir.appendingPathComponent("zuse-tailscale").path)
    }
  }
  var body: some Scene {
    WindowGroup {
      WorkspaceView(workspace: workspace).tint(AppTheme.accent)
        .background { ChatMarkdownWarmUp() }
        .background(AppTheme.surface.ignoresSafeArea())
        .preferredColorScheme(appearance == "dark" ? .dark : appearance == "light" ? .light : nil)
        .nativeWindowMinimum()
    }
    #if os(macOS)
      .defaultSize(width: 1120, height: 760)
      .commands {
        CommandGroup(replacing: .newItem) {
          Button("New Chat") { NotificationCenter.default.post(name: .nativeNewChat, object: nil) }
          .keyboardShortcut("n")
          Button("New Cloud Chat") {
            NotificationCenter.default.post(name: .nativeNewCloudChat, object: nil)
          }
          .keyboardShortcut("n", modifiers: [.command, .shift])
        }
        CommandGroup(replacing: .appSettings) {
          Button("Settings…") {
            NotificationCenter.default.post(name: .nativeSettings, object: nil)
          }.keyboardShortcut(",")
        }
      }
    #endif
  }
}

struct WorkspaceView: View {
  @Bindable var workspace: WorkspaceModel
  @State private var linkedInvitation: String?
  /// A chat opened from the lock screen or a widget, until the lists have it.
  @State private var linkedChat: String?
  /// It was opened to answer it.
  @State private var linkedChatWaits = false
  @State private var addingToMessage = false
  @State private var choosingModel = false
  @State private var choosingReasoning = false
  /// Writing stopped for a picker: the composer stays open, and the keyboard comes back after it.
  @State private var typingPaused = false
  @State private var connectionMethod: ConnectionMethod?
  @State private var showDiff = false
  @State private var newChat: NewChatRoute?
  @State private var showProject = false
  @State private var showComputers = false
  @State private var modelCatalog: [ModelProvider] = []
  /// The computer can change a chat's agent, and its model mid-turn.
  @State private var switchesAgents = false
  @State private var branchName: String?
  @State private var dictation = Dictation()
  #if os(iOS)
    /// Kept out of this view's own state, where the keyboard coming up would redraw the whole app.
    @State private var composerFocus = ComposerFocus()
    private var composerFocused: Bool {
      get { composerFocus.active }
      nonmutating set { if composerFocus.active != newValue { composerFocus.active = newValue } }
    }
  #else
    @FocusState private var composerFocused: Bool
  #endif
  @SceneStorage("native.tab") private var tab: AppTab = .chats
  /// The Pull requests tab's stack, and a pull request opened from a link elsewhere.
  @State private var pullRequestPath: [PullRequestRoute] = []
  @State private var linkedPullRequest: PullRequestLink?
  @State private var linkedPullRequestPath: [PullRequestRoute] = []
  /// The open chat's pull request, shown beside its branch in the header.
  @State private var chatPullRequest: PullRequestCheckoutSummary?
  /// Each chat's opened panes.
  @State private var panes = ChatPaneStore()
  @Environment(\.openURL) private var openURL
  /// The Chats tab: its list selection, its columns and the new chat page.
  @State private var selection: SessionRow?
  @State private var chatsColumn: NavigationSplitViewColumn = .sidebar
  @State private var chatsVisibility: NavigationSplitViewVisibility = .all
  @State private var visibilityBeforeNewChat: NavigationSplitViewVisibility = .all
  /// The Interns tab: the Intern open in its detail column and the pages pushed in it.
  @State private var internRoute: String?
  @State private var internPath: [InternRoute] = []
  @State private var internsColumn: NavigationSplitViewColumn = .sidebar
  @State private var morePath = NavigationPath()
  @State private var searchPath: [InternRoute] = []
  @State private var searchText = ""
  /// Where iPad's search close button returns to.
  @State private var tabBeforeSearch: AppTab = .chats
  @State private var chatActions: ChatActionsTarget?
  /// The wide layout: the sidebar's place, the Intern overview inspector, the open issue
  /// stack and the open settings page.
  @State private var section: ShellSection?
  @State private var internInspector = false
  @State private var issuePath: [InternRoute] = []
  @State private var settingsPage: MoreRoute?
  @Environment(\.scenePhase) private var scenePhase
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  #if os(iOS)
    @Environment(\.horizontalSizeClass) private var sizeClass
  #endif
  /// Lists push their pages over themselves: compact widths, and iPad, whose lists fill the
  /// window.
  private var isCompact: Bool {
    #if os(iOS)
      sizeClass == .compact || usesTabletShell
    #else
      false
    #endif
  }
  /// Mac, and the widest iPhones in landscape, use the sidebar shell.
  private var usesRegularShell: Bool {
    #if os(iOS)
      sizeClass == .regular && UIDevice.current.userInterfaceIdiom != .pad
    #else
      true
    #endif
  }
  /// iPad at full or wide split widths: full-width lists under a compact floating tab bar
  /// (`TabletShell`). Narrow iPad windows use the iPhone tabs.
  private var usesTabletShell: Bool {
    #if os(iOS)
      sizeClass == .regular && UIDevice.current.userInterfaceIdiom == .pad
    #else
      false
    #endif
  }
  private struct NewChatRoute: Equatable {
    let id = UUID()
    let cloud: Bool
    var prompt = ""
    /// Opened to write straight away, so the composer takes the keyboard.
    var focus = false
  }
  /// New chat is a page in the Chats tab's detail column: pushed on iPhone, full width elsewhere.
  private func openNewChat(cloud: Bool, prompt: String = "", focus: Bool = false) {
    newChat = NewChatRoute(cloud: cloud, prompt: prompt, focus: focus)
    tab = .chats
    section = .chats
    chatsColumn = .detail
    if !isCompact && chatsVisibility != .detailOnly {
      visibilityBeforeNewChat = chatsVisibility
      chatsVisibility = .detailOnly
    }
  }
  private func closeNewChat() {
    newChat = nil
    if !isCompact { chatsVisibility = visibilityBeforeNewChat }
  }
  private func openIntern(_ id: String) {
    tab = .interns
    if internRoute != id { internPath = [] }
    internRoute = id
    section = .intern(id)
    internsColumn = .detail
  }
  private func closeIntern() {
    internRoute = nil
    internPath = []
    if isCompact { internsColumn = .sidebar }
  }
  /// Shows an ordinary chat in the Chats tab.
  private func openChat(_ session: SessionRow) {
    if newChat != nil { closeNewChat() }
    tab = .chats
    section = .chats
    let chat = workspace.chat(of: session)
    // A further session opens as its pane.
    if chat.id != session.id {
      panes.open(chat.id, .session, target: session.id, title: session.title)
      panes.setOverview(chat.id, false)
    }
    selection = chat
    chatsColumn = .detail
  }
  /// Opens the chat a share was picked for.
  private func openSharedChat(_ chat: Sharing.Chat) { open(chat.place) }
  private func open(_ place: Sharing.Chat.Place) {
    switch place {
    case .computer(let session): openChat(session)
    case .cloud(let chat):
      tab = .chats
      section = .chats
      workspace.openCloud(chat)
    }
  }
  /// Where a link leads once that is known. A chat that waits for an answer the lead has ready
  /// opens on the lead's card.
  private func linkedPlace(_ id: String) -> Sharing.Chat.Place? {
    guard let place = workspace.linkedChat(id) else { return nil }
    guard linkedChatWaits, case .computer = place else { return place }
    if workspace.leadCard(for: id) != nil { return workspace.leadChat.map { .computer($0) } }
    return workspace.lead.loaded ? place : nil
  }
  private func closeSheets() {
    addingToMessage = false
    connectionMethod = nil
    showProject = false
    showComputers = false
    showDiff = false
    chatActions = nil
    linkedPullRequest = nil
    NewChatDraft.shared.sheet = nil
  }
  /// Leaves the chat open in the Chats tab, back to its list.
  private func closeChat() {
    selection = nil
    if isCompact { chatsColumn = .sidebar }
  }
  /// Pushes an Intern page onto the stack of the tab on screen.
  private func push(_ route: InternRoute) {
    if usesRegularShell {
      // The wide layout shows an Intern's overview beside its conversation.
      if case .overview(let id) = route {
        if internRoute != id { openIntern(id) }
        withAnimation(.snappy) { internInspector = true }
      } else {
        internPath.append(route)
      }
      return
    }
    switch tab {
    case .more: morePath.append(route)
    case .search: searchPath.append(route)
    default: internPath.append(route)
    }
  }
  private var needsYouCount: Int {
    workspace.interns.interns.filter { $0.status != .archived }.reduce(0) {
      $0 + $1.needsYouCount
    }
  }
  var body: some View {
    presentedWorkspace
      .alert(
        "Something needs attention",
        isPresented: errorPresented
      ) {
        Button("OK") { workspace.error = nil }
      } message: {
        Text(workspace.error ?? "")
      }
      .onOpenURL { url in
        if url == ShareInbox.link { return workspace.sharing.refresh() }
        if let chat = ChatLink.chat(in: url) {
          linkedChatWaits = ChatLink.waits(in: url)
          linkedChat = chat
          return
        }
        #if os(iOS)
          if let link = workspace.homeWidgets.link(in: url) { return openURL(link) }
        #endif
        if let invitation = PairingDeepLink.invitation(from: url) { linkedInvitation = invitation }
      }
      .confirmationDialog(
        "Add this computer?",
        isPresented: Binding(
          get: { linkedInvitation != nil }, set: { if !$0 { linkedInvitation = nil } }),
        titleVisibility: .visible
      ) {
        if let invitation = linkedInvitation {
          Button("Add computer") {
            linkedInvitation = nil
            Task {
              do { try await workspace.pair(invitation) } catch is CancellationError {} catch {
                workspace.error = error.localizedDescription
              }
            }
          }
        }
        Button("Cancel", role: .cancel) { linkedInvitation = nil }
      } message: {
        Text(
          "Only continue if you opened this link from your own computer at "
            + PairingDeepLink.destination(linkedInvitation ?? "") + "."
        )
      }
  }
  private var errorPresented: Binding<Bool> {
    Binding(get: { workspace.error != nil }, set: { if !$0 { workspace.error = nil } })
  }
  private var presentedWorkspace: some View {
    interactiveWorkspace
      .connectionFlow($connectionMethod, workspace: workspace)
      .modifier(
        SharingHost(
          workspace: workspace, openChat: openSharedChat,
          openNewChat: { openNewChat(cloud: false, focus: true) },
          connect: { connectionMethod = .add }, clearScreen: closeSheets)
      )
      .sheet(isPresented: $showProject) { AddProjectView(workspace: workspace) }
      .sheet(isPresented: $showComputers) { ComputersSheet(workspace: workspace) }
      .sheet(item: $chatActions) { target in
        ChatActionsSheet(
          workspace: workspace, target: target,
          openProfile: {
            if case .intern(let id) = target { push(.overview(id)) }
          },
          showChanges: { showDiff = true },
          showPanes: {
            if let chat = workspace.selectedChat { togglePaneOverview(chat) }
          },
          newSession: {
            if let chat = workspace.selectedChat { paneContext(chat).newSession() }
          },
          left: {
            switch target {
            case .chat: closeChat()
            case .intern:
              if tab == .interns {
                closeIntern()
              } else if tab == .more, !morePath.isEmpty {
                morePath.removeLast()
              } else if tab == .search, !searchPath.isEmpty {
                searchPath.removeLast()
              }
            }
          })
      }
      .sheet(item: $linkedPullRequest) { link in
        PullRequestNavigator(
          store: workspace.pullRequests, entry: .detail(link), path: $linkedPullRequestPath,
          close: { linkedPullRequest = nil }
        )
        .nativeSheetSize(width: 720, height: 820)
      }
      .onChange(of: workspace.operationScope) {
        // Pull request screens act for one computer and account; close them on a switch.
        if internRoute != nil { closeIntern() }
        pullRequestPath = []
        linkedPullRequest = nil
        linkedPullRequestPath = []
      }
  }
  /// A pull request link: its own stack in a sheet, or GitHub when this computer can't show it.
  private func openPullRequestLink(_ url: String) {
    guard let link = PullRequestLink(url) else { return }
    guard workspace.pullRequests.available else {
      if let address = URL(string: link.url) { openURL(address) }
      return
    }
    linkedPullRequestPath = []
    linkedPullRequest = link
  }
  #if DEBUG
    /// `--native-preview --pr-preview` opens the sample pull request list; the detail
    /// arguments (see `PullRequestPreview`) push one sample on top of it. Without
    /// `--native-preview` (a paired computer), `--pr-preview` opens the live list and
    /// `--pr-url <link>` a live pull request.
    private func openPullRequestPreview(_ arguments: [String]) {
      guard arguments.contains(where: { $0.hasPrefix("--pr-") }) else { return }
      let sample = arguments.contains("--native-preview")
      if sample { workspace.pullRequests.loadSamplePreview() }
      guard !arguments.contains("--pr-home-preview") else { return }
      tab = .prs
      section = .pullRequests
      let live = arguments.firstIndex(of: "--pr-url").flatMap {
        arguments.indices.contains($0 + 1) ? arguments[$0 + 1] : nil
      }
      if let url = sample ? PullRequestPreview.entryURL(arguments) : live,
        let link = PullRequestLink(url)
      {
        pullRequestPath = [.detail(link)]
      }
    }
    /// Debug launches: `SIMCTL_CHILD_ZUSE_PAIR_LINK=<invitation> xcrun simctl launch …` pairs
    /// without the camera or a confirmation, then `--intern-detail-preview` opens the first Intern's overview
    /// (`--intern-chat-preview` stops at its conversation).
    private func openInternPreview(_ arguments: [String]) async {
      if let link = ProcessInfo.processInfo.environment["ZUSE_PAIR_LINK"], !link.isEmpty {
        do { try await workspace.pair(link) } catch { workspace.error = error.localizedDescription }
        for _ in 0..<80
        where workspace.interns.interns.isEmpty && arguments.contains("--intern-detail-preview") {
          try? await Task.sleep(for: .milliseconds(250))
        }
      }
      // `--open-chat=<id>` opens one chat on the paired computer.
      if let id = arguments.first(where: { $0.hasPrefix("--open-chat=") })?.dropFirst(12) {
        for _ in 0..<80 where !workspace.sessions.contains(where: { $0.id == id }) {
          try? await Task.sleep(for: .milliseconds(250))
        }
        if let session = workspace.sessions.first(where: { $0.id == id }) { openChat(session) }
        // `--show-changes` then opens its changes, as the turn's changes card does.
        if arguments.contains("--show-changes") {
          try? await Task.sleep(for: .seconds(2))
          showDiff = true
        }
        return
      }
      // `--intern-thread-preview` opens the first Intern's working thread, as the wide
      // Interns list does.
      if arguments.contains("--intern-thread-preview"), let first = workspace.interns.interns.first,
        let worker = workspace.interns.orderedThreads(first).first
      {
        openThread(first.id, worker)
        return
      }
      guard arguments.contains("--intern-detail-preview"),
        let first = workspace.interns.interns.first
      else { return }
      openIntern(first.id)
      if arguments.contains("--chat-actions-preview") {
        try? await Task.sleep(for: .milliseconds(500))
        chatActions = .intern(first.id)
      }
      if arguments.contains("--intern-chat-preview") { return }
      // Let the Intern's stack appear on its conversation before pushing the overview.
      try? await Task.sleep(for: .milliseconds(400))
      if usesRegularShell {
        internInspector = true
        // Pages open from the overview once it is on screen, as they would by hand.
        try? await Task.sleep(for: .milliseconds(600))
      } else {
        internPath = [.overview(first.id)]
      }
      if arguments.contains("--intern-issue-preview"),
        let issue = first.issues.first(where: { $0.details.status == .needsYou })
      {
        internPath.append(.issue(intern: first.id, issue: issue.id))
      } else if arguments.contains("--intern-document-preview") {
        internPath.append(.document(intern: first.id, path: "NOTES.md"))
      }
    }
    /// `--more=<issues|archived|computers|usage|appearance|account|privacy|help>` opens a More page,
    /// `--issue-detail-preview` the issue waiting on you and `--search=<text>` a search.
    private func openMorePreview(_ arguments: [String]) {
      if let value = arguments.first(where: { $0.hasPrefix("--more=") })?.dropFirst(7) {
        tab = .more
        switch value {
        case "issues": morePath.append(MoreRoute.issues)
        case "archived": morePath.append(MoreRoute.archived)
        case "computers": morePath.append(MoreRoute.computers)
        case "usage": morePath.append(MoreRoute.usage)
        case "tailscale": morePath.append(MoreRoute.tailscale)
        case "appearance": morePath.append(MoreRoute.appearance)
        case "experimental": morePath.append(MoreRoute.experimental)
        case "account": morePath.append(MoreRoute.account)
        case "workspace": morePath.append(MoreRoute.workspace)
        case "privacy": morePath.append(MoreRoute.privacy)
        #if os(iOS)
          case "progress": morePath.append(MoreRoute.progress)
          case "widgets": morePath.append(MoreRoute.widgets)
        #endif
        case "help": morePath.append(MoreRoute.help)
        default: break
        }
        switch value {
        case "issues": section = .issues
        case "computers": section = .computers
        case "usage": settingsPage = .usage
        case "tailscale": settingsPage = .tailscale
        case "account": settingsPage = .account
        case "workspace": settingsPage = .workspace
        case "appearance": settingsPage = .appearance
        case "archived": settingsPage = .archived
        case "privacy": settingsPage = .privacy
        #if os(iOS)
          case "progress": settingsPage = .progress
          case "widgets": settingsPage = .widgets
        #endif
        case "help": settingsPage = .help
        default: section = .settings
        }
        if settingsPage != nil { section = .settings }
      }
      if arguments.contains("--issue-detail-preview"),
        let intern = workspace.interns.interns.first(where: { !$0.issues.isEmpty }),
        let issue = intern.issues.first(where: { $0.details.status == .needsYou })
          ?? intern.issues.first
      {
        tab = .more
        if morePath.isEmpty { morePath.append(MoreRoute.issues) }
        morePath.append(InternRoute.issue(intern: intern.id, issue: issue.id))
        section = .issues
        issuePath = [.issue(intern: intern.id, issue: issue.id)]
      }
      if let value = arguments.first(where: { $0.hasPrefix("--search=") })?.dropFirst(9) {
        tab = .search
        searchText = String(value)
      }
    }
  #endif
  private var interactiveWorkspace: some View {
    observedWorkspace
      .sheet(isPresented: $addingToMessage) { AddToMessageSheet(add: attachFiles) }
      // Here rather than on its button, which moves as the composer opens and closes.
      .sheet(isPresented: $choosingModel, onDismiss: resumeTyping) {
        if let session = workspace.selectedSession { modelPicker(session).sheet }
      }
  }
  private var routedWorkspace: some View {
    layout
      .pullRequestLinks()
      #if os(iOS)
        .onReceive(
          NotificationCenter.default.publisher(for: UIResponder.keyboardDidHideNotification)
        ) { _ in
          composerFocused = false
        }
      #endif
      .onReceive(NotificationCenter.default.publisher(for: .nativeNewChat)) { _ in
        openNewChat(cloud: false)
      }
      .onReceive(NotificationCenter.default.publisher(for: .nativeNewCloudChat)) { _ in
        openNewChat(cloud: true)
      }
      .onReceive(NotificationCenter.default.publisher(for: .nativeSettings)) { _ in
        tab = .more
        section = .settings
      }
      .onReceive(NotificationCenter.default.publisher(for: .nativeOpenChat)) { note in
        if let session = workspace.sessions.first(where: { $0.id == note.object as? String }) {
          openChat(session)
        } else {
          workspace.error = "That chat isn’t on this computer."
        }
      }
      .onReceive(NotificationCenter.default.publisher(for: .nativeOpenPullRequest)) { note in
        if let url = note.object as? String { openPullRequestLink(url) }
      }
      .task(id: "pr|" + workspace.connectionState + (workspace.selectedChat?.id ?? "")) {
        chatPullRequest = nil
        guard workspace.connectionState == "Connected", let session = workspace.selectedChat
        else { return }
        chatPullRequest = await workspace.pullRequests.checkoutPullRequest(chatID: session.id)
      }
      .task(id: workspace.connectionState + (workspace.selectedChat?.id ?? "")) {
        modelCatalog = []
        branchName = nil
        #if DEBUG
          if ProcessInfo.processInfo.arguments.contains("--native-preview") {
            do { modelCatalog = try WorkspaceModel.previewModelCatalog() } catch {
              workspace.error = error.localizedDescription
            }
            return
          }
        #endif
        if workspace.connectionState == "Connected", let rpc = workspace.rpc {
          do {
            let models = try await ModelProvider.load(rpc)
            try Task.checkCancellation()
            modelCatalog = models
            switchesAgents = await rpc.canonical
            if let session = workspace.selectedChat {
              let branch: String?
              if await rpc.canonical {
                branch = try await CanonicalWorkspace(rpc).branch(chatID: session.id)
              } else {
                var payload: [String: JSONValue] = ["folderId": .string(session.projectId)]
                if let worktree = session.worktreeId { payload["worktreeId"] = .string(worktree) }
                branch = try await rpc.call("git.status", payload)["branch"].string
              }
              try Task.checkCancellation()
              branchName = branch
            }
          } catch {
            // The session's current model remains visible when discovery is unavailable.
          }
        }
      }
      .task(id: workspace.account.generation) {
        // The cloud catalog stays fresh whichever tab is open.
        var delay = 5.0
        while !Task.isCancelled && workspace.account.signedIn {
          do { try await Task.sleep(for: .seconds(delay)) } catch { return }
          if workspace.shouldPollCloudCatalog {
            await workspace.refreshCloud(reportErrors: false)
            delay = workspace.cloudCatalogProblem == nil ? 5 : min(30, delay * 2)
          }
        }
      }
  }
  private var navigatedWorkspace: some View {
    routedWorkspace
      .onChange(of: workspace.selectedSession?.id) {
        dictation.end()
        dictation.reviewing = false
        guard let session = workspace.selectedSession else { return }
        // Intern conversations stay in the stack that opened them.
        if workspace.interns.keepsChat(session.id) { return }
        // Only a chat the user asked for goes on screen; restores and reconnects stay put.
        guard workspace.takeOpenRequest(for: session.id) || newChat != nil else { return }
        let chat = workspace.chat(of: session)
        if selection?.id != chat.id || newChat != nil || chat.id != session.id {
          openChat(session)
        } else if panes.deck(chat.id).focusedPane?.kind == .session {
          // Already on screen, but on another of its sessions.
          panes.focus(chat.id, ChatPaneDeck.mainID)
        }
      }
      .onChange(of: chatsColumn) { _, column in
        // Popping the pushed page on iPhone returns to the list, and from a cloud chat, to
        // your computer's live list.
        if column == .sidebar && isCompact {
          newChat = nil
          workspace.returnToComputer()
        }
      }
      .onChange(of: internsColumn) { _, column in
        if column == .sidebar && isCompact {
          internRoute = nil
          internPath = []
        }
      }
      .onChange(of: selection) {
        if selection != nil && newChat != nil { closeNewChat() }
        if selection != nil { chatsColumn = .detail }
        if let selection { bringForward(selection) }
      }
      .onChange(of: tab) { old, new in
        if new == .search && old != .search { tabBeforeSearch = old }
      }
      .onChange(of: section) { _, section in followSection(section) }
      .onChange(of: internRoute) { _, route in
        if route == nil, case .intern = section { section = .chats }
      }
      .onChange(of: scenePhase) { _, phase in
        workspace.sceneChanged(active: phase == .active)
        if phase == .active { workspace.sharing.refresh() }
      }
  }
  // Split from the navigation above: one longer chain is more than the compiler can type-check.
  private var observedWorkspace: some View {
    navigatedWorkspace
      .task(id: linkedChat) {
        guard linkedChat != nil, (try? await Task.sleep(for: .seconds(4))) != nil else { return }
        // A computer that can't say whether its lead has a card doesn't keep the chat closed.
        linkedChatWaits = false
        // By then something else is being done.
        guard (try? await Task.sleep(for: .seconds(16))) != nil else { return }
        linkedChat = nil
      }
      .onChange(of: linkedChat.flatMap(linkedPlace) != nil) { _, listed in
        guard listed, let id = linkedChat, let place = linkedPlace(id) else { return }
        if linkedChatWaits, let card = workspace.leadCard(for: id) {
          workspace.lead.leadPicked = card.id
        }
        linkedChat = nil
        closeSheets()
        open(place)
      }
      .onChange(of: workspace.account.generation) {
        #if os(iOS)
          workspace.progress.refresh()
        #endif
        if !workspace.account.signedIn && newChat != nil { closeNewChat() }
        closeSheets()
      }
      .onChange(of: workspace.cloudIdentity) {
        // The open cloud chat stays behind in the workspace it belongs to.
        if workspace.selectedSession == nil && selection != nil { closeChat() }
        chatActions = nil
      }
      .onChange(of: workspace.connectionState) { _, state in
        if state != "Connected" { showDiff = false }
      }
      .task { await launch() }
  }
  /// Restores the last place, then applies debug launch arguments.
  private func launch() async {
    #if DEBUG && os(iOS)
      LaunchOrientation.apply()
    #endif
    // Cloud chats load independently of any computer: start the restore (which may begin a
    // bounded computer connect) right away, and refresh the cloud catalog alongside it so a
    // stuck computer connection can never hide the cloud chats. A cloud failure stays as a
    // retryable notice in the Chats list rather than a one-shot alert.
    async let cloud: Void = workspace.refreshCloud(reportErrors: false)
    workspace.restoreWorkspace()
    await cloud
    let launchTab = AppTab.launchArgument
    if let session = workspace.selectedSession, !workspace.interns.keepsChat(session.id) {
      openChat(session)
      if launchTab == nil { tab = .chats }
    }
    if let launchTab {
      tab = launchTab
    }
    #if DEBUG
      let arguments = ProcessInfo.processInfo.arguments
      if launchTab == nil && arguments.contains("--home-preview") { tab = .chats }
      if arguments.contains("--settings-preview") {
        tab = .more
        section = .settings
      }
      if arguments.contains("--new-chat-preview") {
        openNewChat(
          cloud: false,
          prompt: arguments.first { $0.hasPrefix("--draft=") }.map { String($0.dropFirst(8)) }
            ?? "", focus: arguments.contains("--focus-composer"))
      }
      if arguments.contains(where: { $0.hasPrefix("--computer-preview=") }), launchTab == nil {
        showComputers = true
      }
      if arguments.contains("--pairing-preview") { connectionMethod = .add }
      if arguments.contains("--chat-actions-preview"), let session = selection {
        try? await Task.sleep(for: .milliseconds(500))
        chatActions = .chat(session)
      }
      if arguments.contains("--ai-consent-preview") { _ = await AIConsent.shared.request() }
      openMorePreview(arguments)
      await openInternPreview(arguments)
      openPullRequestPreview(arguments)
    #endif
    if section == nil { section = initialSection }
  }
  /// The wide layout starts where the tabs would: the tab's place, or the first Intern.
  private var initialSection: ShellSection {
    switch tab {
    case .interns:
      let id = internRoute ?? workspace.interns.interns.first { $0.status != .archived }?.id
      return id.map { .intern($0) } ?? .chats
    case .chats, .search: return .chats
    case .prs: return .pullRequests
    case .more: return .settings
    }
  }
  /// Keeps the tabs in step with the sidebar, so a narrower window keeps your place.
  private func followSection(_ section: ShellSection?) {
    guard usesRegularShell, let section else { return }
    switch section {
    case .intern(let id):
      tab = .interns
      if internRoute != id {
        internPath = []
        internRoute = id
      }
    case .chats: tab = .chats
    case .pullRequests: tab = .prs
    case .issues, .computers, .settings: tab = .more
    case .search: break
    }
  }
  private func attachFiles(_ load: @escaping @MainActor () async throws -> [ComposerFile]) {
    let target = workspace.sessionSelection
    guard let lease = workspace.beginAttachmentImport() else { return }
    Task {
      defer { workspace.endAttachmentImport(lease) }
      do {
        for file in try await load() {
          guard target == workspace.sessionSelection else { return }
          await workspace.attach(file)
        }
      } catch {
        if target == workspace.sessionSelection { workspace.error = error.localizedDescription }
      }
    }
  }
  #if os(iOS)
    private func pasteImages(_ providers: [NSItemProvider]) {
      // Capture synchronously in the Paste action, before any provider starts loading.
      let target = workspace.sessionSelection
      guard let lease = workspace.beginAttachmentImport() else { return }
      Task {
        defer { workspace.endAttachmentImport(lease) }
        for provider in providers {
          guard target == workspace.sessionSelection else { return }
          do {
            let image = try await ComposerPastedImage.load(provider)
            guard target == workspace.sessionSelection else { return }
            await workspace.attach(
              ComposerFile(name: image.name, mimeType: image.mimeType, data: image.data))
          } catch {
            guard target == workspace.sessionSelection else { return }
            workspace.error = error.localizedDescription
          }
        }
      }
    }
  #endif

  @ViewBuilder private var layout: some View {
    if usesRegularShell {
      regularShell
    } else if usesTabletShell {
      tabletShell
    } else {
      tabs
    }
  }

  /// iPad: each tab one full-width list under a compact floating tab bar. Opening a row pushes
  /// its page over the whole window, in either orientation.
  @ViewBuilder private var tabletShell: some View {
    #if os(iOS)
      TabletShell(
        tab: $tab, needsYou: needsYouCount, account: workspace.account,
        showsPage: tabletShowsPage
      ) {
        // The split views collapse into one stack, so their pages push over the list.
        switch tab {
        case .interns: internsTab.environment(\.horizontalSizeClass, .compact)
        case .chats: chatsTab.environment(\.horizontalSizeClass, .compact)
        case .prs: PullRequestsTab(workspace: workspace, path: $pullRequestPath)
        case .more: moreTab
        case .search: searchTab
        }
      }
    #endif
  }

  /// A page is pushed over the open tab's list.
  private var tabletShowsPage: Bool {
    switch tab {
    case .interns: return internRoute != nil && internsColumn == .detail
    case .chats: return (selection != nil || newChat != nil) && chatsColumn == .detail
    case .prs: return !pullRequestPath.isEmpty
    case .more: return !morePath.isEmpty
    case .search: return !searchPath.isEmpty
    }
  }

  /// iPad's Interns list folds out each Intern's threads; iPhone's opens the Intern.
  private var tabletThreadOpener: ((String, InternWorker?) -> Void)? {
    guard usesTabletShell else { return nil }
    return { internID, worker in openThread(internID, worker) }
  }

  /// Opens an Intern's thread from the wide Interns list, or its overview for a thread that
  /// hasn't started.
  private func openThread(_ internID: String, _ worker: InternWorker?) {
    openIntern(internID)
    guard let worker, !worker.queued else {
      internPath = [.overview(internID)]
      return
    }
    let session = workspace.interns.session(
      for: worker.chatId, fallbackTitle: worker.objective,
      known: workspace.sessions + workspace.archivedSessions)
    internPath = [.chat(session)]
  }

  private var regularShell: some View {
    RegularShell(
      workspace: workspace, section: $section, chatSelection: $selection, internID: internRoute,
      internPath: $internPath, inspector: $internInspector, pullRequestPath: $pullRequestPath,
      issuePath: $issuePath, settingsPage: $settingsPage, searchText: $searchText,
      actions: ShellActions(
        openIntern: openIntern, closeIntern: closeIntern, openChat: openChat,
        openCloud: { chat in
          tab = .chats
          section = .chats
          workspace.openCloud(chat)
        },
        selectSession: { session in workspace.selectSession(session) },
        newChat: { prompt in openNewChat(cloud: false, prompt: prompt) },
        newCloudChat: { openNewChat(cloud: true) },
        connect: { connectionMethod = .add }, addProject: { showProject = true })
    ) { session in
      chatScreen(session)
    } chatsDetail: {
      regularChatsDetail
    }
  }

  /// The wide layout's Chats detail. With nothing open it is the new chat composer, so the
  /// next chat is one message away.
  private var regularChatsDetail: some View {
    Group {
      if let route = newChat {
        NewChatSetupView(
          workspace: workspace, initialCloud: route.cloud, initialPrompt: route.prompt,
          showsClose: selection != nil, close: closeNewChat
        )
        .id(route.id)
      } else if let session = selection {
        chatScreen(session)
      } else {
        // One page whichever computer it's on, so switching keeps what was written.
        NewChatSetupView(workspace: workspace, showsClose: false, close: {})
          .id("new-chat")
      }
    }
    .inspector(isPresented: $showDiff) {
      // Built only while open: a hidden inspector still adds its toolbar to the chat's, which
      // put a stray "Done" beside a live chat's buttons on iPad.
      if showDiff, let session = workspace.selectedChat, let rpc = workspace.rpc {
        DiffView(rpc: rpc, session: session).inspectorColumnWidth(min: 320, ideal: 440, max: 680)
      }
    }
  }

  private var tabs: some View {
    TabView(selection: $tab) {
      Tab(value: AppTab.chats) {
        chatsTab
      } label: {
        Label {
          Text("Chats")
        } icon: {
          TabIcon.symbol("bubble.left.and.bubble.right")
        }
        .environment(\.symbolVariants, .none)
      }
      Tab(value: AppTab.interns) {
        internsTab
      } label: {
        Label {
          Text("Interns")
        } icon: {
          TabIcon.asset(AppIcon.intern)
        }
      }
      .badge(needsYouCount)
      Tab(value: AppTab.prs) {
        PullRequestsTab(workspace: workspace, path: $pullRequestPath)
      } label: {
        Label {
          Text("Pull requests")
        } icon: {
          TabIcon.asset(AppIcon.pullRequest)
        }
        .environment(\.symbolVariants, .none)
      }
      Tab(value: AppTab.more) {
        moreTab
      } label: {
        Label {
          Text("More")
        } icon: {
          moreTabIcon
        }
        .environment(\.symbolVariants, .none)
      }
      Tab(value: AppTab.search, role: .search) { searchTab }
    }
    .tabViewStyle(.sidebarAdaptable)
    .nativeTabBar(
      askEnabled: tab == .chats && selection == nil && newChat == nil,
      ask: { openNewChat(cloud: false, focus: true) },
      askCloud: workspace.account.signedIn ? { openNewChat(cloud: true) } : nil
    )
    .task(id: workspace.account.pictureURL) {
      if workspace.account.signedIn, let url = workspace.account.pictureURL {
        await AccountPictureStore.shared.load(url)
      }
    }
  }

  /// Your picture once signed in (drawn in its own colours), the usual More glyph otherwise.
  @ViewBuilder private var moreTabIcon: some View {
    if workspace.account.signedIn, let url = workspace.account.pictureURL,
      let picture = AccountPictureStore.shared.circularImage(for: url, size: TabIcon.avatarSize)
    {
      Image(nativeImage: picture)
    } else {
      TabIcon.symbol("ellipsis.circle")
    }
  }

  private var internsTab: some View {
    NavigationSplitView(preferredCompactColumn: $internsColumn) {
      InternsListView(
        workspace: workspace, open: openIntern, connect: { connectionMethod = .add },
        openThread: tabletThreadOpener
      )
      .disabled(workspace.clearingAccount).clearsTabletBar()
    } detail: {
      if let internID = internRoute {
        InternNavigator(
          workspace: workspace, internID: internID, path: $internPath,
          select: { session in workspace.selectSession(session) }, close: closeIntern
        ) { session in
          chatScreen(session)
        }
        .id(internID)
      } else {
        emptyDetail(
          "Pick an Intern", symbol: AppIcon.intern, detail: "Its conversation opens here.")
      }
    }
    .navigationSplitViewStyle(.balanced)
  }

  private var chatsTab: some View {
    NavigationSplitView(
      columnVisibility: $chatsVisibility, preferredCompactColumn: $chatsColumn
    ) {
      ChatsListView(
        workspace: workspace, selection: $selection, openChat: openChat,
        connect: { connectionMethod = .add },
        newChat: { prompt in openNewChat(cloud: false, prompt: prompt) },
        newCloudChat: { openNewChat(cloud: true) }, addProject: { showProject = true },
        openComputers: { showComputers = true },
        // iPad's own tab bar has no room for the ask row, so it stays under the list.
        showsAsk: usesTabletShell || !NativeTabBar.hostsAsk
      )
      .disabled(workspace.clearingAccount).clearsTabletBar()
      .toolbar(removing: newChat == nil && !usesTabletShell ? nil : .sidebarToggle)
    } detail: {
      if let route = newChat {
        NewChatSetupView(
          workspace: workspace, initialCloud: route.cloud, initialPrompt: route.prompt,
          showsClose: !isCompact, close: closeNewChat
        )
        .environment(\.focusesNewChatComposer, route.focus)
        .id(route.id)
        .hidesTabBarWhenCompact()
      } else if let session = selection {
        chatScreen(session)
      } else {
        emptyDetail(
          "Your work, wherever you are", symbol: "bubble.left.and.bubble.right",
          detail: "Open a chat, or ask anything to start one.")
      }
    }
    .navigationSplitViewStyle(.balanced)
    .inspector(isPresented: $showDiff) {
      // Built only while open: a hidden inspector still adds its toolbar to the chat's, which
      // put a stray "Done" beside a live chat's buttons on iPad.
      if showDiff, let session = workspace.selectedChat, let rpc = workspace.rpc {
        DiffView(rpc: rpc, session: session).inspectorColumnWidth(min: 320, ideal: 440, max: 680)
      }
    }
  }

  private var moreTab: some View {
    NavigationStack(path: $morePath) {
      MoreView(
        workspace: workspace,
        ask: usesTabletShell ? { openNewChat(cloud: false, focus: true) } : nil
      )
      .clearsTabletBar()
      .navigationDestination(for: MoreRoute.self) { route in
        switch route {
        case .account: AccountSettingsView(workspace: workspace)
        case .issues: IssuesListView(workspace: workspace) { morePath.append($0) }
        case .computers: ComputersView(workspace: workspace)
        case .usage: UsageView(workspace: workspace)
        case .tailscale: TailscaleSettingsView()
        case .workspace: WorkspaceSettingsView(workspace: workspace)
        case .appearance: AppearanceSettingsView()
        case .archived: ArchivedChatsView(workspace: workspace, open: openChat)
        case .privacy: PrivacySettingsView()
        case .experimental: ExperimentalSettingsView(workspace: workspace, open: openChat)
        #if os(iOS)
          case .progress:
            LiveProgressSettingsView(
              progress: workspace.progress, signedIn: workspace.account.signedIn)
          case .widgets: HomeWidgetsView(widgets: workspace.homeWidgets)
        #endif
        case .help: HelpSettingsView { morePath.append(MoreRoute.computers) }
        }
      }
      .navigationDestination(for: InternRoute.self) { route in
        InternDestination(
          workspace: workspace, route: route, push: { morePath.append($0) },
          close: { if !morePath.isEmpty { morePath.removeLast() } }
        ) { session in
          chatScreen(session)
        }
      }
    }
  }

  private var searchTab: some View {
    NavigationStack(path: $searchPath) {
      searchPage
        .clearsTabletBar()
        .navigationDestination(for: InternRoute.self) { route in
          InternDestination(
            workspace: workspace, route: route, push: { searchPath.append($0) },
            close: { if !searchPath.isEmpty { searchPath.removeLast() } }
          ) { session in
            chatScreen(session)
          }
        }
    }
  }

  /// iPad searches from a full-width field with kind chips; iPhone from the system field.
  @ViewBuilder private var searchPage: some View {
    let openCloud: (CloudChat) -> Void = { chat in
      tab = .chats
      workspace.openCloud(chat)
    }
    let openIssue: (IssueEntry) -> Void = { entry in
      searchPath.append(.issue(intern: entry.internID, issue: entry.issue.id))
    }
    #if os(iOS)
      if usesTabletShell {
        TabletSearchView(
          workspace: workspace, query: $searchText,
          close: {
            searchText = ""
            tab = tabBeforeSearch
          },
          openIntern: openIntern, openChat: openChat, openCloud: openCloud, openIssue: openIssue,
          openPullRequest: { link in
            tab = .prs
            pullRequestPath = [.detail(link)]
          }
        )
      } else {
        SearchView(
          workspace: workspace, query: $searchText, openIntern: openIntern, openChat: openChat,
          openCloud: openCloud, openIssue: openIssue)
      }
    #else
      SearchView(
        workspace: workspace, query: $searchText, openIntern: openIntern, openChat: openChat,
        openCloud: openCloud, openIssue: openIssue)
    #endif
  }

  private func emptyDetail(_ title: String, symbol: String, detail: String) -> some View {
    ContentUnavailableView {
      Label {
        Text(title)
      } icon: {
        AppIcon(name: symbol, size: 40, weight: .light)
      }
    } description: {
      Text(detail)
    }
    .overlay {
      if workspace.loading {
        ProgressView().padding().background(.regularMaterial, in: Capsule())
      }
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity).background(AppTheme.surface)
  }
  /// One chat's transcript and composer, shown from the home list or inside an Intern.
  /// A chat page owns the bottom edge for its composer, so the tab bar steps aside.
  private func chatScreen(_ session: SessionRow) -> some View {
    Isolated { chatPage(session) }.hidesTabBar()
  }
  @ViewBuilder private func chatPage(_ session: SessionRow) -> some View {
    let deck = panes.deck(session.id)
    let front = frontSession(session)
    let known = KnownSessions(
      sessions: workspace.addedSessions(to: session),
      complete: workspace.knowsAllSessions(of: session))
    ChatPaneHost(context: paneContext(session)) { pane in
      let shown = pane.map { self.session($0, of: session) } ?? session
      let page = pane?.id ?? ChatPaneDeck.mainID
      Isolated {
        chatBody(
          shown, of: session, drawn: draws(page, deck, session.id), front: page == deck.focus
        )
        .composerDrop(
          enabled: { page == deck.focus && workspace.composerEditable }, add: attachFiles)
      }
    }
    .navigationTitle(front.title.isEmpty ? "Chat" : front.title)
    .compactNavigationTitle()
    .hidesTabBarWhenCompact()
    // Each stack shows its own chat; the one transcript follows whichever is on screen.
    .onAppear { bringForward(session) }
    .onChange(of: [session.id, deck.focus], initial: true) { panes.drawAround(session.id) }
    // Moving off a conversation puts the keyboard away.
    .onChange(of: deck.focus) {
      composerFocused = false
      bringForward(session)
    }
    // Sessions started elsewhere get their panes here too.
    .onChange(of: known, initial: true) { _, known in
      panes.sync(session.id, sessions: known.sessions, complete: known.complete)
    }
    #if DEBUG
      // `--draft=<text>` writes a draft and `--focus-composer` raises the keyboard, for
      // screenshots of a chat mid-message.
      .task {
        let arguments = ProcessInfo.processInfo.arguments
        guard
          arguments.contains("--focus-composer")
            || arguments.contains(where: {
              $0.hasPrefix("--draft=")
            })
        else { return }
        try? await Task.sleep(for: .milliseconds(900))
        if let draft = arguments.first(where: { $0.hasPrefix("--draft=") })?.dropFirst(8) {
          workspace.draft = String(draft)
        }
        // The detail column may still be settling; ask again until the field takes it.
        for _ in 0..<8 where arguments.contains("--focus-composer") && !composerFocused {
          composerFocused = true
          try? await Task.sleep(for: .milliseconds(400))
        }
      }
    #endif
    .toolbar { chatToolbar(session, front: front, deck: deck) }
  }
  private struct KnownSessions: Equatable {
    let sessions: [SessionRow]
    let complete: Bool
  }
  /// The session in one of a chat's panes.
  private func session(_ pane: ChatPane, of chat: SessionRow) -> SessionRow {
    workspace.addedSessions(to: chat).first { $0.id == pane.target }
      ?? SessionRow(
        id: pane.target ?? "", projectId: chat.projectId, title: pane.title,
        providerId: chat.providerId, model: chat.model, worktreeId: chat.worktreeId,
        threadId: chat.id)
  }
  /// The session of a chat that is in front. Beside a terminal or files, it is the last one.
  private func frontSession(_ chat: SessionRow) -> SessionRow {
    let deck = panes.deck(chat.id)
    var front = chat
    if let pane = deck.focusedPane, pane.kind == .session {
      front = session(pane, of: chat)
    } else if deck.focus != ChatPaneDeck.mainID, let open = workspace.selectedSession,
      workspace.chat(of: open).id == chat.id
    {
      return open
    }
    // The open session has the latest title and model.
    if let open = workspace.selectedSession, open.id == front.id { return open }
    return front
  }
  /// The one live transcript and composer go to the session in front.
  private func bringForward(_ chat: SessionRow) {
    let front = frontSession(chat)
    if workspace.selectedSession?.id != front.id { workspace.selectSession(front) }
  }
  /// Conversations wait to be drawn until they are about to be swiped to.
  private func draws(_ page: String, _ deck: ChatPaneDeck, _ chat: String) -> Bool {
    page == deck.focus || panes.spread == chat
      || (panes.drawn.chat == chat && panes.drawn.pages.contains(page))
  }
  /// What a chat's panes can reach on this page.
  private func paneContext(_ session: SessionRow) -> ChatPaneContext {
    let intern = coordinatedBy(session)
    var pullRequest = chatPullRequest
    var preview = false
    #if DEBUG
      preview =
        ProcessInfo.processInfo.arguments.contains("--panes-preview") && workspace.rpc == nil
      if preview && pullRequest == nil { pullRequest = PanePreview.pullRequest }
    #endif
    return ChatPaneContext(
      workspace: workspace, store: panes, session: session, intern: intern,
      pullRequest: workspace.selectedChat?.id == session.id ? pullRequest : nil,
      showsChanges: workspace.rpc != nil && workspace.connectionState == "Connected"
        && !workspace.interns.keepsChat(session.id),
      preview: preview, push: push, closeIntern: closeIntern)
  }
  /// Zooms a chat's pages out to the overview, or back to the page in front.
  private func togglePaneOverview(_ session: SessionRow) {
    withAnimation(reduceMotion ? .easeOut(duration: 0.2) : .spring(duration: 0.42, bounce: 0.12)) {
      panes.setOverview(session.id, !panes.isOverview(session.id))
    }
  }
  @ToolbarContentBuilder private func chatToolbar(
    _ session: SessionRow, front: SessionRow, deck: ChatPaneDeck
  ) -> some ToolbarContent {
    if let intern = coordinatedBy(session), intern.lead != nil {
      ToolbarItem(placement: .principal) {
        VStack(spacing: 3) {
          LeadTitle(workspace: workspace, lead: intern)
          if !deck.panes.isEmpty {
            ChatPageDots(
              count: deck.panes.count + 1, index: deck.focusIndex,
              position: { panes.swipePosition(session.id) }
            ) {
              togglePaneOverview(session)
            }
          }
        }
      }
    } else if let intern = coordinatedBy(session) {
      // An Intern's conversation: its face and name lead to the overview.
      ToolbarItem(placement: .principal) {
        VStack(spacing: 3) {
          Button {
            push(.overview(intern.id))
          } label: {
            HStack(spacing: 8) {
              if intern.config.avatarImage == nil && intern.status == .active {
                LiveInternFace(avatar: intern.avatar, act: .idle, size: 32)
              } else {
                InternTile(intern: intern, size: 26)
              }
              Text(intern.config.name).font(.headline).foregroundStyle(.primary).lineLimit(1)
            }
          }
          .buttonStyle(.plain)
          .accessibilityLabel("\(intern.config.name) overview")
          ChatPageDots(
            count: deck.pageIDs.count, index: deck.focusIndex,
            position: { panes.swipePosition(session.id) }
          ) {
            togglePaneOverview(session)
          }
        }
      }
      ToolbarItem(placement: .primaryAction) {
        Button {
          chatActions = .intern(intern.id)
        } label: {
          Image(systemName: "ellipsis")
            .overlay(alignment: .topTrailing) {
              if intern.needsYouCount > 0 {
                Circle().fill(Color.orange).frame(width: 8, height: 8).offset(x: 6, y: -6)
              }
            }
        }
        .tint(.primary)
        .accessibilityLabel(
          intern.needsYouCount > 0
            ? "More, \(intern.needsYouCount) waiting for you" : "More"
        )
        .accessibilityIdentifier("chat-actions")
      }
    } else {
      ToolbarItem(placement: .principal) {
        ChatHeaderTitle(
          title: front.title.isEmpty ? "Chat" : front.title,
          subtitle: [
            workspace.projects.first { $0.id == session.projectId }?.name
              ?? workspace.openCloudChat?.repositoryName, branchName,
          ].compactMap { $0 }.joined(separator: " · "),
          status: workspace.cloudStartupHeading,
          pullRequest: chatPullRequest,
          openPullRequest: { openPullRequestLink($0.url) },
          pages: (deck.pageIDs.count, deck.focusIndex),
          pagePosition: { panes.swipePosition(session.id) },
          openPanes: { togglePaneOverview(session) })
      }
      if !isCompact && !workspace.interns.keepsChat(session.id) {
        ToolbarItem(placement: .primaryAction) {
          Button("Changes", systemImage: "plusminus") { showDiff.toggle() }
            .tint(.primary).disabled(workspace.connectionState != "Connected")
        }
      }
      if !workspace.interns.keepsChat(session.id) {
        ToolbarItem(placement: .primaryAction) {
          Button("More", systemImage: "ellipsis") { chatActions = .chat(front) }
            .tint(.primary)
            .accessibilityIdentifier("chat-actions")
        }
      }
    }
  }
  /// The conversation itself: transcript, pending sends, questions and the composer.
  /// Only the open session is live; the others show what they last had. Unless `drawn`, not even
  /// that.
  private func chatBody(_ session: SessionRow, of chat: SessionRow, drawn: Bool, front: Bool)
    -> some View
  {
    let live =
      workspace.selectedSession.map { $0.id == session.id } ?? (session.id == chat.id)
    let kept = drawn ? workspace.sessionPages[session.id] ?? [] : []
    let opening =
      !workspace.sessionReady || workspace.openingTranscript || workspace.loadingHistory
      || (workspace.isCloudActive && workspace.connectionState != "Connected"
        && !workspace.connectionIssue)
    let messages =
      live && !(workspace.transcript.messages.isEmpty && opening)
      ? workspace.shownMessages : kept
    let settle: ((String, Bool) -> Void)? =
      live ? { id, retry in Task { await workspace.settle(id, retry: retry) } } : nil
    let lead = coordinatedBy(session).flatMap { $0.lead == nil ? nil : $0 }
    // It asks with cards, so its chat has only begun once one of the two said something.
    let talked =
      lead == nil || !workspace.sendingMessages.isEmpty || Lead.talked(messages)
    let held =
      live
      && !(workspace.waitingMessages.isEmpty && workspace.messageNotices.isEmpty
        && workspace.unansweredMessages.isEmpty && workspace.refusedMessages.isEmpty
        && workspace.heldMessages.isEmpty)
    let asked =
      live && workspace.viewOnlyNote == nil && !workspace.transcript.interactions.isEmpty
    let preparing =
      live && !opening && messages.isEmpty && workspace.sendingMessages.isEmpty
      && coordinatedBy(session).map(workspace.interns.preparing) == true
    let openFile: OpenChatFile = { target, name in
      composerFocused = false
      paneContext(chat).open(.filePreview, target: target.identity, title: name)
    }
    return ChatColumn(fades: !held && !asked) {
      Isolated {
        if live, lead != nil {
          LeadDock(
            workspace: workspace, files: ChatFiles(sessionID: session.id, rpc: workspace.rpc),
            talked: talked, openFile: openFile, openChat: openChat
          ) {
            composer
          }
        } else if live {
          composer
        } else {
          restingComposer(session)
        }
      }
    } conversation: { composerHeight in
      if live, workspace.transcript.olderSequence != nil {
        Button(workspace.paging ? "Loading…" : "Load earlier messages") {
          Task { await workspace.loadOlder() }
        }
        .font(.caption).disabled(workspace.paging || !workspace.sessionReady).padding(6)
      }
      #if os(macOS)
        if live, workspace.hasEarlierMessages {
          Button(workspace.loadingEarlier ? "Loading…" : "Load earlier messages") {
            workspace.loadEarlierMessages()
          }
          .font(.caption).disabled(workspace.loadingEarlier).padding(6)
        }
      #endif
      TranscriptView(
        messages: talked ? messages : [], sending: live ? workspace.sendingMessages : [],
        sessionID: session.id, rpc: workspace.rpc,
        running: preparing || (live && workspace.transcript.activeTurnID != nil),
        starting: live ? workspace.startingInChat : nil,
        // Clear of the fade above the composer, so the latest line reads at full strength.
        bottomInset: held || asked ? 12 : composerHeight + 44,
        hasEarlier: live && workspace.hasEarlierMessages, loadingEarlier: workspace.loadingEarlier,
        front: front,
        loadEarlier: { workspace.loadEarlierMessages() },
        respond: { message, text in try await workspace.respondToUI(message, text: text) },
        openChanges: workspace.rpc != nil && workspace.connectionState == "Connected"
          && !workspace.interns.keepsChat(chat.id) ? { showDiff = true } : nil,
        openFile: openFile
      )
      #if os(iOS)
        .environment(\.conversationAvatar, conversationOwner(chat)?.avatar)
        .environment(\.agentAsking, asked)
      #endif
      .environment(\.retryCloudStart, { workspace.retryCloudStart() })
      #if os(iOS)
        .environment(workspace.homeWidgets)
      #endif
      .environment(\.settleMessage, settle)
      .environment(\.chatAgent, session.providerId)
      // With no rows yet the list has no width of its own.
      .frame(maxWidth: .infinity, maxHeight: .infinity)
      .overlay {
        if live, let lead, !talked,
          !opening || !workspace.lead.leadCases.isEmpty || workspace.lead.preview
        {
          LeadGreeting(store: workspace.lead, lead: lead)
            .padding(.bottom, composerHeight).allowsHitTesting(false)
        } else if live && messages.isEmpty && workspace.sendingMessages.isEmpty
          && workspace.transcript.activeTurnID == nil && !preparing
        {
          ChatEmptyState(
            intern: coordinatedBy(session),
            loading: opening
              && workspace.connectionState != "Preview · offline"
          )
          .padding(.bottom, composerHeight)
          .allowsHitTesting(false)
        }
      }
      if held {
        ScrollView(.horizontal) {
          HStack {
            ForEach(workspace.messageNotices) { notice in
              VStack(alignment: .leading, spacing: 5) {
                // The transcript has its words, or will once it is read.
                if !workspace.hasRow(notice) { Text(SentMessage.line(notice.text)).lineLimit(2) }
                HStack {
                  Text(notice.endText).foregroundStyle(.secondary)
                  Text(MessageCodes.reference(notice.outcomeCode, of: notice.messageID))
                    .foregroundStyle(.tertiary).textSelection(.enabled)
                  if notice.canRetry {
                    Button("Retry") { Task { await workspace.settle(notice, retry: true) } }
                  }
                  Button("Dismiss") { Task { await workspace.settle(notice, retry: false) } }
                }
                .disabled(workspace.actingOnQueue.contains(notice.id))
              }.font(.caption).padding(10).frame(maxWidth: 320).background(
                .quaternary, in: RoundedRectangle(cornerRadius: 12))
            }
            // Placed to run, and only a person can get it going: it says why, never just waits.
            ForEach(workspace.heldMessages) { held in
              VStack(alignment: .leading, spacing: 5) {
                if let words = held.shownWords { Text(SentMessage.line(words)).lineLimit(2) }
                Text(held.waitText ?? "").lineLimit(3).foregroundStyle(.secondary)
                  .textSelection(.enabled)
              }.font(.caption).padding(10).frame(maxWidth: 320).background(
                .quaternary, in: RoundedRectangle(cornerRadius: 12))
            }
            // A refusal is final and says why; a message still on its way says only that.
            ForEach(workspace.refusedMessages + workspace.unansweredMessages) { row in
              VStack(alignment: .leading, spacing: 5) {
                Text(row.text).lineLimit(2)
                HStack {
                  Text(waiting(row)).lineLimit(3)
                    .foregroundStyle(row.refusal == nil ? .secondary : Color.red)
                  if row.cancelling == nil {
                    Button(row.refusal == nil ? "Remove" : "Dismiss", role: .destructive) {
                      Task { await workspace.remove(row) }
                    }
                  }
                }
                if let refusal = row.refusal {
                  Text(refusal.detail(of: row.id)).foregroundStyle(.tertiary)
                    .textSelection(.enabled)
                }
              }.font(.caption).padding(10).frame(maxWidth: 280).background(
                .quaternary, in: RoundedRectangle(cornerRadius: 12))
            }
            ForEach(workspace.waitingMessages) { message in
              VStack(alignment: .leading, spacing: 5) {
                Text(message.text).lineLimit(2)
                HStack {
                  Text(waiting(message)).lineLimit(3)
                    .foregroundStyle(message.rejected == nil ? .secondary : Color.red)
                  if message.rejected != nil
                    || (message.delivery == .uncertain && !workspace.sendsItself(message))
                  {
                    Button(message.rejected == nil ? "Retry" : "Try again") {
                      Task { await workspace.flushOutbox(retryID: message.id) }
                    }
                  }
                  Button("Remove", role: .destructive) {
                    Task { await workspace.removePending(message) }
                  }
                }
              }.font(.caption).padding(10).frame(maxWidth: 280).background(
                .quaternary, in: RoundedRectangle(cornerRadius: 12))
            }
          }.padding(.horizontal)
        }.frame(maxHeight: 100)
      }
      if asked {
        ForEach(workspace.transcript.interactions, id: \.interactionIdentity) { interaction in
          if interaction["_tag"].string == "Permission", let id = interaction["id"].string {
            PermissionView(
              request: interaction["request"], enabled: workspace.connectionState == "Connected"
            ) { allow in
              await workspace.decidePermission(id, allow: allow)
            }
          } else {
            InteractionView(interaction: interaction, workspace: workspace)
          }
        }
      }
      // The composer lies over the end of the conversation, and these have to be read and pressed.
      if held || asked { Color.clear.frame(height: composerHeight) }
    }
    .task(id: drawn && !live && workspace.sessionPages[session.id] == nil) {
      if drawn && !live { await workspace.loadSessionPage(session.id) }
    }
  }
  /// What a local computer's message still on this device waits for.
  private func waiting(_ message: PendingMessage) -> String {
    if let reason = message.rejected { return "Not sent · " + reason }
    return message.delivery == .queued ? "Queued" : "Delivery unconfirmed"
  }
  /// What a cloud message still on this device waits for.
  private func waiting(_ row: OutboxRow) -> String {
    WorkspaceModel.status(of: row)
  }
  /// The composer's place in a session that isn't open.
  private func restingComposer(_ session: SessionRow) -> some View {
    HStack(spacing: 4) {
      Image(systemName: "plus").font(.system(size: 20)).frame(width: 44, height: 48)
      Text("Ask Zuse").font(.system(size: 17)).foregroundStyle(.tertiary)
      Spacer()
      modelMenu(session).frame(maxWidth: 164).fixedSize()
      #if os(iOS)
        DictationButton(dictation: dictation, text: .constant(""))
      #else
        ComposerSendGlyph(symbol: "arrow.up", enabled: false, busy: false)
      #endif
    }
    .foregroundStyle(.secondary).padding(.horizontal, 3)
    .frame(height: 46)
    .allowsHitTesting(false)
    .composerGlass()
    .frame(maxWidth: 720).frame(maxWidth: .infinity)
    .padding(.horizontal, 12).padding(.vertical, 6)
    .accessibilityHidden(true)
  }
  /// Worker threads and earlier conversations share the Intern's chat presentation.
  private func conversationOwner(_ session: SessionRow) -> Intern? {
    (workspace.lead.everyone + workspace.interns.interns).first { intern in
      let ids = intern.memberChatIDs
      return ids.contains(session.id) || session.threadId.map(ids.contains) == true
    }
  }

  /// The Intern whose coordinator conversation this is, if any.
  private func coordinatedBy(_ session: SessionRow) -> Intern? {
    (workspace.lead.everyone + workspace.interns.interns).first {
      $0.coordinatorChatId == session.id
    }
  }
  /// The composer rests on one line and opens while you write.
  private var composerExpanded: Bool {
    composerFocused || typingPaused || !workspace.attachments.isEmpty
      || !workspace.sharing.here.isEmpty || dictation.active
      || (dictation.reviewing && !workspace.draft.isEmpty)
  }
  private func pauseTyping() { typingPaused = composerFocused }
  private func resumeTyping() {
    if typingPaused { composerFocused = true }
    typingPaused = false
  }
  private var composerPlaceholder: String {
    if dictation.phase == .listening { return "Listening…" }
    if workspace.connectionIssue, !workspace.isCloudActive {
      return "Reconnecting to your computer…"
    }
    if let session = workspace.selectedSession, let intern = coordinatedBy(session) {
      return "Message \(intern.config.name)"
    }
    return workspace.transcript.activeTurnID != nil ? "Send a follow-up…" : "Ask Zuse"
  }
  private var hasDraft: Bool {
    !workspace.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
      || !workspace.attachments.isEmpty
  }
  /// Mid-turn a written message is a follow-up that waits for the agent to finish.
  private var stopsTurn: Bool { workspace.transcript.activeTurnID != nil && !hasDraft }
  /// A chat a teammate shared for viewing has nothing to write with.
  @ViewBuilder private var composer: some View {
    if let note = workspace.viewOnlyNote {
      VStack(spacing: 8) {
        connectionNotice
        Label(note, systemImage: "eye").font(.footnote).foregroundStyle(.secondary)
          .multilineTextAlignment(.center)
          .accessibilityIdentifier("chat-view-only")
      }
      .frame(maxWidth: 720).frame(maxWidth: .infinity)
      .padding(.horizontal, 12).padding(.vertical, 12)
    } else {
      editableComposer
    }
  }
  private var editableComposer: some View {
    VStack(spacing: 8) {
      connectionNotice
      QueuedMessages(workspace: workspace) { composerFocused = true }
      VStack(spacing: 0) {
        if !workspace.attachments.isEmpty {
          ScrollView(.horizontal) {
            HStack(spacing: 6) {
              ForEach(Array(workspace.attachments.enumerated()), id: \.offset) { _, ref in
                HStack(spacing: 5) {
                  Label(ref["originalName"].string ?? "Attachment", systemImage: "paperclip")
                    .lineLimit(1)
                  Button("Remove", systemImage: "xmark.circle.fill") {
                    workspace.removeAttachment(ref["id"].string ?? "")
                  }.labelStyle(.iconOnly)
                }.font(.caption).padding(7).background(.quaternary, in: Capsule())
              }
            }.padding(.horizontal, 12).padding(.top, 10)
          }.scrollIndicators(.hidden)
        }
        WaitingFiles(workspace: workspace)
        composerInput
          .padding(.leading, composerExpanded ? 14 : 46)
          .padding(.trailing, composerExpanded ? 14 : 186)
          .padding(.top, composerExpanded ? 12 : 12).padding(.bottom, composerExpanded ? 2 : 12)
        if composerExpanded {
          HStack(spacing: 0) {
            if dictation.active {
              DictationBar(dictation: dictation)
            } else {
              attachmentMenu
              accessMenu
              Spacer(minLength: 4)
              modelMenu(workspace.selectedSession, showsReasoning: true)
              dictateControl
            }
            sendControl
          }.padding(.horizontal, 4)
        }
      }
      .overlay(alignment: .leading) { if !composerExpanded { attachmentMenu.padding(.leading, 3) } }
      .overlay(alignment: .trailing) {
        if !composerExpanded {
          HStack(spacing: 4) {
            modelMenu(workspace.selectedSession).frame(maxWidth: 164)
            #if os(iOS)
              // With nothing to send, you can say it instead.
              if hasDraft || stopsTurn { sendControl } else { dictateControl }
            #else
              sendControl
            #endif
          }.padding(.trailing, 3)
        }
      }
      .frame(minHeight: composerExpanded ? 0 : 44)
      .composerGlass()
      .accessibilityElement(children: .contain)
      .accessibilityIdentifier(composerExpanded ? "composer-expanded" : "composer-collapsed")
    }
    .frame(maxWidth: 720).frame(maxWidth: .infinity)
    .padding(.horizontal, 12).padding(.top, 6).padding(.bottom, 6)
    .dictationProblem(dictation)
    .task(id: workspace.connectionState + (workspace.selectedSession?.id ?? "")) {
      await workspace.loadChatSettings()
    }
    .onDisappear { dictation.end() }
    // From here the keyboard says whether the composer is open.
    .onChange(of: composerFocused) { if composerFocused { dictation.reviewing = false } }
  }
  private var dictateControl: some View {
    DictationButton(dictation: dictation, text: $workspace.draft)
      .disabled(!workspace.composerEditable && workspace.connectionState != "Preview · offline")
  }
  private var composerInput: some View {
    // Here rather than on the whole app, which would redraw with every letter.
    composerField.onChange(of: workspace.draft) { workspace.persistDraft() }
  }
  @ViewBuilder private var composerField: some View {
    #if os(iOS)
      ComposerInput(
        text: $workspace.draft,
        focused: Binding(get: { composerFocused }, set: { composerFocused = $0 }),
        placeholder: composerPlaceholder,
        editable: workspace.composerEditable || workspace.connectionState == "Preview · offline",
        expanded: composerExpanded, pasteImages: pasteImages,
        dropFiles: { attachFiles(ComposerFile.dropped($0)) })
    #else
      TextField(composerPlaceholder, text: $workspace.draft, axis: .vertical)
        .disabled(!workspace.composerEditable && workspace.connectionState != "Preview · offline")
        .focused($composerFocused).accessibilityIdentifier("chat-composer")
        .font(.system(size: 17)).lineLimit(1...(composerExpanded ? 6 : 1))
    #endif
  }
  /// Brief reconnects stay silent; only lasting or user-actionable failures are shown.
  @ViewBuilder private var connectionNotice: some View {
    if let failure = workspace.sessionRestorationError {
      HStack(spacing: 8) {
        Image(systemName: "arrow.clockwise").foregroundStyle(.secondary)
        Text(failure).lineLimit(2)
        Spacer(minLength: 4)
        Button("Retry") { workspace.retrySessionRestoration() }
      }.font(.caption).padding(.horizontal, 12).padding(.vertical, 9).floatingGlass(radius: 14)
    } else if workspace.chatGone {
      Text(MessageCodes.chatGone).font(.caption).foregroundStyle(.secondary)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 12).padding(.vertical, 9).floatingGlass(radius: 14)
        .accessibilityIdentifier("chat-gone")
    } else if workspace.connectionState == "Preview · offline",
      !ProcessInfo.processInfo.arguments.contains("--store-preview")
    {
      HStack(spacing: 5) {
        Image(systemName: "wifi.slash")
        Text("Offline preview")
      }.font(.caption2).foregroundStyle(.secondary)
        .padding(.horizontal, 8).padding(.vertical, 3)
        .background(.ultraThinMaterial, in: Capsule())
        .frame(maxWidth: .infinity, alignment: .leading)
    } else if workspace.connectionIssue, !workspace.cloudStartFailed {
      HStack(spacing: 8) {
        Circle().fill(.orange).frame(width: 6, height: 6)
        Text(
          workspace.connectionState == "Connection needs attention"
            ? (workspace.connectionProblem ?? "Connection needs attention")
            : "Reconnecting… Messages you send will be delivered when it’s back."
        ).lineLimit(2)
        Spacer(minLength: 4)
        Button("Retry") { workspace.retry() }.fontWeight(.medium).tint(AppTheme.accent)
      }
      .font(.caption).foregroundStyle(.secondary)
      .padding(.horizontal, 12).padding(.vertical, 8).floatingGlass(radius: 14)
    }
  }
  private var attachmentMenu: some View {
    Button {
      addingToMessage = true
    } label: {
      Group {
        if workspace.uploading || workspace.importingAttachment {
          ProgressView()
        } else {
          Image(systemName: "plus").font(.system(size: 20))
        }
      }.frame(width: 44, height: 48).contentShape(Rectangle())
    }.buttonStyle(.plain).foregroundStyle(.secondary).accessibilityLabel("Add attachment")
      .disabled(
        !workspace.composerEditable || workspace.uploading || workspace.importingAttachment
          || workspace.connectionState != "Connected")
  }
  /// How the agent asks before acting. An Intern's is set on its own page.
  @ViewBuilder private var accessMenu: some View {
    if let session = workspace.selectedSession, let settings = workspace.openChatSettings,
      !workspace.interns.keepsChat(session.id)
    {
      AccessMenu(
        agent: session.providerId,
        access: Binding {
          settings.access
        } set: { level in
          Task { await workspace.setAccess(level, for: session) }
        }
      ) {
        Image(systemName: AccessLevel.icon(settings.access)).font(.system(size: 16))
          .foregroundStyle(AccessLevel.tint(settings.access))
          .frame(width: 38, height: 48).contentShape(Rectangle())
      }
      .disabled(!["Connected", "Preview · offline"].contains(workspace.connectionState))
    }
  }
  @ViewBuilder private func modelMenu(_ session: SessionRow?, showsReasoning: Bool = false)
    -> some View
  {
    if let session {
      ModelPickerButton(
        picker: modelPicker(session), showsReasoning: showsReasoning, blocked: modelPickerBlocked,
        reasoningShown: Binding {
          choosingReasoning
        } set: { shown in
          if shown { pauseTyping() } else { resumeTyping() }
          choosingReasoning = shown
        }
      ) {
        pauseTyping()
        choosingModel = true
      }
    }
  }
  private func modelPicker(_ session: SessionRow) -> ModelPicker {
    // An Intern's agent and account are chosen on its own page.
    let intern = workspace.interns.keepsChat(session.id)
    return ModelPicker(
      catalog: shownModels, providerID: session.providerId, modelID: session.model,
      lockedProvider: isSampleCatalog
        || ((switchesAgents || workspace.isCloudChat) && !intern)
        ? nil : session.providerId,
      sample: isSampleCatalog,
      modelOptions: Binding(
        get: { workspace.selectedModelOptions }, set: { workspace.selectedModelOptions = $0 }),
      logins: intern ? [] : workspace.chatLogins, account: workspace.chatAccount,
      selectAccount: { workspace.setAccount($0) },
      problem: workspace.isCloudChat ? workspace.chatModelsProblem : nil,
      refresh: { workspace.refreshChatModels() }
    ) { agent, model in
      #if DEBUG
        if isSampleCatalog {
          workspace.choosePreviewModel(model)
          return
        }
      #endif
      // Without the model in the catalog its levels are unknown.
      let picked = shownModels.first { $0.id == agent }?.models.first { $0.id == model }
      workspace.setModel(
        model, agent: agent, levels: picked.map { $0.reasoning?.options?.map(\.id) ?? [] })
    }
  }
  private var isSampleCatalog: Bool {
    #if DEBUG
      return ProcessInfo.processInfo.arguments.contains("--native-preview")
    #else
      return false
    #endif
  }
  /// A cloud chat's models are the cloud's to list, whatever its computer is doing.
  private var shownModels: [ModelProvider] {
    workspace.isCloudChat && !isSampleCatalog ? workspace.chatModels : modelCatalog
  }
  /// Why the open chat's model can't be changed right now; nil when it can.
  private var modelPickerBlocked: String? {
    if isSampleCatalog { return nil }
    if workspace.isCloudChat { return workspace.chatGone ? MessageCodes.chatGone : nil }
    if !workspace.sessionReady || workspace.connectionState != "Connected" {
      return "This computer isn’t connected. You can change the model once it is back."
    }
    if workspace.transcript.activeTurnID != nil, !switchesAgents {
      return "You can change the model once this reply is finished."
    }
    return modelCatalog.isEmpty ? "This computer hasn’t listed its models yet." : nil
  }
  private var sendControl: some View {
    Button {
      Task {
        if stopsTurn {
          await workspace.stop()
        } else {
          dictation.end()
          await workspace.send()
        }
      }
    } label: {
      ComposerSendGlyph(
        symbol: stopsTurn ? "stop.fill" : "arrow.up",
        enabled: !sendDisabled, busy: workspace.sending)
    }.buttonStyle(.plain)
      .accessibilityLabel(stopsTurn ? "Stop response" : "Send message")
      .disabled(sendDisabled).keyboardShortcut(.return, modifiers: [.command])
  }
  private var sendDisabled: Bool {
    if stopsTurn { return workspace.sending || workspace.connectionState != "Connected" }
    return !workspace.canSend || workspace.sending || !hasDraft
  }
}

struct PermissionView: View {
  let request: JSONValue
  let enabled: Bool
  let decide: (Bool) async -> Void
  @State private var submitting = false
  var body: some View {
    VStack(alignment: .leading, spacing: 8) {
      Label("Approval required", systemImage: "hand.raised").font(.subheadline.weight(.semibold))
      ScrollView {
        Text(request["kind"].pretty).font(.system(.caption, design: .monospaced)).textSelection(
          .enabled)
      }.frame(maxHeight: 130)
      HStack {
        Button("Deny", role: .destructive) { submit(false) }
        Spacer()
        Button("Allow once") { submit(true) }.buttonStyle(.borderedProminent)
      }.disabled(!enabled || submitting || request["recoveryState"].string == "expired")
    }.padding(16).background(.regularMaterial)
  }
  private func submit(_ allow: Bool) {
    submitting = true
    Task {
      await decide(allow)
      submitting = false
    }
  }
}

extension JSONValue {
  fileprivate var interactionIdentity: String {
    (self["_tag"].string ?? "") + ":" + (self["id"].string ?? "")
  }
}

private struct ChatHeaderTitle: View {
  let title: String
  let subtitle: String
  /// Takes the subtitle's place while the chat is getting ready.
  var status: String?
  var pullRequest: PullRequestCheckoutSummary?
  var openPullRequest: (PullRequestCheckoutSummary) -> Void = { _ in }
  /// How many pages the chat has and which is in front, drawn as dots.
  var pages: (count: Int, index: Int)?
  var pagePosition: () -> CGFloat? = { nil }
  var openPanes: (() -> Void)?
  var body: some View {
    VStack(spacing: 1) {
      Text(title).font(.system(size: 17, weight: .semibold)).lineLimit(1)
      if let status {
        ShimmerText(text: status, size: 13).lineLimit(1).transition(.opacity)
          .accessibilityIdentifier("cloud-startup-status")
      } else if !subtitle.isEmpty || pullRequest != nil {
        HStack(spacing: 5) {
          if !subtitle.isEmpty {
            Text(subtitle).font(.system(size: 13)).foregroundStyle(.secondary).lineLimit(1)
          }
          if let pullRequest {
            // The checkout's pull request opens in the app.
            Button {
              openPullRequest(pullRequest)
            } label: {
              HStack(spacing: 3) {
                PullRequestGlyph(state: pullRequest.state, draft: pullRequest.isDraft, size: 11)
                Text("#\(pullRequest.number)").font(.system(size: 13, weight: .medium))
                  .monospacedDigit()
              }
              .foregroundStyle(.secondary)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Pull request \(pullRequest.number)")
            .accessibilityIdentifier("chat-pull-request")
          }
        }
      }
      if let pages {
        ChatPageDots(
          count: pages.count, index: pages.index, position: pagePosition, action: openPanes
        ).padding(.top, 2)
      }
    }
    .animation(.easeOut(duration: 0.25), value: status)
    .frame(maxWidth: 240)
    .accessibilityElement(children: pullRequest == nil && openPanes == nil ? .combine : .contain)
    .accessibilityAddTraits(.isHeader)
  }
}
