import SwiftUI
import ZuseCore

/// One computer the app talks to, or one cloud workspace: its connection, its lists and how it is
/// doing. Every saved computer has one, so they connect side by side and one that is off never
/// holds up the others. The workspace shows a chat through whichever one it has in focus.
@MainActor @Observable final class ComputerConnection {
  private(set) var source: WorkspaceModel.Source
  /// Interns hosted here, live from `WatchInterns`.
  let interns = InternStore()
  let pullRequests: PullRequestStore
  var name: String?
  var projects: [ProjectRow] = []
  var sessions: [SessionRow] = []
  var archivedSessions: [SessionRow] = []
  /// Sessions added to the chats here, oldest first.
  var addedSessions: [SessionRow] = []
  /// Models offered by this computer, warmed once connected so New Chat opens ready.
  var modelCatalog: [ModelProvider] = []
  /// The Claude Code and Codex accounts saved on the computer; nil until it said.
  private(set) var agentLogins: [AgentLogin]?
  /// Other computers/environments this computer is connected to.
  var connectedComputers: [ConnectedComputer] = []
  var listProblem: String?
  private(set) var rpc: RPCClient?
  private(set) var loading = false
  /// Why the last attempt failed, in words for the user.
  var problem: String?
  /// It answered on none of its known addresses: off, asleep, or on another network, where
  /// pairing again from there gives the phone its new address.
  var unreachable = false
  /// Set only when a failure outlasts automatic retries or needs the user; brief reconnects stay
  /// quiet.
  var issue = false
  /// The reconnect notice, shown only once the connection has been down long enough to notice:
  /// brief handoffs (a runtime swap, a route move) stay invisible.
  private(set) var noticeVisible = false
  private(set) var archive: ArchiveStore?
  /// A cloud computer you asked to open is woken by its attempts until it connects; a reconnect
  /// to one you were already in never wakes a computer that went to sleep.
  @ObservationIgnored var wakesCloud = false

  @ObservationIgnored private weak var workspace: WorkspaceModel?
  /// Decides when to open, check and replace the connection. Changed only through `drive`.
  @ObservationIgnored private var owner = ConnectionOwner()
  @ObservationIgnored private var wakeTask: Task<Void, Never>?
  @ObservationIgnored private var checkTask: Task<Void, Never>?
  @ObservationIgnored private var attempt = UUID()
  @ObservationIgnored private var attemptTask: Task<Void, Never>?
  @ObservationIgnored private var listsTask: Task<Void, Never>?
  @ObservationIgnored private var catalogTask: Task<Void, Never>?
  @ObservationIgnored private var loginsTask: Task<Void, Never>?
  @ObservationIgnored private var peersTask: Task<Void, Never>?
  @ObservationIgnored private var saveTask: Task<Void, Never>?
  @ObservationIgnored private var noticeTask: Task<Void, Never>?
  @ObservationIgnored private var issueTask: Task<Void, Never>?
  @ObservationIgnored private var interruptionTask: Task<Void, Never>?
  @ObservationIgnored private weak var internsClient: RPCClient?
  @ObservationIgnored private weak var pullRequestsClient: RPCClient?
  /// Held while the connection runs through an SSH port forward.
  @ObservationIgnored private var sshLease: SSHSession?
  @ObservationIgnored private var sshForwardPort: Int?

  init(_ source: WorkspaceModel.Source, in workspace: WorkspaceModel) {
    self.source = source
    self.workspace = workspace
    pullRequests = workspace.makePullRequestStore()
    name = remote?.displayName
  }

  // MARK: How it is doing

  var state = "Not connected" {
    didSet {
      guard state != oldValue else { return }
      ZuseTrace.log(
        "state", "\(traceName): \(oldValue) → \(state)\(problem.map { " · " + $0 } ?? "")")
      if state == "Connected" {
        wakesCloud = false
        unreachable = false
      }
      updateIssue()
      updateNotice()
      // "Last connected" means the last moment the connection worked.
      if oldValue == "Connected" { workspace?.recordComputer(self) }
    }
  }
  var connected: Bool { state == "Connected" }
  var remote: RemoteConnection? {
    if case .remote(let connection) = source { return connection }
    return nil
  }
  var deviceID: String? {
    switch source {
    case .remote(let connection): return connection.environmentID
    case .environment(let id): return id
    case .cloud: return nil
    }
  }
  var displayName: String { name ?? "Computer" }
  /// Its name for tight places.
  var shortName: String {
    displayName.count > 16 ? displayName.prefix(15) + "…" : displayName
  }
  var status: ComputerState {
    switch state {
    case "Connected": return interrupted ? .connecting : .connected
    case "Not connected": return .idle
    default: return issue ? .unreachable : .connecting
    }
  }
  private func updateNotice() {
    switch state {
    case "Connected", "Preview · offline", "Not connected":
      noticeTask?.cancel()
      noticeTask = nil
      noticeVisible = false
    case "Connection needs attention":
      noticeVisible = true
    default:
      guard !noticeVisible, noticeTask == nil else { return }
      noticeTask = Task { [weak self] in
        try? await Task.sleep(for: .milliseconds(1500))
        guard !Task.isCancelled, let self else { return }
        self.noticeTask = nil
        if !["Connected", "Not connected", "Preview · offline"].contains(self.state) {
          self.noticeVisible = true
        }
      }
    }
  }
  private func updateIssue() {
    switch state {
    case "Connected", "Not connected", "Preview · offline":
      issueTask?.cancel()
      issueTask = nil
      issue = false
    case "Connection needs attention":
      issueTask?.cancel()
      issueTask = nil
      issue = true
    case "Offline · reconnecting":
      guard issueTask == nil, !issue else { return }
      issueTask = Task { [weak self] in
        try? await Task.sleep(for: .seconds(8))
        guard !Task.isCancelled else { return }
        self?.issue = true
      }
    default:
      // Connecting and synchronizing keep any grace period that is already running.
      break
    }
  }

  // MARK: Route

  var route: PairedRouteStatus? {
    didSet {
      if let route,
        route.state != oldValue?.state || route.kind != oldValue?.kind
          || route.label != oldValue?.label
      {
        ZuseTrace.log(
          "route",
          "\(traceName): \(route.state) kind=\(route.kind?.rawValue ?? "-") \(route.label ?? "")"
            + " rtt=\(route.rttMs.map(String.init) ?? "-")")
      }
      if let route, route.kind != nil, ["Connected", "Synchronizing…"].contains(state),
        route.kind != oldValue?.kind
          || Set(route.routes.map(\.remembered)) != Set(oldValue?.routes.map(\.remembered) ?? [])
      {
        workspace?.recordComputer(self, route: route.kind)
      }
      updateInterruption()
    }
  }
  var tunneled: Bool { remote?.ssh?.tunnel == true }
  /// A paired computer whose own addresses didn't answer, reached through the account it is
  /// also linked to.
  private(set) var throughAccount = false
  /// "SSH tunnel" for forwarded connections, otherwise the route the link reports.
  var routeLabel: String? {
    throughAccount ? "Zuse account" : tunneled ? "SSH tunnel" : route?.label
  }
  var roundTrip: Int? { tunneled ? nil : route?.rttMs }
  /// The open connection lost its route and is still looking for another. Set only after a
  /// moment, so a quick move between Wi‑Fi and Tailscale stays invisible.
  private(set) var interrupted = false
  private func updateInterruption() {
    guard route?.state == "reattaching" else {
      interruptionTask?.cancel()
      interruptionTask = nil
      interrupted = false
      return
    }
    guard interruptionTask == nil else { return }
    interruptionTask = Task { [weak self] in
      try? await Task.sleep(for: .milliseconds(1500))
      guard !Task.isCancelled, let self, self.route?.state == "reattaching" else { return }
      self.interrupted = true
    }
  }

  // MARK: Opening and closing

  /// Makes sure it is open or being opened, trying now if it was waiting to.
  func open() {
    if Self.isPreview { return }
    prepareArchive()
    switch owner.phase {
    case .opening, .open: break
    case .idle, .waiting, .needsUser: dial()
    }
  }
  /// A fresh attempt in place of whatever there is.
  func reopen() { dial() }
  /// Uses new details for the same computer, like a renewed token.
  func update(_ source: WorkspaceModel.Source) {
    let old = remote
    self.source = source
    name = remote?.displayName ?? name
    if old?.token != remote?.token || old?.pairingLink != remote?.pairingLink
      || old?.certificatePin != remote?.certificatePin || old?.ssh != remote?.ssh
    {
      if owner.phase != .idle { dial() }
    }
  }
  func close() {
    hangUp()
    owner.closed()
    wakeTask?.cancel()
    saveTask?.cancel()
    loading = false
    wakesCloud = false
    unreachable = false
    problem = nil
    state = "Not connected"
    interns.detach()
    pullRequests.detach()
    projects = []
    sessions = []
    archivedSessions = []
    addedSessions = []
    modelCatalog = []
    agentLogins = nil
    connectedComputers = []
    listProblem = nil
    if let archive { Task { await archive.releaseMemory() } }
    archive = nil
  }
  /// Sample data stands in for a connection.
  private static var isPreview: Bool {
    #if DEBUG
      return ProcessInfo.processInfo.arguments.contains("--native-preview")
        && !CloudPreview.enabled
    #else
      return false
    #endif
  }
  private func hangUp() {
    attempt = UUID()
    attemptTask?.cancel()
    checkTask?.cancel()
    listsTask?.cancel()
    catalogTask?.cancel()
    loginsTask?.cancel()
    peersTask?.cancel()
    pullRequests.disconnected()
    if let rpc { Task { await rpc.close() } }
    rpc = nil
    route = nil
    throughAccount = false
    releaseTunnel()
  }
  private func releaseTunnel() {
    if let lease = sshLease {
      let port = sshForwardPort
      Task {
        if let port { await lease.stopForwarding(port) }
        await SSHSessionPool.shared.release(lease)
      }
    }
    sshLease = nil
    sshForwardPort = nil
  }
  private func prepareArchive() {
    if archive == nil { archive = try? workspace?.makeArchive(for: source) }
  }
  private func dial() {
    if Self.isPreview { return }
    hangUp()
    prepareArchive()
    let attempt = attempt
    let started = ContinuousClock.now
    loading = true
    problem = nil
    state = "Connecting…"
    let limit = ConnectionOwner.limit(cloud: source.isCloud)
    note { $0.opening(within: limit) }
    ZuseTrace.log("connect", "start \(traceDescription)")
    attemptTask = Task {
      do {
        // A missing archive has a reason worth showing, like being signed out.
        if archive == nil { archive = try workspace?.makeArchive(for: source) }
        await showSavedLists()
        if let archive { await pullRequests.restore(from: archive) }
        let client = try await connect(attempt)
        guard attempt == self.attempt, !Task.isCancelled else {
          await client.close()
          return
        }
        rpc = client
        watchClose(of: client)
        ZuseTrace.log("connect", "\(traceName): up after \(ZuseTrace.ms(since: started))ms")
        let repairsItself = repairsItself
        note { $0.opened(repairsItself: repairsItself) }
        state = "Synchronizing…"
        await workspace?.connectionOpened(self)
        guard rpc === client, !Task.isCancelled else { return }
        try await refreshLists()
        guard rpc === client, !Task.isCancelled else { return }
        state = "Connected"
        loading = false
        warmModelCatalog(of: client)
        if await client.canonical {
          if !source.isCloud { refreshConnectedComputers(of: client) }
          followLists(of: client)
        }
        ZuseTrace.log(
          "connect",
          "\(traceName): \(projects.count) projects, \(sessions.count) chats at \(ZuseTrace.ms(since: started))ms"
        )
        await workspace?.connectionReady(self)
      } catch {
        ZuseTrace.log(
          "connect",
          "\(traceName): failed at \(ZuseTrace.ms(since: started))ms cancelled=\(Task.isCancelled): \(error)"
        )
        guard attempt == self.attempt, !Task.isCancelled else { return }
        fail(error)
      }
    }
  }
  /// The connection couldn't be opened, or stopped working.
  func fail(_ error: Error) {
    let failure = error as? ClientError
    let needsUser = failure?.requiresUserAction == true
    hangUp()
    loading = false
    problem = error.localizedDescription
    if failure?.code == ClientError.computerUnreachable, let remote {
      unreachable = true
      issue = true
      problem = workspace?.unreachableTip(for: remote) ?? problem
    }
    state = needsUser ? "Connection needs attention" : "Offline · reconnecting"
    workspace?.connectionLost(self, error: error)
    note { $0.failed(needsUser: needsUser) }
  }
  private func connect(_ attempt: UUID) async throws -> RPCClient {
    guard let workspace else { throw CancellationError() }
    switch source {
    case .cloud(let id):
      // Each runtime state the server reports while the cloud computer wakes restarts the
      // connect deadline: a slow wake is progress, only silence is a stall.
      let client = try await workspace.cloud.connect(
        workspaceID: id, wakeIfPaused: wakesCloud,
        progress: { [weak self] _ in
          Task { @MainActor in
            guard let self, attempt == self.attempt else { return }
            self.note { $0.progressed() }
          }
        })
      name = "Cloud workspace"
      return client
    case .environment(let id):
      let environment = workspace.environments.first { $0.id == id }
      let client = try await workspace.cloud.connectEnvironment(
        id, proof: workspace.deviceProof(),
        canonicalAccount: environment?.canonicalAccount == true)
      workspace.learnName(await client.engineInfo["deviceName"].string, of: id)
      name = workspace.computerName(id, label: environment?.label)
      return client
    case .remote(let connection):
      guard let environment = workspace.accountEnvironment(for: connection),
        environment.canonicalAccount
      else { return try await connectPaired(connection, attempt: attempt) }
      return try await connectPaired(connection, orThrough: environment, attempt: attempt)
    }
  }
  /// The pairing first, then the account route to the same computer. The pairing gets a head
  /// start rather than all the time there is: away from home its addresses only go unanswered.
  private func connectPaired(
    _ connection: RemoteConnection, orThrough environment: RemoteEnvironment, attempt: UUID
  ) async throws -> RPCClient {
    guard let workspace else { throw CancellationError() }
    let paired = Task { try await connectPaired(connection, attempt: attempt) }
    var late = false
    let deadline = Task {
      try await Task.sleep(for: .seconds(connection.ssh == nil ? 4 : 10))
      late = true
      paired.cancel()
    }
    let failure: Error
    do {
      defer { deadline.cancel() }
      return try await withTaskCancellationHandler {
        try await paired.value
      } onCancel: {
        paired.cancel()
      }
    } catch { failure = error }
    guard attempt == self.attempt, !Task.isCancelled else { throw CancellationError() }
    ZuseTrace.log("connect", "\(traceName): pairing didn't answer, trying the account")
    releaseTunnel()
    route = nil
    throughAccount = true
    note { $0.progressed() }
    do {
      // The connection checks that the computer it reaches is this one.
      let client = try await workspace.cloud.connectEnvironment(
        environment.id, proof: workspace.deviceProof(), canonicalAccount: true)
      workspace.learnName(await client.engineInfo["deviceName"].string, of: environment.id)
      return client
    } catch {
      guard attempt == self.attempt, !Task.isCancelled else { throw CancellationError() }
      throughAccount = false
      // The pairing's own answer says more; one that was only slow gets the time it needs.
      guard late else { throw failure }
      note { $0.progressed() }
      return try await connectPaired(connection, attempt: attempt)
    }
  }
  private func connectPaired(_ connection: RemoteConnection, attempt: UUID) async throws
    -> RPCClient
  {
    guard let workspace else { throw CancellationError() }
    let client = try await makeClient(for: connection, attempt: attempt)
    do {
      try await client.connect()
      let native = await client.canonical
      let descriptor =
        native ? await client.engineInfo : try await client.call("connect.describe")
      let identity = descriptor[native ? "deviceId" : "environmentId"].string
      if let id = connection.environmentID, identity != id {
        throw ClientError(
          "The paired computer identity no longer matches.", code: "identity-changed")
      }
      guard attempt == self.attempt, !Task.isCancelled else { throw CancellationError() }
      var verified = connection
      verified.environmentID = identity ?? connection.environmentID
      let reported = ComputerName.known(descriptor["deviceName"].string)
      if let id = verified.environmentID { workspace.learnName(reported, of: id) }
      // A name given here stays; otherwise the computer's own, then its account's.
      verified.label =
        ComputerName.known(connection.label) ?? reported
        ?? ComputerName.known(descriptor["label"].string)
        ?? ComputerName.known(
          workspace.environments.first(where: { $0.id == verified.environmentID })?.label)
      source = .remote(verified)
      name = verified.displayName
      try workspace.rememberComputer(verified, via: self)
      return client
    } catch {
      await client.close()
      throw error
    }
  }
  private func makeClient(for connection: RemoteConnection, attempt: UUID) async throws -> RPCClient
  {
    guard var url = URLComponents(string: connection.address), let endpoint = url.url else {
      throw ClientError("Invalid connection address.")
    }
    try PairingLink.validate(endpoint, webSocket: true)
    var items = (url.queryItems ?? []).filter { $0.name != "token" }
    if !connection.token.isEmpty {
      items.append(URLQueryItem(name: "token", value: connection.token))
    }
    url.queryItems = items
    guard let address = url.url else { throw ClientError("Invalid remote address.") }
    guard let invitation = connection.pairingLink else {
      if let pin = connection.certificatePin, address.scheme == "wss" {
        return try RPCClient(
          url: address, session: PinnedConnection.session(pin: pin), ownsSession: true)
      }
      return try RPCClient(url: address)
    }
    var link = invitation
    if let ssh = connection.ssh, ssh.tunnel {
      // Re-establish the forward first; the paired link then treats it as one more route.
      let session = try await SSHSessionPool.shared.acquire(
        ssh.target, expectedHostKey: ssh.hostKey)
      guard attempt == self.attempt, !Task.isCancelled else {
        await SSHSessionPool.shared.release(session)
        throw CancellationError()
      }
      sshLease = session
      let parsed = try InvitationLink(invitation)
      let port = try await session.forward(toHost: parsed.host, port: parsed.port)
      guard attempt == self.attempt, !Task.isCancelled else {
        await session.stopForwarding(port)
        throw CancellationError()
      }
      sshForwardPort = port
      link = parsed.rewritingOrigin(port: port)
    }
    return try RPCClient(
      pairingLink: link,
      // Every pairing with this computer shares the addresses that worked; over an SSH tunnel
      // the route is the tunnel, so nothing is remembered.
      place: connection.ssh?.tunnel == true ? nil : connection.environmentID,
      onRoute: { [weak self] status in
        Task { @MainActor in
          // What an earlier attempt's link reports no longer matters.
          if let self, self.attempt == attempt, !self.throughAccount { self.route = status }
        }
      })
  }
  /// A connection that ends on its own is noticed at once instead of at the next check.
  private func watchClose(of client: RPCClient) {
    Task { [weak self] in
      await client.setOnClose { [weak self, weak client] error in
        Task { @MainActor in
          guard let self, let client, self.rpc === client, !(error is CancellationError) else {
            return
          }
          ZuseTrace.log("connect", "\(self.traceName): ended on its own → reconnecting")
          self.fail(error)
        }
      }
    }
  }

  // MARK: Staying connected

  /// Tells the connection's owner what happened and carries out what it decides.
  func drive(_ event: (inout ConnectionOwner) -> ConnectionOwner.Step?) {
    let step = event(&owner)
    wakeTask?.cancel()
    wakeTask = owner.wakeAt.map { wakeAt in
      Task { [weak self] in
        try? await Task.sleep(until: wakeAt, clock: .continuous)
        guard !Task.isCancelled else { return }
        self?.drive { $0.due() }
      }
    }
    switch step {
    case nil: break
    case .dial: dial()
    case .abandon: abandon()
    case .check(let limit): check(within: limit)
    }
  }
  func note(_ event: (inout ConnectionOwner) -> Void) {
    drive {
      event(&$0)
      return nil
    }
  }
  func cancelCheck() { checkTask?.cancel() }
  private func abandon() {
    ZuseTrace.log("connect", "\(traceName): attempt took too long, given up")
    // Its own failure handling is skipped once cancelled, so this resolves the state.
    hangUp()
    loading = false
    problem = problem ?? "\(displayName) didn’t answer in time. Reconnecting…"
    state = "Offline · reconnecting"
  }
  private func check(within limit: Duration) {
    checkTask?.cancel()
    guard let rpc else { return }
    checkTask = Task {
      let answered = await Self.answers(rpc, within: limit)
      guard !Task.isCancelled, self.rpc === rpc else { return }
      if !answered { ZuseTrace.log("connect", "\(traceName): no answer within \(limit)") }
      drive {
        guard answered else { return $0.silent() }
        $0.answered()
        return nil
      }
    }
  }
  /// A paired link checks its own sockets and moves between routes. One through an SSH tunnel
  /// can't: its only route ends with the tunnel.
  private var repairsItself: Bool { !tunneled && route?.resumable == true }
  /// One cheap round trip, bounded: true only if the engine answered in time.
  private nonisolated static func answers(_ rpc: RPCClient, within limit: Duration) async -> Bool {
    await withTaskGroup(of: Bool.self) { group in
      group.addTask {
        let method = await rpc.canonical ? "EngineInfo" : "connect.describe"
        return (try? await rpc.call(method)) != nil
      }
      group.addTask {
        try? await Task.sleep(for: limit)
        return false
      }
      let first = await group.next() ?? false
      group.cancelAll()
      return first
    }
  }

  // MARK: Lists

  private func warmModelCatalog(of client: RPCClient) {
    catalogTask?.cancel()
    catalogTask = Task { [weak self] in
      guard let loaded = try? await ModelProvider.load(client), !loaded.isEmpty else { return }
      guard !Task.isCancelled, let self, self.rpc === client else { return }
      self.modelCatalog = loaded
    }
    refreshLogins()
  }
  /// Reads the accounts again: one may have been added since.
  func refreshLogins() {
    guard let client = rpc else { return }
    loginsTask?.cancel()
    loginsTask = Task { [weak self] in
      guard let logins = await AgentLogin.load(client) else { return }
      guard !Task.isCancelled, let self, self.rpc === client else { return }
      if self.agentLogins != logins { self.agentLogins = logins }
    }
  }
  private func refreshConnectedComputers(of client: RPCClient) {
    peersTask?.cancel()
    peersTask = Task { [weak self] in
      let peers = await CanonicalWorkspace(client).connectedComputers()
      guard !Task.isCancelled, let self, self.rpc === client else { return }
      if self.connectedComputers != peers { self.connectedComputers = peers }
    }
  }
  func loadModelCatalog(force: Bool = false) async throws -> [ModelProvider] {
    if !force, !modelCatalog.isEmpty { return modelCatalog }
    guard let client = rpc else { throw ClientError("Connect to a computer first.") }
    let loaded = try await ModelProvider.load(client)
    if rpc === client, !loaded.isEmpty { modelCatalog = loaded }
    return loaded
  }

  /// Reads the projects and chats as the computer has them now.
  func refreshLists() async throws {
    guard let rpc else { return }
    if await rpc.canonical {
      try await showLists(of: rpc)
      return
    }
    let listed = try await rpc.call("workspace.list").decode([ProjectRow].self)
    guard self.rpc === rpc, !Task.isCancelled else { return }
    projects = listed
    let result = await SessionCatalog.load(listed.map(\.id)) { projectID in
      try await rpc.call("session.list", ["projectId": .string(projectID)]).decode(
        [SessionRow].self)
    }
    guard self.rpc === rpc, !Task.isCancelled else { return }
    let failed = Set(result.failedProjectIDs)
    sessions = result.rows + sessions.filter { failed.contains($0.projectId) }
    listProblem =
      failed.isEmpty ? nil : "Some project chats could not be loaded. Pull to refresh."
    if failed.isEmpty { scheduleSave() }
  }
  private func showLists(of client: RPCClient) async throws {
    async let spaces = client.spaces.rows()
    let chats = try await client.chats.rows()
    let listed = CanonicalWorkspace.projects(try await spaces)
    guard rpc === client, !Task.isCancelled else { return }
    // Every conversation on a cloud computer is a session of its one chat.
    let (active, archived) = CanonicalWorkspace.partition(chats, listingSessions: source.isCloud)
    let added = CanonicalWorkspace.addedSessions(chats)
    let known = Set(listed.map(\.id))
    let shown = active.filter { known.contains($0.projectId) }
    let put = archived.filter { known.contains($0.projectId) }
    listProblem = nil
    let changed = listed != projects || shown != sessions || put != archivedSessions
    if listed != projects { projects = listed }
    if shown != sessions { sessions = shown }
    if put != archivedSessions { archivedSessions = put }
    if added != addedSessions { addedSessions = added }
    workspace?.listsChanged(self, chats: chats)
    if changed { scheduleSave() }
  }
  /// Keeps the lists current for as long as this connection lasts: a chat started, renamed or
  /// archived on the computer shows up here on its own.
  private func followLists(of client: RPCClient) {
    listsTask?.cancel()
    listsTask = Task { [weak self] in
      while !Task.isCancelled, await client.isOpen {
        await withTaskGroup(of: Void.self) { group in
          for list in [await client.chats, await client.spaces] {
            group.addTask {
              do {
                for try await _ in await list.updates() {
                  try await self?.showLists(of: client)
                  // Running chats touch the list many times a second.
                  try await Task.sleep(for: .milliseconds(250))
                }
              } catch {}
            }
          }
          // Either ending starts both over.
          await group.next()
          group.cancelAll()
        }
        try? await Task.sleep(for: .seconds(1))
      }
    }
  }
  /// Attaches what reads from this computer beyond its lists.
  func attachStores(pullRequests wantsPullRequests: Bool) {
    guard let rpc else { return }
    if internsClient !== rpc {
      internsClient = rpc
      interns.attach(rpc)
    }
    if wantsPullRequests, pullRequestsClient !== rpc {
      pullRequestsClient = rpc
      pullRequests.attach(rpc)
    }
  }
  /// Where the lists are kept, so the next launch shows them at once.
  private static let savedListsKey = "__catalog"
  private func showSavedLists() async {
    guard projects.isEmpty, sessions.isEmpty, let archive,
      let saved = try? await archive.load(Self.savedListsKey).metadata,
      projects.isEmpty, sessions.isEmpty, !Task.isCancelled
    else { return }
    projects = (try? saved["projects"].decode([ProjectRow].self)) ?? []
    sessions = (try? saved["sessions"].decode([SessionRow].self)) ?? []
    ZuseTrace.log("cache", "\(traceName): \(sessions.count) saved chats before connecting")
  }
  /// Saves the lists shortly after they change, only from live data.
  func scheduleSave() {
    saveTask?.cancel()
    guard let archive, rpc != nil else { return }
    let snapshot = (projects, sessions)
    saveTask = Task {
      try? await Task.sleep(for: .milliseconds(500))
      guard !Task.isCancelled else { return }
      do {
        let encoder = JSONEncoder()
        let decoder = JSONDecoder()
        let value: JSONValue = .object([
          "projects": try decoder.decode(JSONValue.self, from: encoder.encode(snapshot.0)),
          "sessions": try decoder.decode(JSONValue.self, from: encoder.encode(snapshot.1)),
        ])
        try await archive.saveMetadata(value, sessionID: Self.savedListsKey)
      } catch {
        ZuseTrace.log("cache", "save failed: \(error)")
      }
    }
  }

  // MARK: Trace

  private var traceName: String {
    switch source {
    case .remote(let connection): return ZuseTrace.redact(connection.address)
    case .cloud(let id): return "cloud " + id
    case .environment(let id): return "environment " + id
    }
  }
  private var traceDescription: String {
    guard let remote else { return traceName }
    return "computer \(traceName) link=\(remote.pairingLink.map(ZuseTrace.redact) ?? "none")"
      + " lastRoute=\(remote.lastRoute?.rawValue ?? "none") ssh=\(remote.ssh != nil)"
  }
}
