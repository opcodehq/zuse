import SwiftUI
import ZuseCore

/// Pages pushed for Interns. Each carries its Intern, so any stack can show them.
enum InternRoute: Hashable {
  case overview(String)
  case chat(SessionRow)
  case issue(intern: String, issue: String)
  case document(intern: String, path: String)
}

enum InternSection: String, CaseIterable, Identifiable {
  case overview, issues, threads, drive
  var id: String { rawValue }
  var title: String {
    switch self {
    case .overview: return "Overview"
    case .issues: return "Issues"
    case .threads: return "Threads"
    case .drive: return "Drive"
    }
  }
}

/// The page for one Intern route, in whichever stack pushed it.
struct InternDestination<Chat: View>: View {
  let workspace: WorkspaceModel
  let route: InternRoute
  let push: (InternRoute) -> Void
  let close: () -> Void
  @ViewBuilder let chat: (SessionRow) -> Chat
  var body: some View {
    switch route {
    case .overview(let id):
      InternDetailView(workspace: workspace, internID: id, push: push, close: close)
    case .chat(let session): chat(session)
    case .issue(let intern, let issue):
      InternIssueView(workspace: workspace, internID: intern, issueID: issue, push: push)
    case .document(let intern, let path):
      InternDocumentView(store: workspace.interns, internID: intern, path: path)
    }
  }
}

/// An Intern's own navigation stack. It opens on the coordinator's conversation; its title in
/// the header opens the overview, with threads, issues and docs.
struct InternNavigator<Chat: View>: View {
  let workspace: WorkspaceModel
  let internID: String
  @Binding var path: [InternRoute]
  /// Selects a conversation before its transcript is shown.
  let select: (SessionRow) -> Void
  let close: () -> Void
  /// Dresses each page pushed on the stack, like the wide layout's overview inspector.
  var page: ((AnyView) -> AnyView)?
  @ViewBuilder let chat: (SessionRow) -> Chat
  private var store: InternStore { workspace.interns }
  var body: some View {
    NavigationStack(path: $path) {
      root
        .navigationDestination(for: InternRoute.self) { route in
          dressed(
            InternDestination(
              workspace: workspace, route: route, push: push, close: close, chat: chat))
        }
    }
    .onChange(of: path) { _, path in selectVisibleChat(path) }
  }
  @ViewBuilder private var root: some View {
    if let intern = store.intern(internID) {
      let session = coordinator(intern)
      chat(session)
        // A fresh conversation changes the coordinator chat under the same page.
        .task(id: session.id) { if path.isEmpty { select(session) } }
    } else {
      // Still loading, or removed: the overview explains either.
      InternDetailView(workspace: workspace, internID: internID, push: push, close: close)
    }
  }
  @ViewBuilder private func dressed(_ content: some View) -> some View {
    if let page { page(AnyView(content)) } else { content }
  }
  /// The coordinator chat, titled with the Intern's name.
  private func coordinator(_ intern: Intern) -> SessionRow {
    let row = store.session(
      for: intern.coordinatorChatId, fallbackTitle: intern.config.name,
      known: workspace.sessions + workspace.archivedSessions)
    return SessionRow(
      id: row.id, projectId: row.projectId, title: intern.config.name,
      providerId: row.providerId, model: row.model, worktreeId: row.worktreeId)
  }
  private func push(_ route: InternRoute) {
    // The coordinator is the root page: going to it goes back rather than stacking a copy.
    if case .chat(let session) = route, session.id == store.intern(internID)?.coordinatorChatId {
      path.removeAll()
      return
    }
    path.append(route)
  }
  /// One transcript loads at a time: keep it on the topmost chat the stack shows.
  private func selectVisibleChat(_ path: [InternRoute]) {
    for route in path.reversed() {
      if case .chat(let session) = route {
        select(session)
        return
      }
    }
    if let intern = store.intern(internID) { select(coordinator(intern)) }
  }
}

struct InternDetailView: View {
  let workspace: WorkspaceModel
  let internID: String
  let push: (InternRoute) -> Void
  let close: () -> Void
  /// Beside the conversation, as the wide layout's inspector: the page leaves the header's
  /// title and actions to the conversation, which already has them.
  var sidePanel = false
  @State private var section: InternSection = .overview
  @State private var events: [InternEvent] = []
  @State private var files: [InternFile] = []
  @State private var answering: InternDecision?
  @State private var messaging: InternWorker?
  @State private var confirmation: ManageAction?
  @State private var expandedPurpose = false
  @State private var showsAllReports = false
  @State private var showsClosedIssues = false
  private var store: InternStore { workspace.interns }

  enum ManageAction: Identifiable {
    case stop, archive, delete, fresh
    var id: Self { self }
  }

  var body: some View {
    Group {
      if let intern = store.intern(internID) {
        content(intern)
      } else if store.loaded || store.preview {
        ContentUnavailableView {
          Label("Intern removed", systemImage: "trash")
        } description: {
          Text("This Intern is no longer on \(workspace.internsComputerName ?? "this computer").")
        } actions: {
          Button("Back to chats", action: close)
        }
      } else {
        ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
      }
    }
    .background(AppTheme.surface)
    .onAppear(perform: applyLaunchPreview)
  }

  private func content(_ intern: Intern) -> some View {
    List {
      Section {
        InternHero(
          intern: intern, status: statusLine(intern), busy: store.busy[intern.id],
          expandedPurpose: $expandedPurpose,
          toggle: { status in
            Task {
              await store.perform(
                .setStatus(status), on: intern, label: status == .paused ? "Pause" : "Resume")
            }
          }
        )
        .listRowBackground(Color.clear).listRowInsets(
          EdgeInsets(top: 8, leading: 4, bottom: 4, trailing: 4))
      }
      if let pending = store.unconfirmed[intern.id] {
        Section { UnconfirmedRow(store: store, pending: pending) }
      }
      Section {
        Picker("Section", selection: $section) {
          ForEach(InternSection.allCases) { section in
            Text(sectionTitle(section, intern: intern)).tag(section)
          }
        }
        .pickerStyle(.segmented).labelsHidden()
        .listRowBackground(Color.clear).listRowInsets(
          EdgeInsets(top: 4, leading: 0, bottom: 4, trailing: 0)
        )
        .accessibilityIdentifier("intern-sections")
      }
      switch section {
      case .overview: overview(intern)
      case .issues: issues(intern)
      case .threads: threads(intern)
      case .drive: drive(intern)
      }
    }
    .internList()
    .modifier(PageHeader(title: intern.config.name, enabled: !sidePanel) { manageMenu(intern) })
    .task(id: "\(intern.id)|\(intern.revision)|\(intern.activityRevision)") {
      await reload(intern.id)
    }
    .refreshable { await reload(intern.id) }
    .sheet(item: $answering) { decision in
      InternAnswerSheet(
        title: "Answer", prompt: decision.question, placeholder: "Your answer",
        action: "Send answer"
      ) { text in
        var answered = decision
        answered.answer = text
        return await store.perform(.decide(answered), on: intern, label: "Answer")
      }
    }
    .sheet(item: $messaging) { worker in
      InternAnswerSheet(
        title: "Message thread", prompt: store.title(of: worker.chatId, fallback: worker.objective),
        placeholder: "What should this thread do next?", action: "Send",
        footnote: "Your message becomes the thread’s new objective."
      ) { text in
        await store.perform(
          .messageWorker(chatId: worker.chatId, text: text, automatic: false), on: intern,
          label: "Message")
      }
    }
    .confirmationDialog(
      confirmationTitle(intern), isPresented: confirmationPresented, titleVisibility: .visible,
      presenting: confirmation
    ) { action in
      Button(confirmationButton(action), role: action == .fresh ? nil : .destructive) {
        Task { await manage(action, intern: intern) }
      }
    } message: { action in
      Text(confirmationMessage(action, intern: intern))
    }
    .alert(
      "Couldn’t update \(intern.config.name)", isPresented: failurePresented(intern.id)
    ) {
      Button("OK") { store.failure.removeValue(forKey: intern.id) }
    } message: {
      Text(store.failure[intern.id] ?? "")
    }
  }

  // MARK: Header

  private func statusLine(_ intern: Intern) -> String {
    let working = store.workingCount(intern)
    guard intern.status == .active else { return intern.status.label }
    switch working {
    case 0: return "Active"
    case 1: return "1 thread working"
    default: return "\(working) threads working"
    }
  }

  private func threadSession(_ chat: String, fallback: String) -> SessionRow {
    store.session(
      for: chat, fallbackTitle: fallback, known: workspace.sessions + workspace.archivedSessions)
  }

  private func sectionTitle(_ section: InternSection, intern: Intern) -> String {
    section.title
  }

  // MARK: Overview

  @ViewBuilder private func overview(_ intern: Intern) -> some View {
    let asks = intern.needsYouItems
    if !asks.isEmpty {
      Section {
        ForEach(asks) { item in
          Button {
            switch item {
            case .decision(let decision): answering = decision
            case .issue(let id, _, _, _): push(.issue(intern: intern.id, issue: id))
            }
          } label: {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
              Image(
                systemName: item.isDecision
                  ? "questionmark.bubble.fill" : "person.fill.questionmark"
              )
              .foregroundStyle(.orange).frame(width: 20)
              Text(item.title.components(separatedBy: "\n\n")[0]).font(.subheadline)
                .foregroundStyle(.primary)
                .multilineTextAlignment(.leading).lineLimit(4)
              Spacer(minLength: 4)
              Text("Answer").font(.subheadline.weight(.semibold)).foregroundStyle(AppTheme.accent)
            }
            .contentShape(Rectangle())
          }
          .buttonStyle(.plain)
        }
      } header: {
        Text("Needs you").foregroundStyle(.orange)
      }
    }
    let live = store.orderedThreads(intern).filter { store.rank(of: $0) != .idle }
    if !live.isEmpty {
      Section("In flight") {
        ForEach(live.prefix(4)) { worker in threadRow(worker, intern: intern) }
        if live.count > 4 {
          Button("See all \(live.count) threads") { section = .threads }
            .font(.subheadline)
        }
      }
    }
    reports(intern)
    let open = intern.issues.filter { !$0.details.status.terminal }
    if !open.isEmpty {
      Section("Issues") {
        ForEach(InternIssueStatus.board.filter { !$0.terminal }, id: \.self) { status in
          let count = open.filter { $0.details.status == status }.count
          if count > 0 {
            Button {
              section = .issues
            } label: {
              HStack(spacing: 10) {
                IssueStatusIcon(status: status).frame(width: 20)
                Text(status.label).foregroundStyle(.primary)
                Spacer()
                Text("\(count)").monospacedDigit().foregroundStyle(.secondary)
              }
              .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
          }
        }
      }
    }
    if !intern.config.repositories.isEmpty {
      Section("Repositories") {
        ForEach(intern.config.repositories, id: \.self) { repository in
          Label {
            Text(projectName(repository.spaceId))
          } icon: {
            Image(systemName: "folder").foregroundStyle(.secondary)
          }
        }
      }
    }
    Section("Setup") {
      LabeledContent("Coordinator", value: modelLabel(intern.config.coordinatorModel))
      LabeledContent("Threads at once", value: "\(intern.config.maxConcurrentWorkers)")
      LabeledContent("Automatic follow-ups", value: "\(intern.config.maxFollowups)")
    }
  }

  @ViewBuilder private func reports(_ intern: Intern) -> some View {
    if !events.isEmpty {
      let newest = Array(events.reversed())
      let shown = showsAllReports ? newest : Array(newest.prefix(5))
      let unread = events.filter { !$0.acknowledged }.map(\.id)
      Section {
        ForEach(shown) { event in
          ReportRow(event: event, source: reportSource(event, intern: intern)) {
            Task { await acknowledge(intern.id, [event.id]) }
            if !event.workerChatId.isEmpty {
              push(.chat(threadSession(event.workerChatId, fallback: "Thread")))
            } else if let code = event.issueCode {
              push(.issue(intern: intern.id, issue: code))
            }
          }
          .swipeActions {
            if !event.acknowledged {
              Button("Mark as read", systemImage: "checkmark") {
                Task { await acknowledge(intern.id, [event.id]) }
              }.tint(AppTheme.accent)
            }
          }
        }
        if newest.count > 5 {
          Button(showsAllReports ? "Show fewer" : "Show all \(newest.count) reports") {
            withAnimation { showsAllReports.toggle() }
          }.font(.subheadline)
        }
      } header: {
        HStack {
          Text("Reports")
          Spacer()
          if !unread.isEmpty {
            Button("Mark all as read") { Task { await acknowledge(intern.id, unread) } }
              .font(.footnote.weight(.semibold)).textCase(nil).tint(AppTheme.accent)
          }
        }
      }
    }
  }

  // MARK: Threads

  @ViewBuilder private func threads(_ intern: Intern) -> some View {
    let ordered = store.orderedThreads(intern)
    if ordered.isEmpty {
      Section {
        emptyRow(
          "No threads yet", symbol: "bubble.left.and.bubble.right",
          detail: "Ask \(intern.config.name) to start on something. Its threads show up here.")
      }
    } else {
      Section {
        ForEach(ordered) { worker in threadRow(worker, intern: intern) }
      } header: {
        Text("Threads")
      } footer: {
        Text(
          "Up to \(intern.config.maxConcurrentWorkers) run at once. Swipe or touch and hold a thread to message, stop, release or archive it."
        )
      }
    }
    let finished = intern.finishedThreads.filter { store.chats[$0]?.archived != true }
    if !finished.isEmpty {
      Section("Finished") {
        ForEach(finished, id: \.self) { chat in
          simpleChatRow(
            chat, title: store.title(of: chat, fallback: "Finished thread"),
            symbol: "checkmark.circle")
        }
      }
    }
    if !intern.previousCoordinatorChats.isEmpty {
      Section("Earlier conversations") {
        ForEach(intern.previousCoordinatorChats.reversed(), id: \.self) { chat in
          simpleChatRow(
            chat, title: store.title(of: chat, fallback: intern.config.name),
            symbol: "clock.arrow.circlepath")
        }
      }
    }
  }

  private func threadRow(_ worker: InternWorker, intern: Intern) -> some View {
    let rank = store.rank(of: worker)
    let title = store.title(of: worker.chatId, fallback: worker.objective)
    return Button {
      guard !worker.queued else { return }
      push(.chat(threadSession(worker.chatId, fallback: worker.objective)))
    } label: {
      HStack(alignment: .top, spacing: 10) {
        InternThreadMark(rank: rank).padding(.top, 2)
        VStack(alignment: .leading, spacing: 2) {
          Text(title).foregroundStyle(.primary).lineLimit(1)
          Text(threadDetail(worker, rank: rank, title: title)).font(.footnote)
            .foregroundStyle(.secondary).lineLimit(2)
        }
        Spacer(minLength: 4)
        if !worker.queued {
          Image(systemName: "chevron.right").font(.system(size: 13, weight: .semibold))
            .foregroundStyle(.tertiary).padding(.top, 3)
        }
      }
      .contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .swipeActions(edge: .trailing) {
      Button("Archive", systemImage: "archivebox") {
        Task {
          await store.perform(.archiveWorker(chatId: worker.chatId), on: intern, label: "Archive")
        }
      }.tint(.gray)
      Button("Stop", systemImage: "stop.fill") {
        Task { await store.perform(.stopWorker(chatId: worker.chatId), on: intern, label: "Stop") }
      }.tint(.orange)
    }
    .swipeActions(edge: .leading) {
      Button("Message", systemImage: "arrowshape.turn.up.left.fill") { messaging = worker }
        .tint(AppTheme.accent)
    }
    .contextMenu {
      Button("Message…", systemImage: "arrowshape.turn.up.left") { messaging = worker }
      Button("Stop", systemImage: "stop") {
        Task { await store.perform(.stopWorker(chatId: worker.chatId), on: intern, label: "Stop") }
      }
      Button("Release from Intern", systemImage: "arrow.uturn.left") {
        Task {
          await store.perform(.releaseWorker(chatId: worker.chatId), on: intern, label: "Release")
        }
      }
      Button("Archive", systemImage: "archivebox", role: .destructive) {
        Task {
          await store.perform(.archiveWorker(chatId: worker.chatId), on: intern, label: "Archive")
        }
      }
    }
  }

  private func threadDetail(_ worker: InternWorker, rank: InternThreadRank, title: String) -> String
  {
    let state: String
    if let position = worker.queuePosition {
      state = position == 1 ? "Queued · starts next" : "Queued · #\(position) in line"
    } else if rank == .idle, store.chats[worker.chatId]?.lastMessageAt == nil {
      state = "Hasn’t started yet"
    } else {
      state = rank.label
    }
    return title == worker.objective ? state : state + " · " + worker.objective
  }

  private func simpleChatRow(_ chat: String, title: String, symbol: String) -> some View {
    Button {
      push(.chat(threadSession(chat, fallback: title)))
    } label: {
      HStack(spacing: 10) {
        Image(systemName: symbol).foregroundStyle(.secondary).frame(width: 20)
        Text(title).foregroundStyle(.primary).lineLimit(1)
        Spacer(minLength: 4)
        Image(systemName: "chevron.right").font(.system(size: 13, weight: .semibold))
          .foregroundStyle(.tertiary)
      }
      .contentShape(Rectangle())
    }
    .buttonStyle(.plain)
  }

  // MARK: Issues

  @ViewBuilder private func issues(_ intern: Intern) -> some View {
    let board = intern.issueBoard()
    let open = board.filter { !$0.status.terminal }
    let closed = board.filter { $0.status.terminal }
    if board.isEmpty {
      Section {
        emptyRow(
          "No issues yet", symbol: "checklist",
          detail: "\(intern.config.name) tracks its work here as it plans.")
      }
    }
    ForEach(open, id: \.status) { group in
      issueGroup(group.status, issues: group.issues, intern: intern)
    }
    if !closed.isEmpty {
      let count = closed.reduce(0) { $0 + $1.issues.count }
      Section {
        Button(
          showsClosedIssues
            ? "Hide closed issues" : "Show \(count) closed issue\(count == 1 ? "" : "s")"
        ) {
          withAnimation { showsClosedIssues.toggle() }
        }.font(.subheadline)
      }
      if showsClosedIssues {
        ForEach(closed, id: \.status) { group in
          issueGroup(group.status, issues: group.issues, intern: intern)
        }
      }
    }
  }

  private func issueGroup(_ status: InternIssueStatus, issues: [InternIssue], intern: Intern)
    -> some View
  {
    Section {
      ForEach(issues) { issue in
        Button {
          push(.issue(intern: intern.id, issue: issue.id))
        } label: {
          IssueListRow(issue: issue, intern: intern, account: workspace.account)
        }
        .buttonStyle(.plain)
      }
    } header: {
      HStack(spacing: 6) {
        IssueStatusIcon(status: status, size: 13)
        Text(status.label)
        Text("\(issues.count)").monospacedDigit().foregroundStyle(.tertiary)
      }
    }
  }

  // MARK: Drive

  @ViewBuilder private func drive(_ intern: Intern) -> some View {
    let documents = files.filter(InternDrive.isDocument)
    if documents.isEmpty {
      Section {
        emptyRow(
          "Nothing in Drive yet", symbol: "folder",
          detail:
            "Notes, the digest and thread rules appear here once \(intern.config.name) writes them."
        )
      }
    } else {
      Section {
        ForEach(documents) { file in
          Button {
            push(.document(intern: intern.id, path: file.path))
          } label: {
            HStack(alignment: .top, spacing: 12) {
              Image(systemName: "doc.text").font(.system(size: 17)).foregroundStyle(.secondary)
                .frame(width: 22).padding(.top, 1)
              VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                  Text(InternDrive.title(file.path)).foregroundStyle(.primary)
                  Text("v\(file.version)").font(.caption).monospacedDigit()
                    .foregroundStyle(.tertiary)
                }
                Text(InternDrive.preview(file.content)).font(.footnote)
                  .foregroundStyle(.secondary).lineLimit(2)
              }
              Spacer(minLength: 4)
              Image(systemName: "chevron.right").font(.system(size: 13, weight: .semibold))
                .foregroundStyle(.tertiary).padding(.top, 3)
            }
            .contentShape(Rectangle())
          }
          .buttonStyle(.plain)
        }
      } footer: {
        Text("Every edit keeps a version you can restore.")
      }
    }
  }

  // MARK: Manage

  private func manageMenu(_ intern: Intern) -> some View {
    Menu {
      Section {
        if intern.status == .active {
          Button("Pause", systemImage: "pause") {
            Task { await store.perform(.setStatus(.paused), on: intern, label: "Pause") }
          }
        } else {
          Button("Resume", systemImage: "play") {
            Task { await store.perform(.setStatus(.active), on: intern, label: "Resume") }
          }
        }
        Button("Start a fresh conversation", systemImage: "arrow.counterclockwise") {
          confirmation = .fresh
        }
      }
      Section {
        if intern.status != .stopped && intern.status != .archived {
          Button("Stop Intern", systemImage: "stop.circle") { confirmation = .stop }
        }
        if intern.status != .archived {
          Button("Archive Intern and threads", systemImage: "archivebox") {
            confirmation = .archive
          }
        }
        Button("Delete Intern…", systemImage: "trash", role: .destructive) {
          confirmation = .delete
        }
      }
    } label: {
      Label("Manage", systemImage: "ellipsis")
    }
    .tint(.primary)
    .disabled(store.busy[intern.id] != nil)
    .accessibilityIdentifier("intern-manage")
  }

  private var confirmationPresented: Binding<Bool> {
    Binding(get: { confirmation != nil }, set: { if !$0 { confirmation = nil } })
  }
  private func confirmationTitle(_ intern: Intern) -> String {
    switch confirmation {
    case .stop: return "Stop \(intern.config.name)?"
    case .archive: return "Archive \(intern.config.name)?"
    case .delete: return "Delete \(intern.config.name)?"
    case .fresh: return "Start a fresh conversation?"
    case nil: return ""
    }
  }
  private func confirmationButton(_ action: ManageAction) -> String {
    switch action {
    case .stop: return "Stop Intern"
    case .archive: return "Archive Intern and threads"
    case .delete: return "Delete Intern"
    case .fresh: return "Start fresh"
    }
  }
  private func confirmationMessage(_ action: ManageAction, intern: Intern) -> String {
    switch action {
    case .stop:
      return
        "Messages waiting to send are cancelled and running threads are interrupted. You can resume it later."
    case .archive:
      return "Its threads are archived too. You can resume the Intern later."
    case .delete:
      return "Its threads and documents are kept."
    case .fresh:
      return
        "\(intern.config.name) keeps its threads, documents and decisions. The current conversation moves to Earlier conversations."
    }
  }
  private func manage(_ action: ManageAction, intern: Intern) async {
    switch action {
    case .stop: await store.perform(.setStatus(.stopped), on: intern, label: "Stop")
    case .archive: await store.perform(.setStatus(.archived), on: intern, label: "Archive")
    case .fresh:
      await store.perform(.freshConversation, on: intern, label: "Fresh conversation")
    case .delete:
      if await store.perform(.delete, on: intern, label: "Delete") { close() }
    }
  }
  private func failurePresented(_ id: String) -> Binding<Bool> {
    Binding(
      get: { store.failure[id] != nil }, set: { if !$0 { store.failure.removeValue(forKey: id) } })
  }

  // MARK: Helpers

  private func reload(_ id: String) async {
    async let loadedEvents = try? store.events(id)
    async let loadedFiles = try? store.files(id)
    let (nextEvents, nextFiles) = await (loadedEvents, loadedFiles)
    if let nextEvents { events = nextEvents }
    if let nextFiles { files = nextFiles }
  }
  private func acknowledge(_ id: String, _ ids: [String]) async {
    await store.acknowledge(id, events: ids)
    events = events.map {
      var event = $0
      if ids.contains(event.id) { event.acknowledged = true }
      return event
    }
  }
  /// Who a report is from: its thread, or the issue it is about.
  private func reportSource(_ event: InternEvent, intern: Intern) -> String {
    guard !event.workerChatId.isEmpty else { return event.issueCode ?? intern.config.name }
    return store.title(
      of: event.workerChatId,
      fallback: intern.workers.first { $0.chatId == event.workerChatId }?.objective ?? "Thread")
  }
  private func projectName(_ spaceID: String) -> String {
    RepositoryChoice.projects(workspace.projects).first { $0.id == spaceID }?.title
      ?? "Repository"
  }
  private func modelLabel(_ model: InternModel) -> String {
    let harness = internHarnessName(model.harness)
    guard let name = model.model, !name.isEmpty else { return harness }
    return harness + " · " + name
  }
  private func emptyRow(_ title: String, symbol: String, detail: String) -> some View {
    VStack(spacing: 8) {
      Image(systemName: symbol).font(.system(size: 26)).foregroundStyle(.tertiary)
      Text(title).font(.headline)
      Text(detail).font(.subheadline).foregroundStyle(.secondary).multilineTextAlignment(.center)
    }
    .frame(maxWidth: .infinity).padding(.vertical, 20)
  }

  private func applyLaunchPreview() {
    #if DEBUG
      let arguments = ProcessInfo.processInfo.arguments
      if let index = arguments.firstIndex(of: "--intern-section"), index + 1 < arguments.count,
        let chosen = InternSection(rawValue: arguments[index + 1])
      {
        section = chosen
      }
    #endif
  }
}

/// A page's title and trailing actions, left off where another page owns the header.
private struct PageHeader<Actions: View>: ViewModifier {
  let title: String
  let enabled: Bool
  @ViewBuilder let actions: Actions
  func body(content: Content) -> some View {
    if enabled {
      content
        .navigationTitle(title)
        .compactNavigationTitle()
        .toolbar {
          ToolbarItem(placement: .primaryAction) { actions }
        }
    } else {
      content
    }
  }
}

extension InternNeedsYouItem {
  fileprivate var isDecision: Bool {
    if case .decision = self { return true }
    return false
  }
}

private struct InternHero: View {
  let intern: Intern
  let status: String
  let busy: String?
  @Binding var expandedPurpose: Bool
  let toggle: (InternStatus) -> Void
  var body: some View {
    VStack(alignment: .leading, spacing: 12) {
      HStack(spacing: 14) {
        InternTile(intern: intern, size: 56)
        VStack(alignment: .leading, spacing: 3) {
          Text(intern.config.name).font(.title3.weight(.bold)).lineLimit(2)
          HStack(spacing: 6) {
            Circle().fill(intern.status.tint).frame(width: 7, height: 7)
            Text(status).font(.subheadline).foregroundStyle(.secondary)
          }
        }
        Spacer(minLength: 8)
        if intern.status == .active || intern.status == .paused {
          let next: InternStatus = intern.status == .active ? .paused : .active
          Button {
            toggle(next)
          } label: {
            Group {
              if busy == "Pause" || busy == "Resume" {
                ProgressView().controlSize(.small)
              } else {
                Label(
                  next == .paused ? "Pause" : "Resume",
                  systemImage: next == .paused ? "pause.fill" : "play.fill")
              }
            }
            .font(.footnote.weight(.semibold)).foregroundStyle(.primary).frame(minWidth: 64)
          }
          .buttonStyle(.bordered).buttonBorderShape(.capsule).controlSize(.small).tint(.secondary)
          .disabled(busy != nil)
          .accessibilityIdentifier("intern-pause")
        }
      }
      let purpose = intern.config.purpose.trimmingCharacters(in: .whitespacesAndNewlines)
      if !purpose.isEmpty {
        Text(purpose).font(.subheadline).foregroundStyle(.secondary)
          .lineLimit(expandedPurpose ? nil : 3)
          .onTapGesture { withAnimation(.snappy) { expandedPurpose.toggle() } }
          .accessibilityHint(expandedPurpose ? "" : "Shows the full purpose")
      }
    }
  }
}

private struct ReportRow: View {
  let event: InternEvent
  let source: String
  let open: () -> Void
  var body: some View {
    Button(action: open) {
      HStack(alignment: .top, spacing: 10) {
        Circle().fill(event.acknowledged ? Color.clear : AppTheme.accent)
          .frame(width: 8, height: 8).padding(.top, 6)
        VStack(alignment: .leading, spacing: 3) {
          HStack(spacing: 6) {
            Image(systemName: symbol).font(.caption.weight(.semibold)).foregroundStyle(tint)
            Text(event.title).font(.subheadline.weight(event.acknowledged ? .regular : .semibold))
              .foregroundStyle(.primary)
          }
          Text(source).font(.caption).foregroundStyle(.secondary).lineLimit(1)
          let summary =
            (event.issueCode.map { String(event.summary.dropFirst($0.count + 1)) } ?? event.summary)
            .trimmingCharacters(in: .whitespacesAndNewlines)
          if !summary.isEmpty {
            Text(summary).font(.footnote).foregroundStyle(.secondary).lineLimit(3)
              .padding(.top, 1)
          }
        }
        Spacer(minLength: 0)
      }
      .contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .accessibilityElement(children: .combine)
    .accessibilityAddTraits(event.acknowledged ? [] : .isSelected)
  }
  private var symbol: String {
    switch event.kind {
    case "settled": return "checkmark.circle.fill"
    case "needsInput": return "questionmark.circle.fill"
    case "failed": return "xmark.octagon.fill"
    case "interrupted": return "pause.circle.fill"
    default: return "info.circle.fill"
    }
  }
  private var tint: Color {
    switch event.kind {
    case "settled": return .green
    case "needsInput": return .orange
    case "failed": return .red
    default: return .secondary
    }
  }
}

private struct UnconfirmedRow: View {
  let store: InternStore
  let pending: UnconfirmedInternCommand
  var body: some View {
    HStack(alignment: .top, spacing: 10) {
      Image(systemName: "exclamationmark.arrow.triangle.2.circlepath").foregroundStyle(.orange)
      VStack(alignment: .leading, spacing: 4) {
        Text("Couldn’t confirm “\(pending.label)”").font(.subheadline.weight(.semibold))
        Text(
          "Your computer may already have applied it. Retrying is safe: it sends the same request."
        )
        .font(.footnote).foregroundStyle(.secondary)
        HStack(spacing: 16) {
          Button("Retry") { Task { await store.retry(pending) } }.fontWeight(.semibold)
            .disabled(store.busy[pending.command.internId] != nil)
          Button("Dismiss") { store.dismiss(pending) }.foregroundStyle(.secondary)
        }
        .buttonStyle(.borderless).font(.subheadline).padding(.top, 2)
      }
    }
  }
}

/// A single text answer: decisions, thread messages and issue replies.
struct InternAnswerSheet: View {
  let title: String
  let prompt: String
  let placeholder: String
  let action: String
  var footnote: String? = nil
  let submit: (String) async -> Bool
  @Environment(\.dismiss) private var dismiss
  @State private var text = ""
  @State private var sending = false
  @FocusState private var focused: Bool
  var body: some View {
    NavigationStack {
      Form {
        Section {
          Text(prompt).font(.body).textSelection(.enabled)
        }
        Section {
          TextField(placeholder, text: $text, axis: .vertical).lineLimit(3...10)
            .focused($focused)
        } footer: {
          if let footnote { Text(footnote) }
        }
      }
      .formStyle(.grouped)
      .navigationTitle(title)
      .compactNavigationTitle()
      .toolbar {
        ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
        ToolbarItem(placement: .confirmationAction) {
          Button(action) {
            sending = true
            Task {
              let sent = await submit(text.trimmingCharacters(in: .whitespacesAndNewlines))
              sending = false
              if sent { dismiss() }
            }
          }
          .disabled(sending || text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }
      }
      .onAppear { focused = true }
    }
    .presentationDetents([.medium, .large])
  }
}

extension View {
  /// The grouped list Intern pages use.
  @ViewBuilder func internList() -> some View {
    #if os(iOS)
      listStyle(.insetGrouped).listSectionSpacing(.compact)
        .scrollContentBackground(.hidden).background(AppTheme.surface)
    #else
      listStyle(.inset).scrollContentBackground(.hidden).background(AppTheme.surface)
    #endif
  }
}
