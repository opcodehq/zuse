import SwiftUI
import ZuseCore

/// Starts a cloud chat from server data, as the desktop app does: `/cloud/context` supplies the
/// repositories, agent catalog and connections; capabilities decide the computer and its size.
struct CloudLaunchView: View {
  let workspace: WorkspaceModel
  let prompt: Binding<String>
  let destination: AnyView?
  var busyChanged: (Bool) -> Void
  @Environment(\.scenePhase) private var scenePhase
  private let client: CloudClient
  private let accountGeneration: UUID
  private let accountIdentity: String?
  init(
    workspace: WorkspaceModel, prompt: Binding<String> = .constant(""),
    destination: AnyView? = nil, busyChanged: @escaping (Bool) -> Void = { _ in }
  ) {
    self.prompt = prompt
    self.destination = destination
    self.busyChanged = busyChanged
    self.workspace = workspace
    client = workspace.cloud
    accountGeneration = workspace.account.generation
    accountIdentity = workspace.account.archiveIdentity
  }
  @State private var options: CloudLaunchOptions?
  @State private var projects: [CloudProject] = []
  @State private var catalog: [ModelProvider] = []
  @State private var provider = ""
  @State private var providerProblem: String?
  @State private var project = ""
  @State private var size: String?
  @State private var agent = ""
  @State private var model = ""
  @State private var modelOptions: [String: String] = [:]
  @State private var branch = ""
  @State private var runtimeMode = AccessLevel.ask
  @State private var repository = ""
  @State private var repositoryBranch = "main"
  @State private var isPrivate = true
  @State private var busy = false
  @State private var loaded = false
  @State private var failure: String?
  @State private var pendingIntent: CloudIntent?
  @AppStorage("cloud.lastProject") private var lastProject = ""
  @State private var showOptions = false
  /// The created workspace; kept so the page keeps cloud state fresh until its chat opens.
  @State private var launched: String?
  private var selectedProject: CloudProject? { projects.first { $0.projectId == project } }
  private var selectedAgent: CloudAgent? { CloudAgent(harness: agent) }
  private var agentTitle: String {
    catalog.first { $0.id == agent }?.name ?? selectedAgent?.title ?? "an agent"
  }
  private var connection: CloudAgentConnection? { options?.connection(forHarness: agent) }
  /// Agent sign-in for cloud chats lives in the desktop app; the phone only points there.
  private var connectHint: String {
    "Connect \(agentTitle) for cloud chats in Zuse on your computer, under Settings → Cloud → Agent accounts."
  }
  private var needsConnection: Bool {
    options?.requiresConnection == true && !agent.isEmpty && connection == nil
  }
  private var sizeChoices: [CloudSizeOption] {
    options?.sizeChoices(provider: provider) ?? []
  }
  private var resolvedSize: CloudSizeOption? {
    guard let options, case .success(let id) = options.size(provider: provider, preferred: size)
    else { return nil }
    return sizeChoices.first { $0.id == id }
  }
  private var blocker: String? { providerProblem ?? options?.allocationProblem }
  private var locked: Bool { pendingIntent != nil || busy }
  var body: some View {
    NewChatPage(subtitle: selectedProject?.displayName) {
      if let failure {
        Text(failure).font(.footnote).foregroundStyle(.red)
          .padding(.horizontal, 6).padding(.bottom, 6)
      }
      if let destination { destination }
      repositoryMenu
      if needsConnection {
        Label(connectHint, systemImage: "desktopcomputer").font(.caption)
          .foregroundStyle(.secondary).padding(.vertical, 4).padding(.leading, 6)
          .accessibilityIdentifier("cloud-launch-connect-agent")
      }
      if let blocker {
        Label(blocker, systemImage: "exclamationmark.triangle").font(.caption)
          .foregroundStyle(.orange).padding(.vertical, 4).padding(.leading, 6)
      }
      if pendingIntent != nil {
        HStack {
          Text("Your last message didn’t go through. Send it again?")
            .foregroundStyle(.secondary)
          Button("Discard", role: .destructive) { discardIntent() }
        }.font(.footnote).padding(.vertical, 4).padding(.leading, 6)
      }
    } composer: {
      NewChatDraftComposer(
        text: prompt,
        enabled: !busy && selectedProject != nil && !provider.isEmpty && !agent.isEmpty
          && !model.isEmpty && blocker == nil,
        busy: busy, editable: pendingIntent == nil,
        options: AnyView(optionsMenu), models: AnyView(modelMenu)
      ) { Task { await launch() } }
    }
    .sheet(isPresented: $showOptions) { optionsSheet }
    .onChange(of: project) {
      guard pendingIntent == nil else { return }
      branch = selectedProject?.defaultBranch ?? ""
    }
    .onChange(of: busy) { _, value in busyChanged(value) }
    .onChange(of: agent) {
      // A harness without "Approve for me" can't keep that pick; fall back to asking.
      if !AccessLevel.choices(for: agent).contains(runtimeMode) { runtimeMode = AccessLevel.ask }
    }
    .task {
      await load()
    }
    .task(id: launched) {
      // Keep the lifecycle label fresh while the workspace boots; stop once it is ready.
      while let id = launched, !Task.isCancelled {
        do { try await Task.sleep(for: .seconds(PollSchedule.cloudTransition)) } catch { return }
        if let chat = workspace.cloudChats.first(where: { $0.workspaceId == id }),
          chat.state == "ready", !chat.isTransitioning
        {
          return
        }
        // Returning to the foreground refreshes the catalog through the scene change.
        guard scenePhase == .active else { continue }
        await workspace.refreshCloud(reportErrors: false)
      }
    }
  }

  // MARK: Selectors

  private var repositoryMenu: some View {
    Menu {
      Picker("Repository", selection: $project) {
        if selectedProject == nil { Text("Choose a repository").tag("") }
        ForEach(projects) { row in Text(row.displayName).tag(row.projectId) }
      }
      Button("Connect a repository…", systemImage: "plus") { showOptions = true }
    } label: {
      SetupSelectorLabel(
        icon: "folder",
        title: selectedProject?.displayName
          ?? (!loaded
            ? "Loading…" : projects.isEmpty ? "Connect a repository" : "Choose a repository"))
    }
    .accessibilityIdentifier("cloud-launch-repository").disabled(locked)
  }
  private var sizeMenu: some View {
    Menu {
      ForEach(sizeChoices) { choice in
        Button {
          size = choice.id
        } label: {
          if choice.id == resolvedSize?.id {
            Label(sizeTitle(choice), systemImage: "checkmark")
          } else {
            Text(sizeTitle(choice))
          }
        }.disabled(!choice.available)
      }
    } label: {
      OptionValue(title: resolvedSize.map(sizeTitle) ?? "Choose")
    }
    .accessibilityIdentifier("cloud-launch-size")
  }
  /// The access level the cloud computer starts under; the chat's ··· menu can change it later.
  private var permissionMenu: some View {
    Menu {
      Picker("Permissions", selection: $runtimeMode) {
        ForEach(AccessLevel.choices(for: agent), id: \.self) { level in
          Label(AccessLevel.label(level), systemImage: AccessLevel.icon(level)).tag(level)
        }
      }
    } label: {
      OptionValue(title: AccessLevel.label(runtimeMode))
    }
    .accessibilityIdentifier("cloud-launch-permissions")
  }
  private func sizeTitle(_ choice: CloudSizeOption) -> String {
    // Plan sizes already describe their resources; provider sizes only name themselves.
    var title =
      options?.planSizes.isEmpty == false
      ? choice.label
      : "\(choice.label) · \(choice.vcpus) vCPU · \(choice.memoryMib / 1024) GB"
    if !choice.available {
      title += choice.requiresPlan.map { " · needs \(CloudErrorText.humanize($0))" } ?? ""
    }
    return title
  }
  private var optionsMenu: some View {
    Button {
      showOptions = true
    } label: {
      Image(systemName: "slider.horizontal.3").frame(width: 36, height: 40)
    }
    .accessibilityLabel("Chat options")
    .accessibilityIdentifier("cloud-launch-options")
  }
  private var modelMenu: some View {
    ModelPickerButton(
      catalog: catalog, providerID: agent, modelID: model, modelOptions: $modelOptions
    ) { providerID, modelID in
      agent = providerID
      model = modelID
    }.disabled(locked || catalog.isEmpty)
  }
  private var optionsSheet: some View {
    NavigationStack {
      Form {
        Section("This chat") {
          LabeledContent("Branch") {
            TextField(selectedProject?.defaultBranch ?? "Default", text: $branch)
              .verbatimInput().autocorrectionDisabled().multilineTextAlignment(.trailing)
          }
          LabeledContent("Permissions") { permissionMenu }
          if sizeChoices.count > 1 { LabeledContent("Computer") { sizeMenu } }
        }
        Section {
          TextField("Repository URL", text: $repository).verbatimInput().autocorrectionDisabled()
          TextField("Default branch", text: $repositoryBranch).verbatimInput()
            .autocorrectionDisabled()
          Toggle("Private repository", isOn: $isPrivate)
          Button("Connect repository") { Task { await connectRepository() } }
            .disabled(
              busy || repository.trimmingCharacters(in: .whitespaces).isEmpty
                || repositoryBranch.trimmingCharacters(in: .whitespaces).isEmpty)
        } header: {
          Text("Connect a repository")
        } footer: {
          Text("Private repositories need the Zuse GitHub app installed on their owner.")
        }
      }.settingsList().disabled(pendingIntent != nil).navigationTitle("Chat options")
        .compactNavigationTitle()
        .toolbar {
          ToolbarItem(placement: .sheetClose) {
            SheetCloseButton { showOptions = false }
          }
        }
    }.nativeSheetSize(width: 420, height: 480)
  }

  // MARK: Loading

  private func load() async {
    guard accountGeneration == workspace.account.generation else { return }
    busy = true
    defer { busy = false }
    do {
      // Capabilities add allocation blockers; context alone is enough when they fail.
      async let contextRequest = client.context()
      async let capabilitiesRequest = try? client.capabilities()
      let (context, capabilities) = try await (contextRequest, capabilitiesRequest)
      guard accountGeneration == workspace.account.generation, !Task.isCancelled else { return }
      apply(CloudLaunchOptions(context: context, capabilities: capabilities))
      if !loaded { try restoreIntent() }
      loaded = true
      failure = nil
    } catch is CancellationError {} catch {
      guard accountGeneration == workspace.account.generation else { return }
      workspace.account.recordAuthenticationFailure(error)
      loaded = true
      failure = error.localizedDescription
    }
  }
  /// Applies server choices, keeping the current picks while they are still offered.
  private func apply(_ value: CloudLaunchOptions) {
    options = value
    projects = value.context.projects.filter { $0.canCreate != false }
    if selectedProject == nil, pendingIntent == nil {
      // The repository used last, while it is still offered.
      project =
        projects.first { $0.projectId == lastProject || projects.count == 1 }?.projectId ?? ""
    }
    switch value.provider() {
    case .success(let id):
      provider = id
      providerProblem = nil
    case .failure(let error):
      provider = ""
      providerProblem = error.message
    }
    let agents = ModelProvider.cloud(
      value.catalog(for: provider) ?? value.context.agentCatalog ?? CloudAgentCatalog(providers: [])
    )
    catalog = agents
    if pendingIntent == nil {
      if !agents.contains(where: { $0.id == agent }) {
        // Prefer an agent that can start right away.
        agent =
          agents.first { !value.requiresConnection || value.connection(forHarness: $0.id) != nil }?
          .id ?? agents.first?.id ?? ""
      }
      let models = agents.first { $0.id == agent }
      if models?.models.contains(where: { $0.id == model }) != true {
        model = models?.defaultModel ?? ""
        modelOptions = [:]
      }
      if let size, !sizeChoices.contains(where: { $0.id == size }) { self.size = nil }
    }
  }
  private var intentKey: String? {
    accountIdentity.map { CloudIntent.key(account: $0, operation: "launch") }
  }
  private func restoreIntent() throws {
    guard let key = intentKey, let pending = try CloudIntent.load(key: key) else { return }
    // A body saved by an older version may not match the current contract; drop it.
    guard let request = CloudWorkspaceCreateRequest(body: pending.body),
      request.agentConnectionId != nil || options?.requiresConnection != true
    else {
      try Vault.write(nil, key: key)
      return
    }
    pendingIntent = pending
    prompt.wrappedValue = request.firstMessage ?? ""
    project = request.projectId
    provider = request.providerId
    size = request.sizeId
    agent = request.agent
    model = request.model
    modelOptions = request.reasoning.map { ["reasoning": $0] } ?? [:]
    branch =
      request.baseRef.hasPrefix("refs/heads/")
      ? String(request.baseRef.dropFirst("refs/heads/".count)) : request.baseRef
  }
  private func discardIntent() {
    do {
      if let key = intentKey { try Vault.write(nil, key: key) }
      pendingIntent = nil
      if let options { apply(options) }
    } catch { failure = error.localizedDescription }
  }

  // MARK: Actions

  private func connectRepository() async {
    guard accountGeneration == workspace.account.generation else { return }
    busy = true
    failure = nil
    defer { busy = false }
    let request = CloudProjectConnectRequest(
      repositoryUrl: repository, defaultBranch: repositoryBranch, isPrivate: isPrivate)
    do {
      guard let account = accountIdentity else { throw ClientError("Sign in first.") }
      let key = CloudIntent.key(account: account, operation: "repository")
      let intent = try CloudIntent.prepare(request.body, key: key)
      let row = try await client.connectProject(body: intent.requestBody())
      try Vault.write(nil, key: key)
      let rows = try await client.projects()
      guard accountGeneration == workspace.account.generation, !Task.isCancelled else { return }
      projects = rows.filter { $0.canCreate != false }
      if !projects.contains(where: { $0.projectId == row.projectId }) { projects.append(row) }
      project = row.projectId
      repository = ""
      showOptions = false
    } catch {
      workspace.account.recordAuthenticationFailure(error)
      failure = error.localizedDescription
    }
  }
  private func makeRequest() throws -> CloudWorkspaceCreateRequest? {
    guard let options, let selectedProject else { return nil }
    var connectionID: String?
    if options.requiresConnection {
      guard let connection else {
        failure = connectHint
        return nil
      }
      connectionID = connection.connectionId
    }
    let sizeID = try options.size(provider: provider, preferred: size).get()
    let levels =
      catalog.first { $0.id == agent }?.models.first { $0.id == model }?.reasoning?.options?.map(
        \.id) ?? []
    let reasoning = modelOptions["reasoning"].flatMap { levels.contains($0) ? $0 : nil }
    let text = prompt.wrappedValue.trimmingCharacters(in: .whitespacesAndNewlines)
    let name = branch.trimmingCharacters(in: .whitespaces)
    var request = CloudWorkspaceCreateRequest(
      projectId: selectedProject.projectId, providerId: provider,
      baseRef: CloudWorkspaceCreateRequest.baseRef(
        branch: name.isEmpty ? selectedProject.defaultBranch : name),
      agent: agent, model: model, agentConnectionId: connectionID, sizeId: sizeID,
      reasoning: reasoning, firstMessage: text.isEmpty ? nil : prompt.wrappedValue,
      initialMessageDelivery: options.serverAdmission(provider: provider)
        ? CloudWorkspaceCreateRequest.serverAdmitted : nil)
    request.runtimeMode = AccessLevel.cloudRuntimeMode(runtimeMode)
    return request
  }
  private func launch() async {
    guard !busy, await AIConsent.shared.request() else { return }
    guard accountGeneration == workspace.account.generation, !busy else { return }
    failure = nil
    let generation = accountGeneration
    let body: JSONValue
    do {
      if let pendingIntent {
        body = pendingIntent.body
      } else {
        guard let request = try makeRequest() else { return }
        body = request.body
      }
    } catch {
      failure = error.localizedDescription
      return
    }
    busy = true
    defer { busy = false }
    do {
      guard let key = intentKey else { throw ClientError("Sign in first.") }
      let intent = try pendingIntent ?? CloudIntent.prepare(body, key: key)
      pendingIntent = intent
      let result: CloudWorkspaceCreated
      do {
        result = try await client.createWorkspace(body: intent.requestBody())
      } catch let error as ClientError where Self.rejected(error) {
        // The server refused this request outright; nothing was created, so the choices
        // can change before trying again.
        try Vault.write(nil, key: key)
        pendingIntent = nil
        throw error
      }
      guard workspace.account.generation == generation else { return }
      try Vault.write(nil, key: key)
      pendingIntent = nil
      // Drop straight into the conversation while the computer boots in the background, the way
      // desktop does: the chat opens now on its first message (already carried in the create
      // request), and the reply streams in under it once the runtime connects.
      let provisional = SessionRow(
        id: result.initialSessionId, projectId: selectedProject?.projectId ?? "",
        title: "New chat", providerId: agent, model: model,
        worktreeId: nil)
      workspace.openCloud(
        workspaceID: result.workspaceId, sessionID: result.initialSessionId,
        provisional: provisional, prompt: prompt.wrappedValue,
        repository: selectedProject?.displayName,
        agent: catalog.first { $0.id == agent }?.name)
      // The page closes when the chat is selected; a refused open returns to the form.
      guard workspace.error == nil else { return }
      launched = result.workspaceId
      lastProject = project
      prompt.wrappedValue = ""
      await workspace.refreshCloud()
    } catch {
      workspace.account.recordAuthenticationFailure(error)
      failure = error.localizedDescription
    }
  }
  /// Definite refusals: the request was validated and rejected, so no workspace exists.
  private static func rejected(_ error: ClientError) -> Bool {
    guard let code = error.code else { return false }
    return code == "agent_connection_required" || code.hasPrefix("invalid_")
      || [
        "cloud_provider_unavailable", "cloud_size_unavailable", "runtime_agent_unsupported",
        "runtime_permission_import_required", "access-unavailable",
      ].contains(code)
  }
}

/// A menu's current choice at the end of a form row.
private struct OptionValue: View {
  let title: String
  var body: some View {
    HStack(spacing: 5) {
      Text(title).lineLimit(1)
      Image(systemName: "chevron.up.chevron.down").font(.system(size: 11, weight: .semibold))
        .foregroundStyle(.tertiary)
    }
    .foregroundStyle(.secondary)
  }
}
