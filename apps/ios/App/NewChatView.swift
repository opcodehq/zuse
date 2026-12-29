import SwiftUI
import ZuseCore

enum NewChatSheet: String, Identifiable {
  case add, model, repository
  var id: String { rawValue }
}

/// The message being written. It outlives switching computers and leaving the page, so nothing
/// typed or added is lost.
@MainActor @Observable
final class NewChatDraft {
  static let shared = NewChatDraft()
  var text = ""
  var files: [ComposerFile] = []
  var plan = false
  /// The sheet that is open. The page presents it: SwiftUI rebuilds a sheet presented from inside
  /// the page's stacks on every update, which closes whatever it presents (the photo picker).
  var sheet: NewChatSheet?
  /// Why a file couldn't be added.
  var problem: String?
  private(set) var addingFiles = false
  /// The keyboard was up, so the composer that replaces this one takes it.
  var writing = false
  /// The page's first composer has taken the keyboard; later ones wait to be tapped.
  var focusedOnce = false

  func add(_ load: @escaping @MainActor () async throws -> [ComposerFile]) {
    guard !addingFiles else { return }
    addingFiles = true
    problem = nil
    Task {
      defer { addingFiles = false }
      do {
        let added = try await load()
        withAnimation(.snappy(duration: 0.25)) { files += added }
      } catch { problem = error.localizedDescription }
    }
  }
  /// What was being written when a saved message took its place.
  @ObservationIgnored private var setAside: (text: String, files: [ComposerFile])?

  /// Shows a message that didn't go through, to send again.
  func show(saved message: String) {
    func trimmed(_ text: String) -> String { text.trimmingCharacters(in: .whitespacesAndNewlines) }
    guard trimmed(text) != trimmed(message) else { return }
    if setAside == nil, !trimmed(text).isEmpty || !files.isEmpty { setAside = (text, files) }
    text = message
    files = []
  }
  /// Brings back what `show(saved:)` replaced, once that message is discarded.
  func restore() {
    guard let setAside else { return }
    (text, files) = setAside
    self.setAside = nil
  }
  /// Clears a message that went through, unless it was changed since into another one.
  func clear(sent message: String, files sent: [String]) {
    func matches(_ text: String, _ files: [ComposerFile]) -> Bool {
      text.trimmingCharacters(in: .whitespacesAndNewlines)
        == message.trimmingCharacters(in: .whitespacesAndNewlines) && files.map(\.id) == sent
    }
    if let setAside, matches(setAside.text, setAside.files) { self.setAside = nil }
    if matches(text, files) { clear() }
  }
  /// Starts the next message.
  func clear() {
    (text, files) = setAside ?? ("", [])
    setAside = nil
    plan = false
    problem = nil
  }
  /// Signing out leaves nothing behind for the next account.
  func erase() {
    setAside = nil
    clear()
    reset()
  }
  /// A page opens with the keyboard and sheets down.
  func reset() {
    sheet = nil
    problem = nil
    writing = false
    focusedOnce = false
  }
}

struct NewChatView: View {
  let workspace: WorkspaceModel
  let draft: NewChatDraft
  let destination: AnyView
  var busyChanged: (Bool) -> Void = { _ in }
  var finish: () -> Void = {}
  @State private var project = ""
  @State private var provider = NewChatMemory.shared.choices.agent ?? ""
  @State private var model = NewChatMemory.shared.choices.model ?? ""
  @State private var modelOptions: [String: String] = [:]
  @State private var mode = NewChatMemory.shared.choices.freshWorktree ? "fresh" : "main"
  @State private var branch = ""
  @State private var worktree = ""
  @State private var access = NewChatMemory.shared.choices.access
  @State private var catalog: [ModelProvider] = []
  @State private var branches: [GitBranch] = []
  @State private var worktrees: [JSONValue] = []
  @State private var failure: String?
  @State private var sourceFailure: String?
  @State private var creating = false
  @State private var loadingCatalog = false
  @State private var catalogReload = 0
  @State private var loadingSources = false
  @State private var scope: String?
  @State private var intent: ChatCreation?
  @State private var uncertainBranch = false
  /// Files already on this computer, so a retry doesn't send them again.
  @State private var uploaded: [String: JSONValue] = [:]
  @State private var uploading = false
  private var memory: NewChatMemory { .shared }
  private var intentKey: String? {
    scope.map { "create-chat:" + ArchiveStore.storageID($0) }
  }
  private var connected: Bool {
    scope == workspace.operationScope && workspace.connectionState == "Connected"
  }
  private var runtimeMode: String {
    AccessLevel.resolved(access, for: provider)
  }
  private var repositories: [RepositoryChoice] {
    RepositoryChoice.projects(workspace.projects)
  }
  private var creationProgress: NewChatProgress? {
    guard creating else { return nil }
    let detail: String? =
      switch mode {
      case "fresh": "Creating a new worktree"
      case "branch": "Checking out " + (branches.first { $0.id == branch }?.name ?? "the branch")
      default: nil
      }
    var steps = [
      NewChatProgress.Step(
        id: "chat", title: "Starting chat", detail: detail, state: uploading ? .pending : .active)
    ]
    if !draft.files.isEmpty {
      steps.insert(
        .init(id: "files", title: "Adding files", state: uploading ? .active : .done), at: 0)
    }
    return NewChatProgress(
      title: "Setting up your chat", steps: steps,
      prompt: draft.text.trimmingCharacters(in: .whitespacesAndNewlines))
  }
  var body: some View {
    NewChatPage(progress: creationProgress) {
      if let failure = failure ?? draft.problem {
        NewChatNotice(
          text: failure, failed: true,
          action: catalog.isEmpty && connected ? ("Retry", { catalogReload += 1 }) : nil)
      }
      if workspace.connectionIssue || workspace.connectionNoticeVisible {
        NewChatNotice(text: workspace.connectionProblem ?? workspace.connectionState)
      }
      if catalog.isEmpty, !loadingCatalog, connected, failure == nil {
        NewChatNotice(
          text: "No models available on this computer.",
          action: ("Retry", { catalogReload += 1 }))
      }
      if let sourceFailure {
        NewChatNotice(text: sourceFailure, action: ("Retry", { Task { await loadSources() } }))
      }
      if intent != nil, !creating {
        NewChatNotice(
          text: "Your last message didn’t go through. Send it again?", action: ("Discard", discard))
      }
    } selectors: {
      HStack(spacing: 8) {
        destination
        RepositoryChip(
          title: "Project", choices: repositories, selected: project,
          placeholder: "Choose a project", draft: draft
        )
        .disabled(intent != nil || creating)
      }
      HStack(spacing: 8) {
        sourceMenu
        AccessChip(
          agent: provider, access: Binding(get: { runtimeMode }, set: { chooseAccess($0) })
        )
        .disabled(intent != nil || creating)
      }
    } composer: {
      NewChatComposer(
        draft: draft, enabled: canCreate, busy: creating, editable: intent == nil
      ) {
        modelButton
      } submit: {
        Task { await create() }
      }
    }
    .composerDrop(enabled: { !creating && intent == nil && !draft.addingFiles }, add: draft.add)
    .newChatSheet(draft) { sheet in
      switch sheet {
      case .add:
        AddToMessageSheet(hasRows: true, add: draft.add) {
          Section { PlanModeRow(draft: draft) }
        }
      case .model: models.sheet
      case .repository:
        RepositorySheet(
          title: "Project", choices: repositories, selected: project, select: choose
        ) { AddProjectView(workspace: workspace) }
      }
    }
    .onChange(of: creating) { _, value in busyChanged(value) }
    .onChange(of: workspace.projects) { pickProject() }
    .onChange(of: workspace.modelCatalog) { _, updated in
      if catalog.isEmpty, !updated.isEmpty { applyCatalog(updated) }
    }
    .task(
      id: "\(workspace.connectionState == "Connected"):\(workspace.rpc != nil):\(catalogReload)"
    ) {
      if workspace.rpc != nil, catalog.isEmpty { await load(force: catalogReload > 0) }
    }
    .task(id: project) { await loadSources() }
  }
  private var models: ModelPicker {
    ModelPicker(
      catalog: catalog, providerID: provider, modelID: model, newChat: true,
      modelOptions: $modelOptions, logins: workspace.focused?.agentLogins ?? [], account: account,
      selectAccount: { memory.choices.pick(account: $0.id, for: $0.agent, place: scope ?? "") },
      refresh: { workspace.focused?.refreshLogins() }
    ) { providerID, modelID in
      provider = providerID
      model = modelID
    }
  }
  /// The account last picked here for this agent, unless it was removed from the computer since.
  private var account: String? {
    guard let picked = memory.choices.account(for: provider, place: scope ?? "") else { return nil }
    let removed = workspace.focused?.agentLogins.map { !$0.contains { $0.id == picked } } ?? false
    return removed ? nil : picked
  }
  private var modelButton: some View {
    HStack(spacing: 0) {
      if loadingCatalog && catalog.isEmpty {
        ProgressView().controlSize(.small).padding(.trailing, 4)
      }
      models.button {
        draft.sheet = .model
        models.refresh()
      }
      models.reasoningMenu()
    }
    .disabled(intent != nil || creating || catalog.isEmpty)
  }

  // MARK: Where the chat works

  /// The project's own folder, or a worktree that leaves it alone. Outside a project there is
  /// nothing to copy.
  private var local: Bool {
    mode == "main" || (mode == "fresh" && project == CanonicalWorkspace.projectless)
  }
  private var sourceLabel: String {
    if local { return "Local" }
    return switch mode {
    case "branch": branches.first { $0.id == branch }?.name ?? "Choose a branch"
    case "existing":
      worktrees.first { $0["id"].string == worktree }.map(Self.name) ?? "Choose a worktree"
    default: "New worktree"
    }
  }
  private var sourceMenu: some View {
    let current = branches.first { $0.current }?.name
    return Menu {
      MenuChoice(
        title: "Local",
        detail: current.map { "On \($0)" } ?? "Your project folder",
        icon: "folder", selected: local
      ) { source.wrappedValue = "main" }
      if project != CanonicalWorkspace.projectless {
        MenuChoice(
          title: "New worktree", detail: "Own copy and branch",
          icon: "square.split.2x1", selected: !local && mode == "fresh"
        ) { source.wrappedValue = "fresh" }
      }
      let others = branches.filter { !$0.current }
      if !others.isEmpty {
        Menu("From a branch", systemImage: "arrow.triangle.branch") {
          Picker("Branch", selection: source) {
            ForEach(others) { Text($0.name).tag("branch|" + $0.id) }
          }.pickerStyle(.inline).labelsHidden()
        }
      }
      if !worktrees.isEmpty {
        Menu("Existing worktree", systemImage: "square.stack") {
          Picker("Worktree", selection: source) {
            ForEach(worktrees, id: \.["id"].string) { row in
              Text(Self.name(row)).tag("existing|" + (row["id"].string ?? ""))
            }
          }.pickerStyle(.inline).labelsHidden()
        }
      }
    } label: {
      SetupChip(
        icon: local ? "folder" : mode == "branch" ? "arrow.triangle.branch" : "square.split.2x1",
        title: sourceLabel)
    }
    .buttonStyle(.plain).menuOrder(.fixed)
    .accessibilityLabel("Work in: " + sourceLabel).accessibilityIdentifier("new-chat-source")
    .disabled(intent != nil || creating || project.isEmpty)
  }
  private static func name(_ worktree: JSONValue) -> String {
    worktree["branch"].string ?? worktree["name"].string ?? "Worktree"
  }
  /// `mode`, with the chosen branch or worktree after a bar.
  private var source: Binding<String> {
    Binding {
      switch mode {
      case "branch": "branch|" + branch
      case "existing": "existing|" + worktree
      default: mode
      }
    } set: { value in
      let parts = value.split(separator: "|", maxSplits: 1).map(String.init)
      mode = parts[0]
      switch mode {
      case "branch": branch = parts.count > 1 ? parts[1] : ""
      case "existing": worktree = parts.count > 1 ? parts[1] : ""
      default: memory.choices.freshWorktree = mode == "fresh"
      }
    }
  }

  // MARK: Choices

  private func choose(_ id: String) {
    project = id
    rememberProject()
  }
  private func chooseAccess(_ level: String) {
    access = level
    memory.choices.access = level
  }
  private func rememberProject() {
    guard let row = workspace.projects.first(where: { $0.id == project }), let scope else { return }
    memory.choices.pick(
      project: row.id, repository: row.remoteRepository ?? row.repositoryId, place: scope)
  }
  /// The last repository when this computer has it, else the project last used here.
  private func pickProject() {
    guard intent == nil, !workspace.projects.contains(where: { $0.id == project }) else { return }
    let rows = workspace.projects.map {
      (id: $0.id, repository: $0.remoteRepository ?? $0.repositoryId)
    }
    project =
      memory.choices.project(in: rows, place: scope ?? "")
      ?? workspace.selectedProject.flatMap { picked in rows.first { $0.id == picked.id }?.id }
      ?? rows.first?.id ?? ""
  }
  private func discard() {
    do {
      if let intentKey { try Vault.write(nil, key: intentKey) }
      intent = nil
      draft.restore()
    } catch { failure = error.localizedDescription }
  }
  private var canCreate: Bool {
    connected && !creating && !draft.addingFiles && !project.isEmpty && !model.isEmpty
      && catalog.contains { $0.id == provider }
      && (intent != nil
        || ((mode != "branch" || (!branch.isEmpty && !uncertainBranch))
          && (mode != "existing" || !worktree.isEmpty)))
  }
  private func applyCatalog(_ loaded: [ModelProvider]) {
    catalog = loaded
    if intent == nil, let agent = memory.choices.agent(in: loaded) {
      provider = agent.id
      model = memory.choices.model(in: agent)
      modelOptions = memory.choices.options(in: agent, model: model)
    }
  }
  private func load(force: Bool = false) async {
    failure = nil
    scope = workspace.operationScope
    pickProject()
    let requestedScope = scope
    loadingCatalog = true
    defer { loadingCatalog = false }
    do {
      guard workspace.rpc != nil else { throw ClientError("Connect to a computer first.") }
      let loaded = try await workspace.loadModelCatalog(force: force)
      guard workspace.operationScope == requestedScope, !Task.isCancelled else { return }
      applyCatalog(loaded)
      if let intentKey, let data = try Vault.read(intentKey) {
        intent = try JSONDecoder().decode(ChatCreation.self, from: data)
        if let intent {
          project = intent.projectID
          provider = intent.providerID
          model = intent.model
          modelOptions = intent.modelOptions ?? [:]
          access = AccessLevel.sandbox(intent.runtimeMode)
          draft.plan = intent.permissionMode == "plan"
          draft.show(saved: intent.initialPrompt ?? "")
          mode = intent.freshWorktree ? "fresh" : intent.worktreeID == nil ? "main" : "existing"
          worktree = intent.worktreeID ?? ""
        }
      }
    } catch {
      if workspace.operationScope == requestedScope && !Task.isCancelled {
        failure = error.localizedDescription
      }
    }
  }
  private func loadSources() async {
    branches = []
    worktrees = []
    if intent == nil {
      worktree = ""
      if mode == "branch" || mode == "existing" {
        mode = memory.choices.freshWorktree ? "fresh" : "main"
      }
    }
    branch = ""
    sourceFailure = nil
    guard !project.isEmpty, let rpc = workspace.rpc else { return }
    let requested = project
    let requestedScope = scope
    loadingSources = true
    defer { if project == requested { loadingSources = false } }
    do {
      if await rpc.canonical {
        let (loadedBranches, loadedWorktrees) = try await CanonicalWorkspace(rpc).sources(
          projectID: requested)
        guard project == requested, scope == requestedScope, !Task.isCancelled else { return }
        branches = loadedBranches
        worktrees = loadedWorktrees
        return
      }
      async let branchRows = rpc.call("git.branches", ["folderId": .string(requested)])
      async let treeRows = rpc.call("worktree.list", ["projectId": .string(requested)])
      let (b, t) = try await (branchRows, treeRows)
      guard project == requested, scope == requestedScope, !Task.isCancelled else { return }
      branches = try b.decode([GitBranch].self)
      worktrees = t.array
    } catch {
      if !Task.isCancelled && project == requested { sourceFailure = error.localizedDescription }
    }
  }
  private func create() async {
    let opening = intent?.initialPrompt ?? draft.text
    if canCreate, !opening.allSatisfy(\.isWhitespace) || !draft.files.isEmpty {
      guard await AIConsent.shared.request() else { return }
    }
    guard canCreate, let rpc = workspace.rpc, let intentKey else { return }
    creating = true
    failure = nil
    defer { creating = false }
    do {
      if intent == nil {
        let files = try await uploadFiles(rpc)
        guard connected else { throw CancellationError() }
        var treeID = mode == "existing" ? worktree : nil
        if mode == "branch" {
          guard let selected = branches.first(where: { $0.id == branch }) else { return }
          // This legacy mutation has no idempotency key: never replay an uncertain result.
          uncertainBranch = true
          let result: JSONValue
          if await rpc.canonical {
            result = try await CanonicalWorkspace(rpc).branchCheckout(
              projectID: project, branch: selected.name, requestID: UUID().uuidString)
          } else {
            result = try await rpc.call(
              "worktree.create", ["projectId": .string(project), "source": selected.worktreeSource])
          }
          guard connected else { throw CancellationError() }
          guard let id = result["id"].string else {
            throw ClientError(
              "The computer did not return a worktree. Reload worktrees before retrying.")
          }
          treeID = id
          mode = "existing"
          worktree = id
          worktrees.insert(result, at: 0)
          uncertainBranch = false
        }
        var options = modelOptions
        if let account { options[AgentLogin.option] = account }
        let creation = ChatCreation(
          projectID: project, providerID: provider, model: model,
          runtimeMode: runtimeMode, permissionMode: draft.plan ? "plan" : "default",
          freshWorktree: mode == "fresh" && project != CanonicalWorkspace.projectless,
          worktreeID: treeID,
          initialPrompt: draft.text.trimmingCharacters(in: .whitespacesAndNewlines),
          modelOptions: options, attachments: files.isEmpty ? nil : files)
        try Vault.write(JSONEncoder().encode(creation), key: intentKey)
        intent = creation
      }
      guard let intent else { return }
      try await workspace.createChat(intent)
      try Vault.write(nil, key: intentKey)
      rememberProject()
      memory.choices.pick(agent: provider, model: model)
      memory.choices.cloud = false
      draft.clear()
      finish()
    } catch {
      failure =
        uncertainBranch
        ? "The branch checkout result is unconfirmed. Reload and choose its existing worktree before creating a chat."
        : error.localizedDescription
    }
  }
  /// The computer keeps these until the chat that uses them starts, so they go first.
  private func uploadFiles(_ rpc: RPCClient) async throws -> [JSONValue] {
    guard !draft.files.isEmpty else { return [] }
    guard await rpc.canonical else {
      throw ClientError("Update Zuse on your computer to add files to a new chat.")
    }
    uploading = true
    defer { uploading = false }
    var references: [JSONValue] = []
    for file in draft.files {
      let reference: JSONValue
      if let done = uploaded[file.id] {
        reference = done
      } else {
        reference = try await Attachments.upload(
          file.data, name: file.name, mimeType: file.mimeType, sessionID: "", rpc: rpc)
        uploaded[file.id] = reference
      }
      references.append(reference)
    }
    return references
  }
}

struct NewChatSetupView: View {
  @Bindable var workspace: WorkspaceModel
  let showsClose: Bool
  let close: () -> Void
  init(
    workspace: WorkspaceModel, initialCloud: Bool = false, initialPrompt: String = "",
    showsClose: Bool, close: @escaping () -> Void
  ) {
    self.workspace = workspace
    self.showsClose = showsClose
    self.close = close
    self.initialPrompt = initialPrompt
    var cloud = initialCloud
    if workspace.account.signedIn {
      // Where the last chat ran, or the only place there is.
      cloud =
        cloud || NewChatMemory.shared.choices.cloud || workspace.isCloudActive
        || (workspace.savedConnections.isEmpty && workspace.environments.isEmpty
          && workspace.rpc == nil)
    }
    #if DEBUG
      cloud = cloud || CloudPreview.enabled
    #endif
    _cloud = State(initialValue: cloud)
  }
  @State private var cloud: Bool
  private let initialPrompt: String
  private var draft: NewChatDraft { .shared }
  @State private var opened = false
  /// The computer whose page is up. It stays through a dropped connection.
  @State private var openedScope: String?
  private var memory: NewChatMemory { .shared }
  @State private var busy = false
  @State private var method: ConnectionMethod?
  @State private var sampleModel = "sample-balanced"
  @State private var sampleModelOptions: [String: String] = [:]
  private var machineLabel: String {
    cloud ? "Cloud" : workspace.connectedComputer ?? "Choose computer"
  }
  private var destinationMenu: some View {
    Menu {
      Button {
        cloud = true
        memory.choices.cloud = true
      } label: {
        Label("Cloud", systemImage: cloud ? "checkmark" : "cloud")
      }
      if !workspace.savedConnections.isEmpty || !workspace.environments.isEmpty
        || !workspace.primaryConnectedComputers.isEmpty
      {
        Section("Computers") {
          ForEach(workspace.savedConnections) { connection in
            let active = !cloud && workspace.activeConnectionID == connection.id
            Button {
              chooseComputer(active: workspace.activeConnectionID == connection.id) {
                workspace.openRemote(connection)
              }
            } label: {
              Label(connection.displayName, systemImage: active ? "checkmark" : "laptopcomputer")
            }
          }
          ForEach(workspace.accountComputers) { environment in
            let active = !cloud && workspace.activeEnvironmentID == environment.id
            Button {
              chooseComputer(active: workspace.activeEnvironmentID == environment.id) {
                workspace.openEnvironment(environment)
              }
            } label: {
              Label(
                workspace.computerName(environment),
                systemImage: active ? "checkmark" : "desktopcomputer")
            }
          }
          ForEach(workspace.primaryConnectedComputers) { item in
            let active =
              !cloud && item.computer.accountEnvironmentID != nil
              && workspace.activeEnvironmentID == item.computer.accountEnvironmentID
            Button {
              chooseComputer(active: active) {
                workspace.openPrimaryEnvironment(item)
              }
            } label: {
              Label(item.name, systemImage: active ? "checkmark" : "desktopcomputer")
            }
          }
        }
      }
      Section {
        Button("Add computer", systemImage: "plus") { method = .add }
      }
    } label: {
      SetupChip(icon: cloud ? "cloud" : "laptopcomputer", title: machineLabel)
    }
    .buttonStyle(.plain)
    .accessibilityIdentifier("new-chat-destination").accessibilityLabel("Run on: " + machineLabel)
    .disabled(busy).menuOrder(.fixed)
  }
  private func chooseComputer(active: Bool, open: () -> Void) {
    cloud = false
    memory.choices.cloud = false
    // Opening the computer already in use would only reconnect it.
    if !active { open() }
  }
  @ViewBuilder private var fallbackModelPicker: some View {
    #if DEBUG
      if ProcessInfo.processInfo.arguments.contains("--native-preview"),
        let catalog = try? WorkspaceModel.previewModelCatalog()
      {
        ModelPickerButton(
          catalog: catalog,
          providerID: catalog.first { $0.models.contains { $0.id == sampleModel } }?.id
            ?? "Preview",
          modelID: sampleModel, sample: true, modelOptions: $sampleModelOptions
        ) { _, model in sampleModel = model }
      } else {
        lastModel
      }
    #else
      lastModel
    #endif
  }
  /// What the chat will use, while there is no computer yet to list the models.
  private var lastModel: some View {
    ModelPickerButton(
      catalog: [], providerID: memory.choices.agent ?? "", modelID: memory.choices.model ?? ""
    ) { _, _ in }.disabled(true)
  }
  private var sampleProgress: NewChatProgress? {
    #if DEBUG
      if ProcessInfo.processInfo.arguments.contains("--setup-progress-preview") {
        return NewChatProgress(
          title: "Setting up your workspace",
          steps: [
            .init(id: "create", title: "Creating workspace", state: .done),
            .init(
              id: "start", title: "Starting cloud computer", detail: "Provisioning",
              state: .active),
            .init(id: "open", title: "Opening chat", state: .pending),
          ], prompt: "Testing, if this works")
      }
    #endif
    return nil
  }
  var body: some View {
    Group {
      if cloud && workspace.account.signedIn {
        CloudLaunchView(
          workspace: workspace, draft: draft, destination: AnyView(destinationMenu),
          busyChanged: { busy = $0 }
        )
        // Another workspace has its own repositories and agents.
        .id([workspace.cloudIdentity, workspace.workspaceVisit.uuidString])
        .onChange(of: workspace.workspaceVisit) { busy = false }
      } else if !cloud, let scope = workspace.operationScope,
        workspace.rpc != nil || openedScope == scope
      {
        NewChatView(
          workspace: workspace, draft: draft, destination: AnyView(destinationMenu),
          busyChanged: { busy = $0 }, finish: close
        )
        .id(scope)
        .onAppear { openedScope = scope }
      } else {
        NewChatPage(progress: sampleProgress) {
          if let problem = draft.problem ?? (cloud ? nil : workspace.connectionProblem) {
            NewChatNotice(text: problem)
          }
        } selectors: {
          HStack(spacing: 8) {
            destinationMenu
            if cloud {
              Button {
                Task {
                  do { try await workspace.signIn() } catch {
                    workspace.error = error.localizedDescription
                  }
                }
              } label: {
                SetupChip(icon: "person.crop.circle", title: "Sign in", menu: false)
              }
              .buttonStyle(.plain).accessibilityLabel("Sign in to Zuse")
            } else if workspace.loading {
              SetupChip(
                icon: "folder", title: memory.choices.repositoryName ?? "Connecting…", menu: false
              )
              .opacity(0.5)
            } else if workspace.connectedComputer == nil {
              Button {
                method = .add
              } label: {
                SetupChip(icon: "plus", title: "Add computer", menu: false)
              }.buttonStyle(.plain)
            }
          }
        } composer: {
          NewChatComposer(draft: draft, enabled: false, busy: false) {
            fallbackModelPicker
          } submit: {
          }
        }
        .composerDrop(enabled: { !draft.addingFiles }, add: draft.add)
        .newChatSheet(draft) { sheet in
          if sheet == .add { AddToMessageSheet(add: draft.add) }
        }
      }
    }
    .navigationTitle("New Chat").compactNavigationTitle()
    .navigationBarBackButtonHidden(busy)
    .toolbar {
      if showsClose {
        ToolbarItem(placement: .cancellationAction) {
          Button("Close", systemImage: "xmark", action: close).tint(.primary).disabled(busy)
        }
      }
    }
    .connectionFlow($method, workspace: workspace)
    .onAppear {
      if !opened {
        opened = true
        draft.reset()
        if !initialPrompt.isEmpty { draft.text = initialPrompt }
      }
      if !cloud { workspace.preferReachableComputer() }
    }
  }
}

/// How far setting up a chat has come.
struct NewChatProgress {
  enum StepState { case done, active, pending }
  struct Step: Identifiable {
    let id: String
    let title: String
    var detail: String? = nil
    let state: StepState
  }
  let title: String
  let steps: [Step]
  var prompt: String = ""
  var failure: String? = nil
  var retry: (() -> Void)? = nil
}

/// Shared new-chat page: a prompt canvas with where the chat runs and the composer at the bottom.
/// Once a chat is submitted the page shows live setup progress until the chat opens.
struct NewChatPage<Notices: View, Selectors: View, Composer: View>: View {
  var progress: NewChatProgress? = nil
  @ViewBuilder let notices: Notices
  @ViewBuilder let selectors: Selectors
  @ViewBuilder let composer: Composer
  @State private var keyboard = false
  var body: some View {
    VStack(spacing: 0) {
      canvas.frame(maxWidth: .infinity, maxHeight: .infinity)
      controls
        .frame(maxWidth: 720).frame(maxWidth: .infinity)
        // The keyboard's rounded top needs more room than the bottom of the screen.
        .padding(.horizontal, 12).padding(.top, 12).padding(.bottom, keyboard ? 14 : 8)
    }
    .background(AppTheme.surface.ignoresSafeArea())
    .animation(.snappy(duration: 0.25), value: progress == nil)
    #if os(iOS)
      .onReceive(
        NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)
      ) { _ in keyboard = true }
      .onReceive(
        NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)
      ) { _ in keyboard = false }
    #endif
  }
  @ViewBuilder private var canvas: some View {
    if let progress {
      NewChatProgressView(progress: progress).transition(.opacity)
    } else {
      // What the composer and keyboard leave free; the title goes when that isn't enough.
      GeometryReader { space in
        Text("What should we work on?").font(.title2.weight(.semibold))
          .multilineTextAlignment(.center).padding(.horizontal, 32)
          .frame(maxWidth: .infinity, maxHeight: .infinity)
          .opacity(space.size.height > 120 ? 1 : 0)
      }
      .contentShape(Rectangle()).onTapGesture { dismissKeyboard() }
      .transition(.opacity)
    }
  }
  @ViewBuilder private var controls: some View {
    if let progress {
      if !progress.prompt.isEmpty {
        Text(progress.prompt).font(.body).lineLimit(4)
          .padding(.horizontal, 14).padding(.vertical, 10)
          .background(AppTheme.card, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
          .frame(maxWidth: .infinity, alignment: .trailing)
      }
    } else {
      VStack(alignment: .leading, spacing: 8) {
        notices
        // Rows of chips: where the chat runs, then how.
        VStack(alignment: .leading, spacing: 0) { selectors }.padding(.horizontal, 2)
        composer
      }
    }
  }
  private func dismissKeyboard() {
    #if os(iOS)
      UIApplication.shared.sendAction(
        #selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
    #endif
  }
}

/// Something to know or fix before sending, above the composer.
struct NewChatNotice: View {
  let text: String
  var icon: String? = nil
  var failed = false
  var action: (title: String, run: () -> Void)? = nil
  var body: some View {
    HStack(alignment: .firstTextBaseline, spacing: 8) {
      if let icon { Image(systemName: icon) }
      Text(text).lineLimit(4).frame(maxWidth: .infinity, alignment: .leading)
      if let action {
        Button(action.title, action: action.run).fontWeight(.medium).tint(AppTheme.accent)
      }
    }
    .font(.footnote).foregroundStyle(failed ? AnyShapeStyle(.red) : AnyShapeStyle(.secondary))
    .padding(.horizontal, 6)
  }
}

private struct NewChatProgressView: View {
  let progress: NewChatProgress
  var body: some View {
    VStack(alignment: .leading, spacing: 18) {
      Text(progress.title).font(.title3.weight(.semibold))
      VStack(alignment: .leading, spacing: 14) {
        ForEach(progress.steps) { step in
          HStack(alignment: .firstTextBaseline, spacing: 12) {
            Group {
              switch step.state {
              case .done:
                Image(systemName: "checkmark.circle.fill").foregroundStyle(AppTheme.accent)
              case .active:
                if progress.failure == nil {
                  ProgressView().controlSize(.small)
                } else {
                  Image(systemName: "exclamationmark.circle.fill").foregroundStyle(.orange)
                }
              case .pending:
                Image(systemName: "circle").foregroundStyle(.tertiary)
              }
            }.frame(width: 20)
            VStack(alignment: .leading, spacing: 2) {
              Text(step.title).foregroundStyle(step.state == .pending ? .secondary : .primary)
              if let detail = step.detail, step.state == .active {
                Text(detail).font(.footnote).foregroundStyle(.secondary)
              }
            }
          }
          .accessibilityElement(children: .combine)
        }
      }
      if let failure = progress.failure {
        VStack(alignment: .leading, spacing: 10) {
          Text(failure).font(.footnote).foregroundStyle(.secondary).textSelection(.enabled)
          if let retry = progress.retry {
            Button("Try Again", action: retry).brandProminentButton()
              .buttonBorderShape(.capsule)
          }
        }
      }
    }
    .frame(maxWidth: 340, alignment: .leading).padding(.horizontal, 32).padding(.bottom, 60)
    .animation(.snappy(duration: 0.25), value: progress.steps.map(\.state))
  }
}

/// One choice in the row above the composer.
struct SetupChip<Icon: View>: View {
  let title: String
  var menu = true
  @ViewBuilder let icon: Icon
  var body: some View {
    HStack(spacing: 6) {
      icon.frame(width: 18, height: 18)
      Text(title).font(.system(size: 15, weight: .medium)).lineLimit(1).truncationMode(.middle)
      if menu {
        Image(systemName: "chevron.down").font(.system(size: 10, weight: .semibold))
          .foregroundStyle(.tertiary)
      }
    }
    .foregroundStyle(.primary)
    .padding(.horizontal, 12).frame(height: 36)
    .background(AppTheme.card, in: Capsule())
    .overlay { Capsule().strokeBorder(Color.primary.opacity(0.07), lineWidth: 0.5) }
    .frame(minHeight: 44).contentShape(Rectangle())
  }
}

extension SetupChip where Icon == ChipSymbol {
  init(icon: String, title: String, menu: Bool = true, tint: Color = .secondary) {
    self.init(title: title, menu: menu) { ChipSymbol(name: icon, tint: tint) }
  }
}

struct ChipSymbol: View {
  let name: String
  var tint: Color = .secondary
  var body: some View {
    Image(systemName: name).font(.system(size: 14, weight: .medium)).foregroundStyle(tint)
  }
}

/// One choice in the composer's "+" sheet.
struct ChatOptionRow<Value: View>: View {
  let icon: String
  let title: String
  @ViewBuilder let value: Value
  var body: some View {
    HStack(spacing: 12) {
      Image(systemName: icon).font(.system(size: 16)).foregroundStyle(.secondary).frame(width: 24)
      Text(title).layoutPriority(1)
      Spacer(minLength: 12)
      value.tint(.secondary)
    }
  }
}

struct PlanModeRow: View {
  @Bindable var draft: NewChatDraft
  var body: some View {
    ChatOptionRow(icon: "list.bullet.clipboard", title: "Plan first") {
      Toggle("Plan first", isOn: $draft.plan).labelsHidden().tint(AppTheme.accent)
    }
  }
}

/// A menu's current choice at the end of a row.
struct OptionValue: View {
  let title: String
  var body: some View {
    HStack(spacing: 5) {
      Text(title).font(.subheadline).lineLimit(1)
      Image(systemName: "chevron.up.chevron.down").font(.system(size: 11, weight: .semibold))
        .foregroundStyle(.tertiary)
    }
    .foregroundStyle(.secondary)
  }
}

/// One choice in a menu, with a line saying what it does.
struct MenuChoice: View {
  let title: String
  let detail: String
  let icon: String
  let selected: Bool
  let choose: () -> Void
  var body: some View {
    Toggle(isOn: Binding(get: { selected }, set: { _ in choose() })) {
      Text(title)
      Text(detail)
      Image(systemName: icon)
    }
  }
}

/// How the agent asks before acting.
struct AccessMenu<Title: View>: View {
  let agent: String
  @Binding var access: String
  @ViewBuilder let label: Title
  var body: some View {
    Menu {
      Section("Permissions") {
        ForEach(AccessLevel.choices(for: agent), id: \.self) { level in
          MenuChoice(
            title: AccessLevel.label(level), detail: AccessLevel.detail(level),
            icon: AccessLevel.icon(level), selected: level == access
          ) { access = level }
        }
      }
    } label: {
      label
    }
    .buttonStyle(.plain).menuOrder(.fixed)
    .accessibilityLabel("Permissions: " + AccessLevel.label(access))
    .accessibilityIdentifier("permissions-picker")
  }
}

/// The permissions of a new chat, above its composer.
struct AccessChip: View {
  let agent: String
  @Binding var access: String
  var body: some View {
    AccessMenu(agent: agent, access: $access) {
      SetupChip(
        icon: AccessLevel.icon(access), title: AccessLevel.label(access),
        tint: AccessLevel.tint(access))
    }
  }
}

extension AccessLevel {
  static func tint(_ level: String) -> Color {
    switch level {
    case full: .orange
    case automatic: AppTheme.accent
    default: .secondary
    }
  }
}

extension View {
  func newChatSheet(
    _ draft: NewChatDraft, @ViewBuilder content: @escaping (NewChatSheet) -> some View
  ) -> some View {
    sheet(item: Binding(get: { draft.sheet }, set: { draft.sheet = $0 }), content: content)
  }
}

struct NewChatComposer<Models: View>: View {
  @Bindable var draft: NewChatDraft
  let enabled: Bool
  let busy: Bool
  var editable = true
  @ViewBuilder let models: Models
  let submit: () -> Void
  @FocusState private var focused: Bool
  @State private var dictation = Dictation()
  @Environment(\.focusesNewChatComposer) private var focusesOnAppear
  var body: some View {
    VStack(spacing: 0) {
      if !draft.files.isEmpty {
        ComposerFileStrip(files: $draft.files, editable: editable && !busy).padding(.top, 6)
      }
      TextField(
        dictation.phase == .listening ? "Listening…" : "Ask Zuse", text: $draft.text,
        axis: .vertical
      )
      .focused($focused).font(.system(size: 17)).lineLimit(2...6).padding(.horizontal, 8)
      .padding(.top, 10)
      .padding(.bottom, 4).disabled(busy || !editable).accessibilityIdentifier("new-chat-prompt")
      HStack(spacing: 2) {
        if dictation.active {
          DictationBar(dictation: dictation)
        } else {
          options
        }
        Button {
          dictation.end()
          focused = false
          draft.sheet = nil
          submit()
        } label: {
          ComposerSendGlyph(enabled: enabled, busy: busy)
        }.disabled(!enabled || busy)
          .accessibilityIdentifier("new-chat-create").accessibilityLabel("Create chat")
      }.buttonStyle(.plain)
    }.padding(8).composerGlass()
      .dictationProblem(dictation)
      .onDisappear { dictation.end() }
      .onChange(of: focused) { _, value in draft.writing = value }
      .task {
        guard editable, !busy else { return }
        if draft.writing {
          // Another computer's composer had the keyboard.
          focused = true
        } else if focusesOnAppear, !draft.focusedOnce {
          draft.focusedOnce = true
          // After the push settles, so the keyboard rises with the page in place.
          try? await Task.sleep(for: .milliseconds(450))
          focused = true
        }
        #if DEBUG && os(iOS)
          let arguments = ProcessInfo.processInfo.arguments
          if arguments.contains("--add-sheet-preview") { draft.sheet = .add }
          if arguments.contains("--model-sheet-preview") { draft.sheet = .model }
          if arguments.contains("--repository-preview") { draft.sheet = .repository }
          if arguments.contains("--files-preview"), draft.files.isEmpty,
            let icon = UIImage(named: "provider-claude")?.pngData()
          {
            draft.add {
              let notes = Data("notes".utf8)
              return [
                try await ComposerFile.load(icon, name: "Photo 1.png"),
                try await ComposerFile.load(notes, name: "release-notes.md"),
              ]
            }
          }
        #endif
      }
  }
  @ViewBuilder private var options: some View {
    Button {
      draft.sheet = .add
    } label: {
      Group {
        if draft.addingFiles {
          ProgressView()
        } else {
          Image(systemName: "plus").font(.system(size: 20))
        }
      }.frame(width: 44, height: 44).contentShape(Rectangle())
    }
    .foregroundStyle(.secondary).disabled(busy || !editable || draft.addingFiles)
    .accessibilityLabel("Add files and options").accessibilityIdentifier("new-chat-add")
    if draft.plan { badge("list.bullet.clipboard", "Plan first") }
    Spacer(minLength: 4)
    models
    DictationButton(dictation: dictation, text: $draft.text).disabled(busy || !editable)
  }
  private func badge(_ icon: String, _ label: String) -> some View {
    Button {
      draft.sheet = .add
    } label: {
      Image(systemName: icon).font(.system(size: 16))
        .foregroundStyle(AppTheme.accent)
        .frame(width: 34, height: 44).contentShape(Rectangle())
    }.disabled(busy || !editable).accessibilityLabel(label)
  }
}
