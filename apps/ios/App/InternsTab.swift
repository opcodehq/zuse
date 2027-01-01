import SwiftUI
import ZuseCore

/// The Interns tab: one row per Intern, like a message list. Opening one opens its
/// conversation; its threads, issues and docs live on its overview page.
struct InternsListView: View {
  let workspace: WorkspaceModel
  let open: (String) -> Void
  let connect: () -> Void
  /// The wide list: each Intern's threads fold out under it, with their issues and pull
  /// requests. Picking a thread opens it inside its Intern.
  var openThread: ((String, InternWorker?) -> Void)? = nil
  @State private var filter: ArchiveFilter = .active
  /// Interns folded or unfolded by hand, against their default (open while active).
  @State private var toggled: Set<String> = []
  /// The open New Intern sheet, with the idea it starts from when one was picked.
  @State private var creating: NewInternRequest?
  private var store: InternStore { workspace.interns }

  private var visible: [Intern] {
    store.interns.filter { intern in
      switch filter {
      case .active: return intern.status != .archived
      case .archived: return intern.status == .archived
      case .all: return true
      }
    }
  }

  var body: some View {
    List {
      if filter != .active {
        FilterChip(title: filter == .archived ? "Archived" : "All Interns", prominent: true)
          .onTapGesture { filter = .active }
          .accessibilityHint("Shows active Interns again")
          .internsRow().padding(.vertical, 4)
      }
      ForEach(visible) { intern in
        if openThread != nil {
          outline(intern)
        } else {
          row(intern)
        }
      }
      if visible.isEmpty {
        emptyState.internsRow().padding(.top, firstRun ? 36 : 72).padding(.bottom, 24)
      }
    }
    .listStyle(.plain)
    .contentMargins(.top, 4, for: .scrollContent)
    .scrollContentBackground(.hidden)
    .background(AppTheme.surface)
    .navigationTitle("Interns")
    .compactNavigationTitle()
    .modifier(
      PrimaryActions(separate: openThread != nil) {
        Button("New Intern", systemImage: "plus") { creating = NewInternRequest() }
          .disabled(!canCreate)
          .accessibilityIdentifier("new-intern")
      } trailing: {
        Menu {
          Picker("Show", selection: $filter) {
            Label("Active", image: AppIcon.intern).tag(ArchiveFilter.active)
            Label("Archived", systemImage: "archivebox").tag(ArchiveFilter.archived)
            Label("All Interns", systemImage: "tray.full").tag(ArchiveFilter.all)
          }
        } label: {
          Label("Show", systemImage: "ellipsis")
        }
        .accessibilityIdentifier("interns-filter")
      }
    )
    .tint(.primary)
    .sheet(item: $creating) { request in
      NewInternSheet(workspace: workspace, starter: request.starter) { id in
        creating = nil
        open(id)
      }
    }
    .refreshable { await workspace.refreshSessionCatalog() }
    .onAppear {
      #if DEBUG
        let arguments = ProcessInfo.processInfo.arguments
        // `--new-intern-starter=<0-2>` opens the sheet from one of the first-run ideas.
        if let index = arguments.first(where: { $0.hasPrefix("--new-intern-starter=") })
          .flatMap({ Int($0.dropFirst(21)) }), InternStarter.all.indices.contains(index)
        {
          creating = NewInternRequest(starter: InternStarter.all[index])
        }
        if arguments.contains("--new-intern-preview") && creating == nil {
          creating = NewInternRequest()
        }
      #endif
    }
  }

  private func row(_ intern: Intern) -> some View {
    let coordinator = store.chats[intern.coordinatorChatId]
    return Button {
      open(intern.id)
    } label: {
      InternListRow(
        intern: intern, working: store.workingCount(intern),
        busy: store.busy[intern.id] != nil, preview: coordinator?.lastMessagePreview,
        updated: coordinator?.lastMessageAt)
    }
    .buttonStyle(.plain)
    .internsRow()
    .contextMenu { rowActions(intern) }
  }

  /// Most threads a folded-out Intern lists before pointing at its overview.
  private static let threadLimit = 6

  @ViewBuilder private func outline(_ intern: Intern) -> some View {
    let coordinator = store.chats[intern.coordinatorChatId]
    let threads = store.orderedThreads(intern)
    let expanded = !threads.isEmpty && isExpanded(intern)
    Button {
      open(intern.id)
    } label: {
      InternOutlineRow(
        intern: intern, working: store.workingCount(intern),
        busy: store.busy[intern.id] != nil, preview: coordinator?.lastMessagePreview,
        updated: coordinator?.lastMessageAt, threadCount: threads.count, expanded: expanded
      ) {
        withAnimation(.snappy(duration: 0.25)) { toggled.formSymmetricDifference([intern.id]) }
      }
    }
    .buttonStyle(.plain)
    .outlineRow()
    .contextMenu { rowActions(intern) }
    .accessibilityIdentifier("intern-row-\(intern.id)")
    if expanded {
      ForEach(threads.prefix(Self.threadLimit)) { worker in
        Button {
          openThread?(intern.id, worker)
        } label: {
          InternThreadOutlineRow(
            intern: intern, worker: worker,
            title: store.title(of: worker.chatId, fallback: worker.objective),
            rank: store.rank(of: worker), updated: store.chats[worker.chatId]?.lastMessageAt,
            known: workspace.pullRequests.known)
        }
        .buttonStyle(.plain)
        .outlineRow()
      }
      if threads.count > Self.threadLimit {
        Button {
          openThread?(intern.id, nil)
        } label: {
          Text("See all \(threads.count) threads").font(.system(size: 14, weight: .medium))
            .foregroundStyle(.secondary)
            .padding(.leading, InternOutlineRow.textInset).frame(minHeight: 32)
        }
        .buttonStyle(.plain)
        .outlineRow()
      }
    }
  }

  /// Active Interns open with their threads showing; paused and archived ones stay folded.
  private func isExpanded(_ intern: Intern) -> Bool {
    (intern.status == .active) != toggled.contains(intern.id)
  }

  /// Nothing made yet and nothing in the way of making one.
  private var firstRun: Bool {
    filter != .archived && store.interns.isEmpty && (store.preview || store.available)
      && (store.loaded || store.preview) && store.loadProblem == nil
      && (store.preview || workspace.connectionState == "Connected")
  }

  private var canCreate: Bool {
    store.preview || (store.available && workspace.connectionState == "Connected")
  }

  @ViewBuilder private func rowActions(_ intern: Intern) -> some View {
    if intern.status == .active || intern.status == .paused {
      let pausing = intern.status == .active
      Button(pausing ? "Pause" : "Resume", systemImage: pausing ? "pause" : "play") {
        Task {
          await store.perform(
            .setStatus(pausing ? .paused : .active), on: intern,
            label: pausing ? "Pause" : "Resume")
        }
      }
    }
    if intern.status == .archived {
      Button("Restore", systemImage: "arrow.uturn.backward") {
        Task { await store.perform(.setStatus(.active), on: intern, label: "Resume") }
      }
    }
  }

  @ViewBuilder private var emptyState: some View {
    if filter == .archived {
      InternsEmptyState(
        symbol: "archivebox", title: "No archived Interns",
        detail: "Interns you archive show up here, ready to resume.")
    } else if store.available && !store.loaded {
      LoadingRows().padding(.top, -60)
    } else if store.interns.isEmpty, let problem = store.loadProblem {
      InternsEmptyState(
        symbol: "exclamationmark.triangle", title: "Couldn’t load Interns",
        detail: "\(workspace.internsComputerName ?? "This computer") didn’t send its Interns "
          + "(\(problem)). Retrying automatically.")
    } else if workspace.connectionState == "Connected" && !store.available && !store.preview {
      InternsEmptyState(
        symbol: "arrow.down.circle", title: "Update Zuse to use Interns",
        detail:
          "\(workspace.internsComputerName ?? "This computer") runs a version of Zuse without Interns."
      )
    } else if store.interns.isEmpty && (store.available || store.preview) {
      InternFirstRun { idea in
        creating = NewInternRequest(starter: idea)
      }
    } else if store.available || store.preview {
      InternsEmptyState(
        symbol: AppIcon.intern, title: "No active Interns",
        detail: "Paused and archived Interns are under All Interns."
      )
    } else if let computer = workspace.recentComputer {
      InternsEmptyState(
        symbol: "desktopcomputer", title: "Interns run on your computer",
        detail: "Reconnect to \(computer.displayName) to see its Interns and start new ones."
      ) {
        Button {
          workspace.openRemote(computer)
        } label: {
          Label("Reconnect to \(computer.displayName)", systemImage: "arrow.clockwise")
            .lineLimit(1).frame(maxWidth: 300)
        }
        .brandProminentButton().controlSize(.large)
        .buttonBorderShape(.capsule)
        .disabled(workspace.connectionState == "Connecting…")
      }
    } else if workspace.isCloudActive {
      InternsEmptyState(
        symbol: "desktopcomputer", title: "Interns run on your computer",
        detail: "Open one of your computers to see its Interns.")
    } else {
      InternsEmptyState(
        symbol: "desktopcomputer", title: "Interns run on your computer",
        detail: "Connect your computer to see its Interns and start new ones."
      ) {
        Button(action: connect) {
          Label("Add computer", systemImage: "plus").frame(maxWidth: 260)
        }
        .brandProminentButton().controlSize(.large)
        .buttonBorderShape(.capsule)
      }
    }
  }
}

/// A centred empty state with an optional action.
struct InternsEmptyState<Action: View>: View {
  let symbol: String
  let title: String
  let detail: String
  @ViewBuilder var action: Action
  var body: some View {
    VStack(spacing: 10) {
      AppIcon(name: symbol, size: 34, weight: .light).foregroundStyle(.tertiary)
        .padding(.bottom, 4)
      Text(title).font(.title3.weight(.semibold)).multilineTextAlignment(.center)
      Text(detail).font(.subheadline).foregroundStyle(.secondary).multilineTextAlignment(.center)
        .frame(maxWidth: 320)
      action.padding(.top, 10)
    }
    .frame(maxWidth: .infinity).padding(.horizontal, 24)
  }
}

extension InternsEmptyState where Action == EmptyView {
  init(symbol: String, title: String, detail: String) {
    self.init(symbol: symbol, title: title, detail: detail) { EmptyView() }
  }
}

/// An Intern's face on a soft tile of its own colour, or its picture.
struct InternTile: View {
  let intern: Intern
  var size: CGFloat = 40
  var body: some View {
    let (_, color) = InternMascots.resolve(intern.avatar)
    let shape = RoundedRectangle(cornerRadius: size * 0.27, style: .continuous)
    ZStack {
      shape.fill(Color(hex: color.body).opacity(0.16))
      if intern.config.avatarImage != nil {
        InternAvatarView(intern: intern, size: size).clipShape(shape)
      } else {
        InternMascotView(
          avatar: intern.avatar, resting: intern.status != .active, size: size * 0.72)
      }
    }
    .frame(width: size, height: size)
    .overlay { shape.strokeBorder(Color.primary.opacity(0.06), lineWidth: 0.5) }
    .accessibilityHidden(true)
  }
}

/// An Intern as a conversation: face, name and time, then the latest message.
struct InternListRow: View {
  let intern: Intern
  let working: Int
  let busy: Bool
  let preview: String?
  let updated: Date?
  var body: some View {
    HStack(alignment: .center, spacing: 12) {
      InternTile(intern: intern, size: 40)
      VStack(alignment: .leading, spacing: 2) {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
          Text(intern.config.name).font(.system(size: 17, weight: .medium)).lineLimit(1)
            .foregroundStyle(.primary)
          Spacer(minLength: 6)
          if let updated {
            Text(CompactTime.label(updated)).font(.system(size: 13))
              .foregroundStyle(.secondary).monospacedDigit()
          }
        }
        HStack(spacing: 6) {
          Text(detail).font(.system(size: 15)).foregroundStyle(.secondary).lineLimit(1)
          Spacer(minLength: 6)
          if busy {
            ProgressView().controlSize(.mini)
          } else if intern.needsYouCount > 0 {
            InternNeedsYouBadge(count: intern.needsYouCount)
          }
        }
      }
    }
    .padding(.vertical, 8).contentShape(Rectangle())
    .accessibilityElement(children: .combine)
    .accessibilityLabel(accessibilityLabel)
    .accessibilityHint("Opens this Intern’s conversation")
  }
  private var detail: String { Self.detail(intern: intern, preview: preview, working: working) }
  /// Paused or archived first, then the latest message, then what is running.
  static func detail(intern: Intern, preview: String?, working: Int) -> String {
    if intern.status != .active { return intern.status.label }
    let text = preview?.split(whereSeparator: \.isNewline).joined(separator: " ")
      .trimmingCharacters(in: .whitespaces)
    if let text, !text.isEmpty { return text }
    if working > 0 { return working == 1 ? "1 thread working" : "\(working) threads working" }
    return intern.config.purpose.isEmpty ? "No messages yet" : intern.config.purpose
  }
  private var accessibilityLabel: String {
    var parts = [intern.config.name, detail]
    let needs = intern.needsYouCount
    if needs > 0 {
      parts.append(needs == 1 ? "1 thing waiting for you" : "\(needs) things waiting for you")
    }
    return parts.joined(separator: ", ")
  }
}

extension View {
  /// Row metrics for the Interns list.
  func internsRow(selected: Bool = false) -> some View {
    listRowInsets(EdgeInsets(top: 0, leading: 16, bottom: 0, trailing: 16))
      .listRowSeparator(.hidden).listRowBackground(SelectedRowBackground(selected: selected))
  }
}

// MARK: - New Intern

/// One showing of the New Intern sheet.
struct NewInternRequest: Identifiable {
  let id = UUID()
  var starter: InternStarter? = nil
}

/// Name an Intern, pick its project and model, and give it a face.
struct NewInternSheet: View {
  let workspace: WorkspaceModel
  /// An idea from the first-run screen that fills in the name, purpose and face.
  var starter: InternStarter? = nil
  let created: (String) -> Void
  @Environment(\.dismiss) private var dismiss
  @State private var draft = InternDraft()
  @State private var catalog: [ModelProvider] = []
  @State private var catalogFailed = false
  @State private var creating = false
  @State private var failure: String?
  @FocusState private var nameFocused: Bool

  private var projects: [ProjectRow] {
    workspace.projects.filter { $0.id != CanonicalWorkspace.projectless }
  }
  private var modelKey: Binding<String> {
    Binding(
      get: { (draft.harness ?? "") + "\n" + (draft.model ?? "") },
      set: { value in
        let parts = value.split(separator: "\n", maxSplits: 1, omittingEmptySubsequences: false)
        draft.harness = parts.first.map(String.init)
        draft.model = parts.count > 1 ? String(parts[1]) : nil
      })
  }

  var body: some View {
    NavigationStack {
      Form {
        Section {
          VStack(spacing: 18) {
            InternFace(avatar: draft.avatar, size: 92)
              .animation(.snappy, value: draft.avatar)
              .accessibilityHidden(true)
            InternLookPicker(avatar: $draft.avatar)
              .padding(.horizontal, -20)
          }
          .frame(maxWidth: .infinity).padding(.top, 4).padding(.bottom, 2)
          .listRowBackground(Color.clear)
          .listRowInsets(EdgeInsets(top: 0, leading: 20, bottom: 0, trailing: 20))
        }
        Section {
          TextField("Name it, like Release lead", text: $draft.name)
            .font(.system(size: 17)).focused($nameFocused).submitLabel(.done)
            .accessibilityIdentifier("new-intern-name")
        } header: {
          Text("Name")
        }
        Section {
          TextField(
            "Keep main green and ship a release every Friday", text: $draft.purpose,
            axis: .vertical
          )
          .lineLimit(3...6)
          .accessibilityIdentifier("new-intern-purpose")
        } header: {
          Text("What it looks after")
        } footer: {
          Text("Optional. Becomes its instructions; you can change them later from its Drive.")
        }
        Section {
          Picker(selection: $draft.projectID) {
            if draft.projectID == nil { Text("Choose").tag(String?.none) }
            ForEach(RepositoryChoice.projects(projects)) { choice in
              Text(choice.title).tag(String?.some(choice.id))
            }
          } label: {
            FormRowLabel(title: "Project", symbol: "folder")
          }
          .tint(.secondary)
          LabeledContent {
            HStack(spacing: 6) {
              if let state = workspace.computersIndicator {
                ComputerStatusDot(state: state, size: 7)
              }
              Text(workspace.connectedComputer ?? "This computer").foregroundStyle(.secondary)
                .lineLimit(1)
            }
          } label: {
            FormRowLabel(title: "Runs on", symbol: "desktopcomputer")
          }
          modelPicker.tint(.secondary)
        } header: {
          Text("Where it works")
        } footer: {
          Text("The Intern and its threads work in this project’s repository.")
        }
        if let failure {
          Section {
            Label(failure, systemImage: "exclamationmark.triangle").font(.footnote)
              .foregroundStyle(.red)
          }
        }
      }
      .formStyle(.grouped)
      .scrollContentBackground(.hidden).background(AppTheme.surface)
      .navigationTitle("New Intern").compactNavigationTitle()
      .toolbar {
        ToolbarItem(placement: .cancellationAction) { SheetCloseButton { dismiss() } }
        ToolbarItem(placement: .confirmationAction) {
          Button {
            create()
          } label: {
            if creating {
              ProgressView()
            } else {
              Label("Create", systemImage: "checkmark")
            }
          }
          .buttonStyle(.borderedProminent).tint(AppTheme.accent)
          .disabled(!draft.isValid || creating)
          .accessibilityIdentifier("create-intern")
        }
      }
      .interactiveDismissDisabled(creating)
      // Opened while the computer is still connecting, it fills in once the lists arrive.
      .task(id: workspace.connectionState) { if catalog.isEmpty { await loadCatalog() } }
      .onChange(of: projects.map(\.id)) { chooseDefaultProject() }
      .onAppear {
        chooseDefaultProject()
        if let starter, draft.name.isEmpty {
          draft.name = starter.name
          draft.purpose = starter.purpose
          draft.avatar = starter.avatar
        }
        #if DEBUG
          if ProcessInfo.processInfo.arguments.contains("--new-intern-preview") && starter == nil {
            draft.name = "Release lead"
          }
        #endif
        nameFocused = draft.name.isEmpty
      }
    }
    .nativeSheetSize(width: 460, height: 620)
  }

  @ViewBuilder private var modelPicker: some View {
    if catalog.isEmpty {
      LabeledContent {
        if catalogFailed {
          Text("Unavailable").foregroundStyle(.secondary)
        } else {
          ProgressView().controlSize(.small)
        }
      } label: {
        FormRowLabel(title: "Model", symbol: "sparkles")
      }
    } else {
      Picker(selection: modelKey) {
        ForEach(catalog) { provider in
          Section(provider.name) {
            ForEach(provider.models) { model in
              Text(model.label).tag(provider.id + "\n" + model.id)
            }
          }
        }
      } label: {
        FormRowLabel(title: "Model", symbol: "sparkles")
      }
    }
  }

  private func chooseDefaultProject() {
    guard draft.projectID == nil else { return }
    draft.projectID =
      (workspace.selectedProject.flatMap { selected in
        projects.first { $0.id == selected.id }
      } ?? projects.first)?.id
  }

  private func loadCatalog() async {
    var providers: [ModelProvider] = []
    #if DEBUG
      if workspace.internHome.preview {
        providers = (try? WorkspaceModel.previewModelCatalog()) ?? []
      }
    #endif
    if providers.isEmpty, let rpc = workspace.rpc {
      providers = (try? await ModelProvider.load(rpc)) ?? []
    }
    catalog = providers
    catalogFailed = providers.isEmpty
    #if DEBUG
      // `--new-intern-submit=<model>` picks that model and presses Create, to check creating
      // against a paired computer end to end.
      if let model = ProcessInfo.processInfo.arguments.first(where: {
        $0.hasPrefix("--new-intern-submit=")
      })?.dropFirst(20),
        let provider = providers.first(where: { $0.models.contains { $0.id == model } })
      {
        draft.harness = provider.id
        draft.model = String(model)
        try? await Task.sleep(for: .seconds(2))
        create()
        return
      }
    #endif
    guard draft.harness == nil else { return }
    let preferred =
      providers.first { $0.id.lowercased().contains("claude") } ?? providers.first
    draft.harness = preferred?.id
    draft.model = preferred?.defaultModel
  }

  private func create() {
    failure = nil
    creating = true
    Task {
      defer { creating = false }
      do {
        let id = try await workspace.internHome.create(draft)
        created(id)
      } catch {
        failure = error.localizedDescription
      }
    }
  }
}
