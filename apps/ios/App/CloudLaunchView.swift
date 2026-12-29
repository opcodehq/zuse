import SwiftUI
import ZuseCore

/// Starts a cloud chat from server data, as the desktop app does: `/cloud/context` supplies the
/// repositories, agent catalog and connections; capabilities decide the computer and its size.
struct CloudLaunchView: View {
  let workspace: WorkspaceModel
  let draft: NewChatDraft
  let destination: AnyView
  var busyChanged: (Bool) -> Void
  @Environment(\.scenePhase) private var scenePhase
  private let client: CloudClient
  private let accountGeneration: UUID
  private let accountIdentity: String?
  private let visit: UUID
  /// Chats being created, by the saved request each one settles when it ends. They outlive the
  /// page that started them.
  @MainActor private static var creating: [String: Task<CloudWorkspaceCreated, any Error>] = [:]
  init(
    workspace: WorkspaceModel, draft: NewChatDraft, destination: AnyView,
    busyChanged: @escaping (Bool) -> Void = { _ in }
  ) {
    self.draft = draft
    self.destination = destination
    self.busyChanged = busyChanged
    self.workspace = workspace
    client = workspace.cloud
    accountGeneration = workspace.account.generation
    accountIdentity = workspace.cloudIdentity
    visit = workspace.workspaceVisit
  }
  /// The account and workspace this page was opened for are still the ones in use, without
  /// having been left in between.
  private var current: Bool {
    accountGeneration == workspace.account.generation && accountIdentity == workspace.cloudIdentity
      && visit == workspace.workspaceVisit
  }
  @State private var options: CloudLaunchOptions?
  @State private var projects: [CloudProject] = []
  @State private var catalog: [ModelProvider] = []
  @State private var provider = ""
  @State private var providerProblem: String?
  @State private var project = ""
  @State private var size = NewChatMemory.shared.choices.size
  @State private var agent = NewChatMemory.shared.choices.agent ?? ""
  @State private var model = NewChatMemory.shared.choices.model ?? ""
  @State private var modelOptions: [String: String] = [:]
  @State private var branch = ""
  @State private var access = NewChatMemory.shared.choices.access
  @State private var busy = false
  @State private var loaded = false
  @State private var failure: String?
  @State private var pendingIntent: CloudIntent?
  /// Files already uploaded, and the request they belong to, so a retry doesn't send them again.
  @State private var uploads: (request: String, files: [String: JSONValue])?
  @State private var uploading = false
  /// The created workspace; kept so the page keeps cloud state fresh until its chat opens.
  @State private var launched: String?
  private var memory: NewChatMemory { .shared }
  private var runtimeMode: String {
    AccessLevel.resolved(access, for: agent)
  }
  private var selectedProject: CloudProject? { projects.first { $0.projectId == project } }
  private var selectedAgent: CloudAgent? { CloudAgent(harness: agent) }
  private var agentTitle: String {
    catalog.first { $0.id == agent }?.name ?? selectedAgent?.title ?? "an agent"
  }
  /// The account to start on. One picked before that is gone is never replaced by another.
  private var connection: CloudAgentConnection? {
    let usable = options?.connections(forHarness: agent) ?? []
    return account.map { id in usable.first { $0.connectionId == id } } ?? usable.first
  }
  /// The account last picked for this agent, here in this workspace.
  private var account: String? { memory.choices.account(for: agent, place: accountPlace) }
  private var accountPlace: String {
    NewChatChoices.cloudPlace + "|" + (accountIdentity ?? "")
  }
  /// Agent sign-in for cloud chats lives in the desktop app; the phone only points there.
  private var connectHint: String {
    if options?.connection(forHarness: agent) != nil {
      return "The \(agentTitle) account you picked isn’t connected any more. Choose another one under the model."
    }
    return "Connect \(agentTitle) for cloud chats in Zuse on your computer, under Settings → Cloud → Agent accounts."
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
    NewChatPage {
      if let failure = failure ?? draft.problem { NewChatNotice(text: failure, failed: true) }
      if uploading { NewChatNotice(text: "Adding files…") }
      if needsConnection {
        NewChatNotice(text: connectHint, icon: "desktopcomputer")
          .accessibilityIdentifier("cloud-launch-connect-agent")
      }
      if let blocker { NewChatNotice(text: blocker, icon: "exclamationmark.triangle") }
      // Saved before it is sent, a message only failed once nothing is sending it.
      if pendingIntent != nil, !busy {
        NewChatNotice(
          text: "Your last message didn’t go through. Send it again?",
          action: ("Discard", discardIntent))
      }
    } selectors: {
      HStack(spacing: 8) {
        destination
        RepositoryChip(
          title: "Repository", choices: repositories, selected: project,
          placeholder: !loaded
            ? memory.choices.repositoryName ?? "Loading…"
            : projects.isEmpty ? "Connect a repository" : "Choose a repository", draft: draft
        )
        .disabled(locked || !loaded)
      }
      HStack(spacing: 8) {
        AccessChip(agent: agent, access: Binding(get: { runtimeMode }, set: { chooseAccess($0) }))
          .disabled(locked)
        if let selectedProject, !branch.isEmpty, branch != selectedProject.defaultBranch {
          SetupChip(icon: "arrow.triangle.branch", title: branch, menu: false)
        }
      }
    } composer: {
      NewChatComposer(
        draft: draft,
        enabled: !busy && !draft.addingFiles && selectedProject != nil && !provider.isEmpty
          && catalog.contains { $0.id == agent } && !model.isEmpty && blocker == nil,
        busy: busy && loaded, editable: pendingIntent == nil
      ) {
        HStack(spacing: 0) {
          models.button { draft.sheet = .model }
          models.reasoningMenu()
        }.disabled(locked || catalog.isEmpty)
      } submit: {
        Task { await launch() }
      }
    }
    .composerDrop(enabled: { !locked && !draft.addingFiles }, add: draft.add)
    .newChatSheet(draft) { sheet in
      switch sheet {
      case .add:
        AddToMessageSheet(hasRows: true, add: draft.add) {
          Section {
            ChatOptionRow(icon: "arrow.triangle.branch", title: "Branch") {
              TextField(selectedProject?.defaultBranch ?? "Default", text: $branch)
                .verbatimInput().autocorrectionDisabled().multilineTextAlignment(.trailing)
                .foregroundStyle(.secondary)
            }
            if sizeChoices.count > 1 {
              ChatOptionRow(icon: "cpu", title: "Computer") { sizeMenu }
            }
          }
        }
      case .model: models.sheet
      case .repository:
        RepositorySheet(
          title: "Repository", choices: repositories, selected: project, select: choose
        ) { ConnectRepositoryView(connect: connectRepository) }
      }
    }
    .onChange(of: project) {
      guard pendingIntent == nil else { return }
      branch = selectedProject?.defaultBranch ?? ""
    }
    .onChange(of: busy) { _, value in busyChanged(value) }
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

  private var sizeMenu: some View {
    Menu {
      ForEach(sizeChoices) { choice in
        Button {
          size = choice.id
          memory.choices.size = choice.id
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
  private var repositories: [RepositoryChoice] { RepositoryChoice.cloud(projects) }
  private var models: ModelPicker {
    ModelPicker(
      catalog: catalog, providerID: agent, modelID: model, newChat: true,
      modelOptions: $modelOptions, logins: options?.logins ?? [], account: account,
      selectAccount: { memory.choices.pick(account: $0.id, for: $0.agent, place: accountPlace) }
    ) { providerID, modelID in
      agent = providerID
      model = modelID
    }
  }
  private func choose(_ id: String) {
    project = id
    rememberProject()
  }
  private func chooseAccess(_ level: String) {
    access = level
    memory.choices.access = level
  }
  private func rememberProject() {
    guard let selectedProject else { return }
    memory.choices.pick(
      project: selectedProject.projectId,
      repository: selectedProject.repositoryIdentity ?? selectedProject.repositoryUrl,
      place: NewChatChoices.cloudPlace)
  }

  // MARK: Loading

  private func load() async {
    guard current else { return }
    busy = true
    defer { busy = false }
    do {
      // Sent on an earlier visit and still under way: how it ends decides what is left to retry.
      if let key = intentKey, let creation = Self.creating[key] { _ = await creation.result }
      // Capabilities add allocation blockers; context alone is enough when they fail.
      async let contextRequest = client.context()
      async let capabilitiesRequest = try? client.capabilities()
      let (context, capabilities) = try await (contextRequest, capabilitiesRequest)
      guard current, !Task.isCancelled else { return }
      apply(CloudLaunchOptions(context: context, capabilities: capabilities))
      if !loaded { try restoreIntent() }
      loaded = true
      failure = nil
    } catch is CancellationError {} catch {
      guard current else { return }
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
        memory.choices.project(
          in: projects.map {
            (id: $0.projectId, repository: $0.repositoryIdentity ?? $0.repositoryUrl)
          },
          place: NewChatChoices.cloudPlace)
        ?? (projects.count == 1 ? projects[0].projectId : "")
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
      func usable(_ id: String) -> Bool {
        !value.requiresConnection || value.connection(forHarness: id) != nil
      }
      // The last agent and model, when that agent can start right away. Later refreshes keep the
      // current picks.
      if !loaded || !agents.contains(where: { $0.id == agent }) {
        agent = memory.choices.agent(in: agents, usable: usable)?.id ?? ""
      }
      if let models = agents.first(where: { $0.id == agent }),
        !loaded || !models.models.contains(where: { $0.id == model })
      {
        model = memory.choices.model(in: models)
        modelOptions = memory.choices.options(in: models, model: model)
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
    let saved = request.firstMessage ?? ""
    let sameFiles = saved == Self.filesOnly && draft.text.isEmpty && !draft.files.isEmpty
    draft.show(saved: sameFiles ? "" : saved)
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
      uploads = nil
      draft.restore()
      if let options { apply(options) }
    } catch { failure = error.localizedDescription }
  }

  // MARK: Actions

  private func connectRepository(_ request: CloudProjectConnectRequest) async throws {
    guard current, let account = accountIdentity else {
      throw ClientError("Sign in first.")
    }
    do {
      let key = CloudIntent.key(account: account, operation: "repository")
      let intent = try CloudIntent.prepare(request.body, key: key)
      let row = try await client.connectProject(body: intent.requestBody())
      try Vault.write(nil, key: key)
      let rows = try await client.projects()
      guard current, !Task.isCancelled else { return }
      projects = rows.filter { $0.canCreate != false }
      if !projects.contains(where: { $0.projectId == row.projectId }) { projects.append(row) }
      choose(row.projectId)
    } catch {
      workspace.account.recordAuthenticationFailure(error)
      throw error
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
    let text = draft.text.trimmingCharacters(in: .whitespacesAndNewlines)
    let message = text.isEmpty && !draft.files.isEmpty ? Self.filesOnly : draft.text
    let name = branch.trimmingCharacters(in: .whitespaces)
    var request = CloudWorkspaceCreateRequest(
      projectId: selectedProject.projectId, providerId: provider,
      baseRef: CloudWorkspaceCreateRequest.baseRef(
        branch: name.isEmpty ? selectedProject.defaultBranch : name),
      agent: agent, model: model, agentConnectionId: connectionID, sizeId: sizeID,
      reasoning: reasoning, firstMessage: text.isEmpty && draft.files.isEmpty ? nil : message,
      initialMessageDelivery: options.serverAdmission(provider: provider)
        ? CloudWorkspaceCreateRequest.serverAdmitted : nil)
    request.runtimeMode = AccessLevel.cloudRuntimeMode(runtimeMode)
    return request
  }
  private func launch() async {
    guard !busy, await AIConsent.shared.request() else { return }
    guard current, !busy else { return }
    failure = nil
    busy = true
    defer { busy = false }
    do {
      guard let key = intentKey else { throw ClientError("Sign in first.") }
      let sent = (text: draft.text, files: draft.files.map(\.id))
      let intent: CloudIntent
      if let pendingIntent {
        intent = pendingIntent
      } else {
        guard var request = try makeRequest() else { return }
        if draft.files.isEmpty {
          intent = try CloudIntent.prepare(request.body, key: key)
        } else {
          let (id, files) = try await uploadFiles()
          guard current else { return }
          request.attachments = files
          intent = try CloudIntent.prepare(request.body, id: id, key: key)
        }
      }
      pendingIntent = intent
      let creation = Task { @MainActor [client] in
        defer { Self.creating[key] = nil }
        do {
          let created = try await client.createWorkspace(body: intent.requestBody())
          // Nothing is left to retry; the chat waits in the workspace it was started in.
          try Vault.write(nil, key: key)
          return created
        } catch let error as ClientError where Self.rejected(error) {
          // The server refused this request outright; nothing was created, so the choices
          // can change before trying again.
          try Vault.write(nil, key: key)
          throw error
        }
      }
      Self.creating[key] = creation
      let result: CloudWorkspaceCreated
      do {
        result = try await creation.value
      } catch let error as ClientError where Self.rejected(error) {
        pendingIntent = nil
        uploads = nil
        throw error
      }
      pendingIntent = nil
      guard current else {
        // The page is gone, but the message was sent: it isn't a draft any more.
        draft.clear(sent: sent.text, files: sent.files)
        return
      }
      // Drop straight into the conversation while the computer boots in the background, the way
      // desktop does: the chat opens now on its first message (already carried in the create
      // request), and the reply streams in under it once the runtime connects.
      let provisional = SessionRow(
        id: result.initialSessionId, projectId: selectedProject?.projectId ?? "",
        title: "New chat", providerId: agent, model: model,
        worktreeId: nil)
      workspace.openCloud(
        workspaceID: result.workspaceId, sessionID: result.initialSessionId,
        provisional: provisional, prompt: intent.body["firstMessage"].string ?? "",
        repository: selectedProject?.displayName,
        agent: catalog.first { $0.id == agent }?.name)
      // The page closes when the chat is selected; a refused open returns to the form.
      guard workspace.error == nil else { return }
      launched = result.workspaceId
      rememberProject()
      memory.choices.pick(agent: agent, model: model)
      memory.choices.cloud = true
      draft.clear()
      uploads = nil
      await workspace.refreshCloud()
    } catch {
      workspace.account.recordAuthenticationFailure(error)
      failure = error.localizedDescription
    }
  }
  /// What an agent is asked when a chat starts with files and no words.
  private static let filesOnly = "Please review the attached files."
  /// Uploads the draft's files under one new request's identity, which it returns with them.
  private func uploadFiles() async throws -> (String, [JSONValue]) {
    let limit = options?.context.launchAttachmentLimit ?? CloudLaunchFiles.defaultLimit
    guard draft.files.count <= limit else {
      throw ClientError("A cloud message takes up to \(limit) files. Remove some and send again.")
    }
    uploading = true
    defer { uploading = false }
    let request = uploads?.request ?? UUID().uuidString
    var done = uploads?.files ?? [:]
    do {
      for file in draft.files where done[file.id] == nil {
        done[file.id] = try await client.uploadLaunchFile(
          file.data, name: file.name, uploadID: file.id, idempotencyKey: request)
        uploads = (request, done)
      }
    } catch let error as ClientError where error.code == "cloud_launch_upload_expired" {
      // Sending again starts over under a new identity.
      uploads = nil
      throw error
    }
    return (request, draft.files.compactMap { done[$0.id] })
  }
  /// Definite refusals: the request was validated and rejected, so no workspace exists.
  private static func rejected(_ error: ClientError) -> Bool {
    guard let code = error.code else { return false }
    return code == "agent_connection_required" || code.hasPrefix("invalid_")
      || [
        "cloud_launch_upload_expired", "cloud_launch_attachments_limited",
        "cloud_launch_attachments_runtime_update_required", "cloud_task_assets_too_large",
        "too_many_launch_assets", "launch_asset_unavailable", "launch_asset_released",
        "cloud_provider_unavailable", "cloud_size_unavailable", "runtime_agent_unsupported",
        "runtime_permission_import_required", "access-unavailable",
      ].contains(code)
  }
}
