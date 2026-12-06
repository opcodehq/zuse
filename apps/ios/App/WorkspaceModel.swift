import CryptoKit
import Network
import SwiftUI
import ZuseCore

/// Inline boot status shown in an open cloud chat while its computer provisions in the background.
/// Reconnect and failure states are left to `connectionNotice`; this only covers the first boot.
struct CloudStartupStatus: Equatable {
  let detail: String
}

@MainActor @Observable final class WorkspaceModel {
  let account = Account()
  /// Zappers hosted by the open computer, live from `WatchZappers`.
  let zappers = ZapperStore()
  let pullRequests = PullRequestStore()
  var cloudChats: [CloudChat] = []
  private(set) var cloudRequestsBusy = Set<String>()
  private(set) var pendingCloudActions: [String: CloudWorkspaceAction] = [:]
  var cloudCatalogProblem: String?
  var shouldPollCloudCatalog: Bool {
    foreground && networkAvailable && !account.reauthenticationRequired
      && cloudChats.contains { $0.isTransitioning }
  }
  var environments: [RemoteEnvironment] = []
  private(set) var savedConnections: [RemoteConnection] = []
  private(set) var connectedComputer: String?
  private(set) var gitStates: [String: JSONValue] = [:]
  private var gitQueue: [(String, SessionRow)] = []
  private var gitQueued = Set<String>()
  private var gitWorker: Task<Void, Never>?
  var projects: [ProjectRow] = []
  var sessions: [SessionRow] = []
  /// Archived chats on the open computer, loaded with the session catalog.
  var archivedSessions: [SessionRow] = []
  /// Chats with a restore request in flight.
  var restoringChats = Set<String>()
  var selectedProject: ProjectRow?
  var selectedSession: SessionRow?
  var transcript = Transcript()
  var error: String?
  var connectionState = "Not connected" {
    didSet {
      guard connectionState != oldValue else { return }
      if connectionState == "Connected" {
        cloudOpenIntent = nil
        startLiveness()
      } else if connectionState != "Synchronizing…" {
        livenessTask?.cancel()
        livenessTask = nil
      }
      ZuseTrace.log(
        "state", "\(oldValue) → \(connectionState)\(connectionProblem.map { " · " + $0 } ?? "")")
      updateConnectionIssue()
      updateConnectionNotice()
      // "Last connected" means the last moment the connection worked.
      if oldValue == "Connected" { recordActiveComputer() }
    }
  }
  /// Set only when a failure outlasts automatic retries or needs the user; brief reconnects stay quiet.
  private(set) var connectionIssue = false
  /// The paired computer answered on none of its known addresses: off, asleep, or on another
  /// network, where pairing again from there gives the phone its new address.
  private(set) var computerUnreachable = false
  /// Set while an automatic retry tears its old attempt down, so the passing "Not connected"
  /// doesn't hide a problem the user should still see.
  private var restartingConnection = false
  /// The reconnect notice, shown only once the connection has been down long enough to notice:
  /// brief handoffs (a runtime swap, a route move) stay invisible.
  private(set) var connectionNoticeVisible = false
  private var connectionNoticeTask: Task<Void, Never>?
  private func updateConnectionNotice() {
    switch connectionState {
    case "Connected", "Preview · offline":
      connectionNoticeTask?.cancel()
      connectionNoticeTask = nil
      connectionNoticeVisible = false
    case "Not connected":
      // A retry passes through here; only a real disconnect hides the notice.
      guard !restartingConnection else { return }
      connectionNoticeTask?.cancel()
      connectionNoticeTask = nil
      connectionNoticeVisible = false
    case "Connection needs attention":
      connectionNoticeVisible = true
    default:
      guard !connectionNoticeVisible, connectionNoticeTask == nil else { return }
      connectionNoticeTask = Task { [weak self] in
        try? await Task.sleep(for: .milliseconds(1500))
        guard !Task.isCancelled, let self else { return }
        self.connectionNoticeTask = nil
        if !["Connected", "Not connected", "Preview · offline"].contains(self.connectionState) {
          self.connectionNoticeVisible = true
        }
      }
    }
  }
  private var connectionIssueTask: Task<Void, Never>?
  private func updateConnectionIssue() {
    if connectionState == "Not connected" && restartingConnection { return }
    if connectionState == "Connected" { computerUnreachable = false }
    switch connectionState {
    case "Connected", "Not connected", "Preview · offline":
      connectionIssueTask?.cancel()
      connectionIssueTask = nil
      connectionIssue = false
    case "Connection needs attention":
      connectionIssueTask?.cancel()
      connectionIssueTask = nil
      connectionIssue = true
    case "Offline · reconnecting":
      guard connectionIssueTask == nil, !connectionIssue else { return }
      connectionIssueTask = Task { [weak self] in
        try? await Task.sleep(for: .seconds(8))
        guard !Task.isCancelled else { return }
        self?.connectionIssue = true
      }
    default:
      // Connecting and synchronizing keep any grace period that is already running.
      break
    }
  }
  var connectionProblem: String?
  /// The chat the user asked to open whose connection is still coming up. Only this, or a chat
  /// opened directly, may be put on screen; restores and reconnects never navigate.
  private(set) var requestedSessionID: String?
  /// True once for the requested chat, clearing the request.
  func takeOpenRequest(for sessionID: String) -> Bool {
    guard requestedSessionID == sessionID else { return false }
    requestedSessionID = nil
    return true
  }
  var loading = false
  var clearingAccount = false
  private var sessionActivity = SessionActivity()
  var sessionReady: Bool { sessionActivity.isReady }
  var composerEditable: Bool { sessionReady && !enqueueing }
  var sessionSelection: UUID { sessionActivity.generation }
  var sessionRestorationError: String? { sessionActivity.restorationError }
  var sending: Bool { sessionActivity.isActive(.send) }
  private var enqueueing: Bool { sessionActivity.isActive(.enqueue) }
  private var respondingInteractions = Set<String>()
  var paging: Bool { sessionActivity.isActive(.page) }
  var draft = ""
  private(set) var rpc: RPCClient?
  private var connectionTask: Task<Void, Never>?
  /// Bounds a single connect attempt so the UI never sits on "Connecting…" forever: if the
  /// attempt has not come up by its deadline it is resolved to a retryable state and retried.
  private var connectTimeoutTask: Task<Void, Never>?
  private var timelineTask: Task<Void, Never>?
  private var selection = UUID()
  private var source: Source?
  var attachments: [JSONValue] = []
  var uploading: Bool { sessionActivity.isActive(.upload) }
  var importingAttachment: Bool { sessionActivity.isActive(.attachmentImport) }
  /// Reserve the draft synchronously, before a picker or clipboard provider suspends.
  func beginAttachmentImport() -> SessionActivity.Lease? {
    guard composerEditable, !sending, !uploading, !importingAttachment,
      connectionState == "Connected", selectedSession != nil
    else {
      error = "Wait for the current attachment or send to finish, then attach the image again."
      return nil
    }
    return sessionActivity.begin(.attachmentImport)
  }
  func endAttachmentImport(_ lease: SessionActivity.Lease) { sessionActivity.end(lease) }
  var outbox: [PendingMessage] = []
  /// A just-created cloud chat shown immediately while its computer boots in the background, so the
  /// launch drops straight into the conversation instead of a blocking setup screen.
  private var provisionalCloudSession: SessionRow?
  private var archive: ArchiveStore?
  private var archives: [String: ArchiveStore] = [:]
  private var catalogRequest = UUID()
  private var sessionCatalogTask: Task<Void, Never>?
  var catalogProblem: String?
  private var hydratedCatalog: String?
  private var draftTask: Task<Void, Never>?
  private var checkpointTask: Task<Void, Never>?
  private var checkpointRevision = UUID()
  private var recoveryTask: Task<Void, Never>?
  private var heartbeatTask: Task<Void, Never>?
  /// Checks a live connection on return to the foreground instead of replacing it.
  private var resumeProbeTask: Task<Void, Never>?
  /// Pings the open connection so a dead socket is noticed in seconds, not on the next send.
  private var livenessTask: Task<Void, Never>?
  private var catalogSaveTask: Task<Void, Never>?
  /// Cloud workspaces whose runtime only takes server-admitted commands.
  private var admittedWorkspaces = Set<String>()
  /// Your computer while a cloud chat is open: its connection stays up behind the cloud one, so
  /// the list keeps its chats and going back needs no reconnect.
  private struct ParkedComputer {
    let connection: RemoteConnection
    var client: RPCClient?
    let projects: [ProjectRow]
    let sessions: [SessionRow]
    let archived: [SessionRow]
    let archive: ArchiveStore?
    let name: String?
  }
  private var parked: ParkedComputer?
  /// The cloud workspace you asked to open: its retries keep waking it until it connects.
  private var cloudOpenIntent: String?
  private var parkingComputer = false
  private var parkedLivenessTask: Task<Void, Never>?
  /// The computer chats the list shows: your computer's, also while a cloud chat is open.
  var listedProjects: [ProjectRow] { parkedCatalog?.projects ?? projects }
  var listedSessions: [SessionRow] { parkedCatalog?.sessions ?? sessions }
  var listedArchivedSessions: [SessionRow] { parkedCatalog?.archived ?? archivedSessions }
  /// Whether the list has computer chats to show: always, unless a cloud chat is the only place
  /// connected (its own sessions are not computer chats).
  var listsComputerChats: Bool { !(source?.isCloud ?? false) || parked != nil }
  var listedComputerName: String? {
    parkedCatalog.map { $0.name ?? $0.connection.displayName } ?? connectedComputer
  }
  private var parkedCatalog: ParkedComputer? {
    if case .cloud = source { return parked }
    return nil
  }
  private var runtimeExpiryTask: Task<Void, Never>?
  private var canonicalRuntimeRow: JSONValue = .null
  private var hydrationTask: Task<Void, Never>?
  /// Live canonical state for the subscribed chat; projected into `transcript` on a throttle so a
  /// burst of streaming tokens does not rebuild the whole transcript on the main thread per token.
  private var liveCanonical = CanonicalTranscript()
  /// The chat `liveCanonical` belongs to, and the chats read before it: reopening one shows what
  /// was loaded at once and fetches only what is new.
  private var liveTranscriptKey: String?
  private var heldTranscripts: [(key: String, transcript: CanonicalTranscript)] = []
  /// The open chat has older messages on its computer.
  private(set) var hasEarlierMessages = false
  private(set) var loadingEarlier = false
  /// The open chat has nothing to show until its computer answers.
  private(set) var openingTranscript = false
  /// Follows the connected computer's chats and projects.
  private var listsTask: Task<Void, Never>?
  private var lastTranscriptProjection = ContinuousClock.now
  private var transcriptProjectionPending = false
  private var transcriptCoalesceTask: Task<Void, Never>?
  private let transcriptCoalesceInterval: Duration = .milliseconds(50)
  private var sessionGeneration: UUID { sessionActivity.generation }
  /// Computers are retried at most every 8 seconds, so one that comes back is picked up quickly.
  private var recoveryBackoff = RetryBackoff(maximum: 8)
  private var healthySince: ContinuousClock.Instant?
  private var foreground = true
  private var networkAvailable = true
  private let network = NWPathMonitor()
  private(set) var linkRoute: PairedRouteStatus? {
    didSet {
      if let linkRoute,
        linkRoute.state != oldValue?.state || linkRoute.kind != oldValue?.kind
          || linkRoute.label != oldValue?.label
      {
        ZuseTrace.log(
          "route",
          "\(linkRoute.state) kind=\(linkRoute.kind?.rawValue ?? "-") \(linkRoute.label ?? "")"
            + " rtt=\(linkRoute.rttMs.map(String.init) ?? "-")")
      }
      if let linkRoute, linkRoute.kind != nil,
        ["Connected", "Synchronizing…"].contains(connectionState),
        linkRoute.kind != oldValue?.kind
          || Set(linkRoute.routes.map(\.remembered))
            != Set(oldValue?.routes.map(\.remembered) ?? [])
      {
        recordActiveComputer(route: linkRoute.kind)
      }
      updateLinkInterruption()
    }
  }
  /// The open connection lost its route and is still looking for another. Set only after a
  /// moment, so a quick move between Wi‑Fi and Tailscale stays invisible.
  private(set) var linkInterrupted = false
  var showsLinkInterruption: Bool { linkInterrupted && connectionState == "Connected" }
  private var linkInterruptionTask: Task<Void, Never>?
  private func updateLinkInterruption() {
    guard linkRoute?.state == "reattaching" else {
      linkInterruptionTask?.cancel()
      linkInterruptionTask = nil
      linkInterrupted = false
      return
    }
    guard linkInterruptionTask == nil else { return }
    linkInterruptionTask = Task { [weak self] in
      try? await Task.sleep(for: .milliseconds(1500))
      guard !Task.isCancelled, let self, self.linkRoute?.state == "reattaching" else { return }
      self.linkInterrupted = true
    }
  }
  /// The routes to a computer, with what the open connection has learned about them.
  func routeRows(for connection: RemoteConnection) -> [ComputerRouteRow] {
    guard connection.pairingLink != nil, connection.ssh?.tunnel != true else { return [] }
    let live = activeConnectionID == connection.id ? linkRoute : nil
    let routes = live.map(\.routes).flatMap { $0.isEmpty ? nil : $0 } ?? connection.knownRoutes
    return ComputerRouteRow.rows(
      routes, current: state(for: connection) == .connected ? live?.kind : nil,
      tailscale: tailscaleOn)
  }
  /// Whether this device's own Tailscale is on.
  var tailscaleOn: Bool {
    #if DEBUG
      if let preview = Self.computerPreview { return preview != "away" }
    #endif
    return TailnetPresence.isActive
  }
  /// Pairing again only helps a computer whose one saved address may have moved.
  var pairingAgainHelps: Bool {
    guard computerUnreachable, let id = activeConnectionID,
      let saved = savedConnections.first(where: { $0.id == id })
    else { return false }
    return !saved.knownRoutes.contains { $0.kind == .tailnet }
  }
  private var linkResumes: Bool { linkRoute?.resumable == true && rpc != nil }
  /// Held while the open connection runs through an SSH port forward.
  private var sshLease: SSHSession?
  private var sshForwardPort: Int?
  /// The connection state, plus the route it is using once there is one.
  var connectionSummary: String {
    if connectionState == "Connected", linkInterrupted { return "Reconnecting…" }
    guard connectionState == "Connected", let label = activeRouteLabel else {
      return connectionState
    }
    return linkRoute?.rttMs.map { "\(label) · \($0) ms" } ?? label
  }
  /// "SSH tunnel" for forwarded connections, otherwise the route the link reports.
  var activeRouteLabel: String? {
    if case .remote(let connection) = source, connection.ssh?.tunnel == true { return "SSH tunnel" }
    return linkRoute?.label
  }
  var activeConnectionID: String? {
    if case .remote(let connection) = source { return connection.id }
    return nil
  }
  var activeEnvironmentID: String? {
    if case .environment(let id) = source { return id }
    return nil
  }
  var isCloudActive: Bool {
    if case .cloud = source { return true }
    return false
  }
  /// Inline status for a cloud chat whose computer is still booting, so the open chat shows a small
  /// banner instead of a blocking setup screen. `nil` once the chat is connected.
  var cloudStartupStatus: CloudStartupStatus? {
    // Failures and lasting reconnects are surfaced by `connectionNotice`; stay out of that lane.
    guard case .cloud(let workspaceID) = source, connectionState != "Connected", !connectionIssue
    else { return nil }
    if connectionState == "Synchronizing…" {
      return CloudStartupStatus(detail: "Opening chat")
    }
    let chat = cloudChats.first { $0.workspaceId == workspaceID }
    if let chat, chat.isTransitioning {
      return CloudStartupStatus(detail: chat.statusLabel)
    }
    return CloudStartupStatus(detail: "Starting cloud computer")
  }
  private var activeState: ComputerState {
    switch connectionState {
    case "Connected": return linkInterrupted ? .connecting : .connected
    case "Not connected": return .idle
    default: return connectionIssue ? .unreachable : .connecting
    }
  }
  func state(for connection: RemoteConnection) -> ComputerState {
    activeConnectionID == connection.id ? activeState : .idle
  }
  func state(forEnvironment id: String) -> ComputerState {
    activeEnvironmentID == id ? activeState : .idle
  }
  func statusLine(for connection: RemoteConnection) -> String {
    let current = state(for: connection)
    let saved = savedConnections.first { $0.id == connection.id } ?? connection
    return ComputerStatusText.line(
      current, route: current == .connected ? activeRouteLabel : nil,
      rttMs: current == .connected && connection.ssh?.tunnel != true ? linkRoute?.rttMs : nil,
      lastConnected: saved.lastConnectedAt)
  }
  /// The Computers button's dot; nil hides it when nothing is set up.
  var computersIndicator: ComputerState? {
    guard !savedConnections.isEmpty || !environments.isEmpty else { return nil }
    switch source {
    case .remote, .environment: return activeState
    default: return .idle
    }
  }
  private func recordActiveComputer(route: RouteKind? = nil) {
    guard case .remote(let active) = source,
      let index = savedConnections.firstIndex(where: { $0.id == active.id })
    else { return }
    var updated = savedConnections
    updated[index].lastConnectedAt = Date()
    if let route, active.ssh?.tunnel != true { updated[index].lastRoute = route }
    if let routes = linkRoute?.routes, !routes.isEmpty, active.ssh?.tunnel != true {
      updated[index].routes = routes.map(\.remembered)
    }
    do {
      try Vault.write(JSONEncoder().encode(updated), key: "computers")
      savedConnections = updated
    } catch { self.error = error.localizedDescription }
  }
  private var drafts: [String: String] = [:]
  enum Source {
    case cloud(String)
    case environment(String)
    case remote(RemoteConnection)
    var isCloud: Bool {
      if case .cloud = self { return true }
      return false
    }
  }

  func restoreWorkspace() {
    guard source == nil, !ProcessInfo.processInfo.arguments.contains("--native-preview"),
      !ProcessInfo.processInfo.arguments.contains("--rpc-fixture")
    else { return }
    do {
      if let data = try Vault.read("last-workspace") {
        let saved = try JSONDecoder().decode(WorkspaceLocation.self, from: data)
        switch saved.kind {
        case .computer:
          if let connection = savedConnections.first(where: { $0.id == saved.id }) {
            openRemote(connection)
            return
          }
        case .cloud:
          // Cloud chats are listed over the API and open on demand; the list's live
          // connection is your computer, so a cloud chat left open doesn't hide it at launch.
          if let computer = recentComputer {
            openRemote(computer)
            return
          }
          if account.signedIn, account.archiveIdentity == saved.account {
            startConnection(.cloud(saved.id), sessionID: nil, wakePausedCloud: false)
            return
          }
        case .environment:
          if account.signedIn, account.archiveIdentity == saved.account {
            startConnection(
              saved.kind == .cloud ? .cloud(saved.id) : .environment(saved.id), sessionID: nil,
              wakePausedCloud: false)
            return
          }
        }
      }
    } catch { self.error = error.localizedDescription }
    // Nothing to resume (no last place, a cloud chat from another session, a removed
    // computer): reopen the computer you used most recently rather than an empty app.
    if let computer = recentComputer { openRemote(computer) }
  }
  /// Leaving a cloud chat goes back to your computer: the list shows its cached chats at once
  /// and the computer reconnects behind them, instead of the list keeping a cloud workspace's
  /// connection and losing every computer chat.
  func returnToComputer() {
    guard case .cloud = source, let computer = parked?.connection ?? recentComputer else { return }
    ZuseTrace.log("connect", "left the cloud chat → back to \(computer.displayName)")
    openRemote(computer)
  }
  /// The saved computer connected to most recently, if any.
  var recentComputer: RemoteConnection? {
    savedConnections.max {
      ($0.lastConnectedAt ?? .distantPast) < ($1.lastConnectedAt ?? .distantPast)
    }
  }

  init() {
    do {
      if ProcessInfo.processInfo.arguments.contains("--native-preview")
        || ProcessInfo.processInfo.arguments.contains("--rpc-fixture")
      {
        savedConnections = []
      } else if let data = try Vault.read("computers") {
        savedConnections = try JSONDecoder().decode([RemoteConnection].self, from: data)
      } else if let data = try Vault.read("remote") {
        savedConnections = [try JSONDecoder().decode(RemoteConnection.self, from: data)]
      }
    } catch { self.error = error.localizedDescription }
    network.pathUpdateHandler = { [weak self] path in
      let available = path.status == .satisfied
      ZuseTrace.log(
        "network",
        "path \(path.status) wifi=\(path.usesInterfaceType(.wifi)) cell=\(path.usesInterfaceType(.cellular))"
          + " expensive=\(path.isExpensive)")
      // Fires for Wi-Fi to cellular too, where the old socket is silently dead.
      PairedNetwork.changed()
      Task { @MainActor in
        guard let self else { return }
        let recovered = available && !self.networkAvailable
        self.networkAvailable = available
        // A resumable link moves itself; a new connection would discard its session.
        if recovered && self.foreground && self.source != nil && !self.linkResumes {
          self.reconnect()
        } else if available, self.foreground, self.computerUnreachable, self.rpc == nil,
          self.connectionState == "Offline · reconnecting"
        {
          // Tailscale just came on, or another Wi‑Fi joined: a new route may answer right away.
          self.reconnect()
        }
      }
    }
    network.start(queue: DispatchQueue(label: "sh.zuse.native.network"))
    if let support = FileManager.default.urls(
      for: .applicationSupportDirectory, in: .userDomainMask
    ).first {
      PairedNetwork.setRoutesDirectory(support.appendingPathComponent("paired-routes").path)
    }
    #if DEBUG
      if ProcessInfo.processInfo.arguments.contains("--rpc-fixture"),
        let address = ProcessInfo.processInfo.environment["ZUSE_IOS_FIXTURE_URL"],
        let url = URL(string: address), url.host == "127.0.0.1"
      {
        openRemote(RemoteConnection(address: address, token: ""))
      }
      // Real pairing links to computers on this machine, one per line.
      if ProcessInfo.processInfo.arguments.contains("--rpc-fixture"),
        let links = ProcessInfo.processInfo.environment["ZUSE_IOS_FIXTURE_LINKS"]
      {
        savedConnections = links.split(separator: "\n").enumerated().compactMap { index, link in
          guard let parsed = try? InvitationLink(String(link)), parsed.host == "127.0.0.1" else {
            return nil
          }
          return RemoteConnection(
            address: "ws://127.0.0.1:\(parsed.port)/api/paired-rpc/fixture", token: "",
            label: "Computer \(index + 1)", pairingLink: String(link))
        }
        if let first = savedConnections.first {
          requestedSessionID = ProcessInfo.processInfo.environment["ZUSE_IOS_FIXTURE_CHAT"]
          startConnection(.remote(first), sessionID: requestedSessionID)
        }
      }
      if ProcessInfo.processInfo.arguments.contains("--native-preview") {
        do { try loadPreview() } catch { self.error = error.localizedDescription }
        loadComputerPreview()
      }
    #endif
  }
  #if DEBUG
    private static let computerPreview = ProcessInfo.processInfo.arguments.first {
      $0.hasPrefix("--computer-preview=")
    }?.dropFirst("--computer-preview=".count)
    /// `--computer-preview=<lan|tailscale|lan-only|away>`: one paired computer and its routes.
    private func loadComputerPreview() {
      guard let name = Self.computerPreview else { return }
      var computer = RemoteConnection(
        address: "ws://192.168.1.5:27657/api/paired-rpc/preview", token: "",
        environmentID: "preview", label: "Studio Mac", pairingLink: "preview")
      computer.lastConnectedAt = Date(timeIntervalSinceNow: -300)
      let lan = ComputerRoute(kind: .lan, address: "192.168.1.5", answers: name == "lan")
      let tailnet = ComputerRoute(kind: .tailnet, address: "100.101.102.103")
      computer.routes = name == "lan-only" ? [lan.remembered] : [lan.remembered, tailnet]
      savedConnections = [computer]
      source = .remote(computer)
      connectedComputer = computer.displayName
      if name == "away" {
        connectionState = "Offline · reconnecting"
        computerUnreachable = true
        connectionIssue = true
        connectionProblem = computer.unreachableTip(tailscale: tailscaleOn)
        return
      }
      let kind: RouteKind = name == "tailscale" ? .tailnet : .lan
      linkRoute = PairedRouteStatus(
        state: "connected", kind: kind, label: kind.label, rttMs: kind == .lan ? 4 : 31,
        resumable: true, routes: name == "lan-only" ? [lan.remembered] : [lan, tailnet])
      connectionState = "Connected"
    }
  #endif
  var cloud: CloudClient {
    #if DEBUG
      if CloudPreview.enabled { return CloudPreview.client() }
    #endif
    let generation = account.generation
    // Personal workspace, as on desktop and the server's default: a token's org_id claim is
    // not a choice to work in that organization, and organization workspaces are opt-in.
    return CloudClient(baseURL: account.apiURL, organizationID: nil) {
      [account] in
      try await account.token(expectedGeneration: generation)
    }
  }
  func refreshCloud(reportErrors: Bool = true) async {
    #if DEBUG
      // Offline previews keep their injected cloud chats instead of reaching the network or
      // clearing on a signed-out account.
      if ProcessInfo.processInfo.arguments.contains("--native-preview"), !CloudPreview.enabled {
        return
      }
    #endif
    guard account.signedIn else {
      cloudChats = []
      pendingCloudActions = [:]
      cloudRequestsBusy = []
      cloudCatalogProblem = nil
      return
    }
    let request = UUID()
    catalogRequest = request
    let accountURL = account.apiURL
    let accountGeneration = account.generation
    let client = cloud
    var catalog: ArchiveStore?
    do {
      let store = try makeArchive(for: .cloud("__catalog"))
      catalog = store
      if hydratedCatalog != account.archiveIdentity {
        let cached = try await store.load("catalog").metadata
        guard account.generation == accountGeneration, catalogRequest == request else { return }
        if let cached {
          cloudChats = (try? cached["chats"].decode([CloudChat].self)) ?? []
          environments = (try? cached["environments"].decode([RemoteEnvironment].self)) ?? []
        }
        hydratedCatalog = account.archiveIdentity
      }
    } catch {
      if reportErrors {
        self.error = error.localizedDescription
      } else {
        cloudCatalogProblem = error.localizedDescription
      }
    }
    guard account.generation == accountGeneration, catalogRequest == request, !Task.isCancelled
    else { return }
    let chatsTask = Task { try await client.chats(scope: .all) }
    let computersTask = Task { try await client.environments() }
    let (chatsResult, computersResult) = await (chatsTask.result, computersTask.result)
    guard account.signedIn, account.generation == accountGeneration, account.apiURL == accountURL,
      catalogRequest == request
    else { return }
    switch chatsResult {
    case .success(let rows):
      cloudChats = rows
      cloudCatalogProblem = nil
    case .failure(let failure):
      account.recordAuthenticationFailure(failure)
      if reportErrors {
        error = failure.localizedDescription
      } else {
        cloudCatalogProblem = failure.localizedDescription
      }
    }
    switch computersResult {
    case .success(let rows): environments = rows
    case .failure(let failure):
      account.recordAuthenticationFailure(failure)
      if reportErrors {
        error = failure.localizedDescription
      } else {
        cloudCatalogProblem = failure.localizedDescription
      }
    }
    do {
      var pending: [String: CloudWorkspaceAction] = [:]
      for id in Set(cloudChats.map(\.workspaceId)) {
        if let key = cloudActionIntentKey(id), let intent = try CloudIntent.load(key: key),
          let value = intent.body["action"].string,
          let action = CloudWorkspaceAction(rawValue: value)
        {
          pending[id] = action
        }
      }
      pendingCloudActions = pending
    } catch {
      if reportErrors {
        self.error = error.localizedDescription
      } else {
        cloudCatalogProblem = error.localizedDescription
      }
    }
    if let catalog {
      do {
        let chats = try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(cloudChats))
        let computers = try JSONDecoder().decode(
          JSONValue.self, from: JSONEncoder().encode(environments))
        try await catalog.saveMetadata(
          .object(["chats": chats, "environments": computers]), sessionID: "catalog")
      } catch {
        if catalogRequest == request {
          if reportErrors {
            self.error = error.localizedDescription
          } else {
            cloudCatalogProblem = error.localizedDescription
          }
        }
      }
    }
  }

  private func cloudActionIntentKey(_ id: String) -> String? {
    account.archiveIdentity.map { CloudIntent.key(account: $0, operation: "lifecycle:" + id) }
  }
  @discardableResult func controlCloud(_ chat: CloudChat, action: CloudWorkspaceAction) async
    -> Bool
  {
    guard let key = cloudActionIntentKey(chat.workspaceId) else {
      error = "Sign in to manage cloud workspaces."
      return false
    }
    guard cloudRequestsBusy.insert(chat.workspaceId).inserted else { return false }
    let generation = account.generation
    defer { if account.generation == generation { cloudRequestsBusy.remove(chat.workspaceId) } }
    do {
      let body: JSONValue = .object([
        "workspaceId": .string(chat.workspaceId), "action": .string(action.rawValue),
      ])
      if let previous = try CloudIntent.load(key: key), previous.body != body {
        if let name = previous.body["action"].string,
          let previousAction = CloudWorkspaceAction(rawValue: name)
        {
          pendingCloudActions[chat.workspaceId] = previousAction
        }
        throw ClientError(
          "A previous cloud action is unconfirmed. Retry it before choosing another action.")
      }
      let intent = try CloudIntent.prepare(body, key: key)
      pendingCloudActions[chat.workspaceId] = action
      if action.stopsWork, case .cloud(let activeID) = source, activeID == chat.workspaceId {
        if composerEditable, let archive, let session = selectedSession {
          try await archive.saveDraft(draft, sessionID: session.id)
        }
        guard account.generation == generation else { return false }
        if case .cloud(let currentID) = source, currentID == chat.workspaceId {
          try Vault.write(nil, key: "last-workspace")
          disconnect()
        }
      }
      _ = try await cloud.control(
        workspaceID: chat.workspaceId, action: action, commandID: intent.id)
      guard account.generation == generation else { return false }
      try Vault.write(nil, key: key)
      pendingCloudActions.removeValue(forKey: chat.workspaceId)
      await refreshCloud()
      guard account.generation == generation else { return false }
      if action == .resume { openCloud(chat) }
      return true
    } catch {
      if account.generation == generation {
        account.recordAuthenticationFailure(error)
        if (error as? ClientError)?.requiresUserAction == true {
          do {
            try Vault.write(nil, key: key)
            pendingCloudActions.removeValue(forKey: chat.workspaceId)
          } catch {
            self.error = error.localizedDescription
            return false
          }
        }
        self.error = error.localizedDescription
      }
      return false
    }
  }
  func resumeCloud(_ chat: CloudChat) async { _ = await controlCloud(chat, action: .resume) }
  func openCloud(workspaceID: String, sessionID: String, provisional: SessionRow? = nil) {
    do {
      guard let key = cloudActionIntentKey(workspaceID) else {
        throw ClientError("Sign in to open cloud chats.")
      }
      guard try CloudIntent.load(key: key) == nil else {
        throw ClientError("Retry this workspace's pending cloud action before opening it.")
      }
      guard cloudChats.first(where: { $0.workspaceId == workspaceID })?.isArchived != true else {
        throw ClientError("Restore this workspace from Archived before opening it.")
      }
      ZuseTrace.log("cloud", "open \(workspaceID) session=\(sessionID)")
      requestedSessionID = sessionID
      cloudOpenIntent = workspaceID
      provisionalCloudSession = provisional
      startConnection(.cloud(workspaceID), sessionID: sessionID)
    } catch {
      ZuseTrace.log("cloud", "open \(workspaceID) refused: \(error)")
      self.error = error.localizedDescription
    }
  }
  func openCloud(_ chat: CloudChat) {
    openCloud(workspaceID: chat.workspaceId, sessionID: chat.sessionID)
    // The chat goes on screen at once with what the list knows and its cached messages; it
    // fills in as its cloud computer wakes and connects, instead of leaving you on the list.
    guard requestedSessionID == chat.sessionID, selectedSession == nil else { return }
    selectedSession = SessionRow(
      id: chat.sessionID, projectId: chat.projectId, title: chat.title, providerId: "",
      model: "", worktreeId: nil)
  }
  func openEnvironment(_ environment: RemoteEnvironment) {
    startConnection(.environment(environment.id), sessionID: nil)
  }
  private func deviceProof() throws -> DeviceProof {
    let key = try Vault.read("dpop-key") ?? DeviceProof.generateKey()
    try Vault.write(key, key: "dpop-key")
    return try DeviceProof(rawKey: key)
  }
  func openRemote(_ connection: RemoteConnection) {
    do { startConnection(.remote(try connection.validated()), sessionID: nil) } catch {
      self.error = error.localizedDescription
    }
  }
  func forgetComputer(_ connection: RemoteConnection) {
    do {
      // Clear restoration credentials before removing the visible catalog entry.
      if let data = try Vault.read("last-workspace") {
        let location = try? JSONDecoder().decode(WorkspaceLocation.self, from: data)
        if location == nil || (location?.kind == .computer && location?.id == connection.id) {
          try Vault.write(nil, key: "last-workspace")
        }
      }
      if let data = try Vault.read("remote") {
        let legacy = try? JSONDecoder().decode(RemoteConnection.self, from: data)
        if legacy == nil || legacy?.id == connection.id { try Vault.write(nil, key: "remote") }
      }
      let updated = savedConnections.filter { $0.id != connection.id }
      try Vault.write(JSONEncoder().encode(updated), key: "computers")
      savedConnections = updated
      if case .remote(let active) = source, active.id == connection.id { disconnect() }
      if let target = connection.ssh?.target {
        Task { await SSHSessionPool.shared.close(target) }
      }
    } catch { self.error = error.localizedDescription }
  }
  func renameComputer(_ connection: RemoteConnection, label: String) {
    do {
      var updated = connection
      updated.label = label.trimmingCharacters(in: .whitespacesAndNewlines)
      let profiles = savedConnections.map { $0.id == connection.id ? updated : $0 }
      try Vault.write(JSONEncoder().encode(profiles), key: "computers")
      savedConnections = profiles
    } catch { self.error = error.localizedDescription }
  }
  /// Opens an invitation. `ssh` records how the link was obtained; with `tunnel` set, a
  /// loopback invitation is reached through an SSH port forward.
  /// `allowLoopback` is for pairing the computer this app runs on.
  func pair(
    _ value: String, certificatePin: String? = nil, ssh: SSHAccess? = nil,
    allowLoopback: Bool = false
  ) async throws {
    let current = selection
    var value = value.trimmingCharacters(in: .whitespacesAndNewlines)
    // A pasted message can wrap the link in other text.
    if !PairingLink.isNativeInvitation(value), let found = InvitationLink.extract(from: value) {
      value = found
    }
    if PairingLink.isNativeInvitation(value) {
      guard certificatePin == nil else {
        throw ClientError("Native invitations use the server's trusted TLS certificate.")
      }
      let invitation = try InvitationLink(value)
      if invitation.isLoopback && ssh?.tunnel != true && !allowLoopback {
        throw ClientError(InvitationLink.loopbackOnlyMessage, code: "loopback-invitation")
      }
      let bridge = try NativePairing()
      let start = try bridge.request(["op": .string("start"), "link": .string(value)])
      defer { _ = try? bridge.request(["op": .string("close"), "handle": start["handle"]]) }
      guard let address = start["url"].string else { throw ClientError("Missing paired endpoint.") }
      let connection = RemoteConnection(
        address: address, token: "", label: ssh?.target.host ?? "Computer", pairingLink: value,
        ssh: ssh)
      openRemote(connection)
      return
    }
    let link = try PairingLink.parse(value)
    let deviceID: String
    if let data = try Vault.read("device-id"), let existing = String(data: data, encoding: .utf8) {
      deviceID = existing
    } else {
      deviceID = UUID().uuidString
      try Vault.write(Data(deviceID.utf8), key: "device-id")
    }
    let grant = try await PairingClient.redeem(
      link, deviceID: deviceID, label: NativePlatform.deviceName, certificatePin: certificatePin)
    guard current == selection, !Task.isCancelled else { throw CancellationError() }
    guard let token = grant["token"].string else { throw ClientError("Missing connection token.") }
    if let certificatePin, let returned = grant["transportCertificatePin"].string,
      returned != certificatePin
    {
      throw ClientError(
        "The computer identity changed during pairing. Generate a new code and try again.")
    }
    openRemote(
      RemoteConnection(
        address: link.webSocketURL.absoluteString, token: token,
        certificatePin: certificatePin,
        environmentID: grant["environmentId"].string))
  }
  func restoreRemote() {
    if let connection = savedConnections.first {
      openRemote(connection)
    } else {
      error = "No saved computer is available. Pair a computer first."
    }
  }
  private func rememberWorkspace(_ source: Source) throws {
    let location: WorkspaceLocation
    switch source {
    case .remote(let connection): location = WorkspaceLocation(kind: .computer, id: connection.id)
    case .cloud(let id):
      location = WorkspaceLocation(kind: .cloud, id: id, account: account.archiveIdentity)
    case .environment(let id):
      location = WorkspaceLocation(kind: .environment, id: id, account: account.archiveIdentity)
    }
    try Vault.write(JSONEncoder().encode(location), key: "last-workspace")
  }
  private func startConnection(
    _ source: Source, sessionID: String?, preserving: Bool = false, wakePausedCloud: Bool = true
  ) {
    let retainedSession = preserving ? selectedSession : nil
    let retainedTranscript = transcript
    let retainedDraft = draft
    // A reconnect to the same place keeps what is on screen until fresh data replaces it.
    let retainedCatalog =
      preserving ? (projects, sessions, archivedSessions, selectedProject) : nil
    persistDraft(immediate: true)
    if let session = selectedSession { drafts[session.id] = draft }
    // Opening a cloud chat from your computer keeps the computer's connection behind it.
    if case .cloud = source, case .remote(let computer) = self.source, let rpc,
      connectionState == "Connected"
    {
      dropParkedComputer()
      parked = ParkedComputer(
        connection: computer, client: rpc, projects: projects, sessions: sessions,
        archived: archivedSessions, archive: archive, name: connectedComputer)
      parkingComputer = true
      ZuseTrace.log("connect", "parked \(computer.displayName) behind the cloud chat")
    } else if case .environment = source {
      dropParkedComputer()
    } else if case .remote(let computer) = source, parked?.connection.id != computer.id {
      dropParkedComputer()
    }
    restartingConnection = preserving
    disconnect()
    restartingConnection = false
    if parkingComputer {
      parkingComputer = false
      startParkedLiveness()
    }
    if !preserving { computerUnreachable = false }
    self.source = source
    // Name the computer while it connects, before it describes itself.
    if case .remote(let connection) = source, connectedComputer == nil {
      connectedComputer = connection.displayName
    }
    if let retainedSession {
      selectedSession = retainedSession
      transcript = retainedTranscript
      draft = retainedDraft
    }
    if let retainedCatalog {
      (projects, sessions, archivedSessions, selectedProject) = retainedCatalog
    }
    if case .remote(let computer) = source, let parked, parked.connection.id == computer.id,
      let client = parked.client
    {
      adoptParkedComputer(parked, client: client, sessionID: sessionID)
      return
    }
    let current = selection
    let accountGeneration = account.generation
    let cloudClient = cloud
    loading = true
    connectionState = "Connecting…"
    linkRoute = nil
    connectionProblem = nil
    let attemptStart = ContinuousClock.now
    ZuseTrace.log("connect", "start \(Self.traceDescription(source)) session=\(sessionID ?? "-")")
    startConnectWatchdog(source: source, selection: current, generation: accountGeneration)
    connectionTask = Task {
      var pendingClient: RPCClient?
      do {
        guard current == selection, account.generation == accountGeneration, !Task.isCancelled
        else {
          return
        }
        let store = try makeArchive(for: source)
        archive = store
        if projects.isEmpty, sessions.isEmpty,
          let cached = try? await store.load(Self.catalogKey).metadata
        {
          guard current == selection, account.generation == accountGeneration, !Task.isCancelled
          else { return }
          projects = (try? cached["projects"].decode([ProjectRow].self)) ?? []
          sessions = (try? cached["sessions"].decode([SessionRow].self)) ?? []
          selectedProject = projects.first
          ZuseTrace.log("cache", "showing \(sessions.count) cached chats before connecting")
        }
        // Only a chat that was asked for (or was open before a reconnect) is restored; opening
        // the app or a computer lands on the chat list.
        let restoredID = sessionID
        if let sessionID = restoredID, !preserving {
          let cached = try await store.load(sessionID)
          guard current == selection, account.generation == accountGeneration, !Task.isCancelled
          else { return }
          if let metadata = cached.metadata, let session = try? metadata.decode(SessionRow.self) {
            selectedSession = session
            transcript = Transcript(cached: cached.messages)
            draft = cached.draft
            outbox = cached.pending
            attachments = cached.attachments ?? []
          }
        }
        // A freshly launched cloud chat: show the conversation immediately and let the computer
        // finish booting in the background, the way desktop drops straight into the thread. The
        // real session and transcript replace this once the runtime connects.
        var chatIsProvisional = false
        if case .cloud = source, let provisional = provisionalCloudSession,
          provisional.id == restoredID, selectedSession == nil, !preserving
        {
          chatIsProvisional = true
          selectedSession = provisional
          transcript = Transcript()
          draft = ""
          outbox = []
          attachments = []
          connectedComputer = "Cloud workspace"
        }
        provisionalCloudSession = nil
        guard current == selection, account.generation == accountGeneration, !Task.isCancelled
        else {
          return
        }
        let client: RPCClient
        switch source {
        case .cloud(let id):
          // Each runtime state the server reports while the cloud computer wakes restarts the
          // connect deadline: a slow wake is progress, only silence is a stall.
          client = try await cloudClient.connect(
            workspaceID: id, wakeIfPaused: wakePausedCloud,
            progress: { [weak self] _ in
              Task { @MainActor in
                guard let self, current == self.selection, self.rpc == nil,
                  self.connectionState == "Connecting…"
                else { return }
                self.startConnectWatchdog(
                  source: source, selection: current, generation: accountGeneration)
              }
            })
        case .environment(let id):
          client = try await cloudClient.connectEnvironment(
            id, proof: deviceProof(),
            canonicalAccount: environments.first { $0.id == id }?.canonicalAccount == true)
        case .remote(let connection):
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
          if let invitation = connection.pairingLink {
            var link = invitation
            if let ssh = connection.ssh, ssh.tunnel {
              // Re-establish the forward first; the paired link then treats it as one more route.
              let session = try await SSHSessionPool.shared.acquire(
                ssh.target, expectedHostKey: ssh.hostKey)
              guard current == selection, !Task.isCancelled else {
                await SSHSessionPool.shared.release(session)
                return
              }
              sshLease = session
              let parsed = try InvitationLink(invitation)
              let port = try await session.forward(toHost: parsed.host, port: parsed.port)
              guard current == selection, !Task.isCancelled else {
                await session.stopForwarding(port)
                return
              }
              sshForwardPort = port
              link = parsed.rewritingOrigin(port: port)
            }
            client = try RPCClient(
              pairingLink: link,
              // Every pairing with this computer shares the addresses that worked; over an SSH
              // tunnel the route is the tunnel, so nothing is remembered.
              place: connection.ssh?.tunnel == true ? nil : connection.environmentID,
              onRoute: { [weak self] status in
                Task { @MainActor in self?.linkRoute = status }
              })
          } else if let pin = connection.certificatePin, address.scheme == "wss" {
            client = try RPCClient(
              url: address, session: PinnedConnection.session(pin: pin), ownsSession: true)
          } else {
            client = try RPCClient(url: address)
          }
          pendingClient = client
          do { try await client.connect() } catch {
            await client.close()
            throw error
          }
          let native = await client.canonical
          let descriptor =
            native ? await client.engineInfo : try await client.call("connect.describe")
          let identity = descriptor[native ? "deviceId" : "environmentId"].string
          if let id = connection.environmentID {
            guard identity == id else {
              await client.close()
              throw ClientError(
                "The paired computer identity no longer matches.", code: "identity-changed")
            }
          }
          guard current == selection, account.generation == accountGeneration, !Task.isCancelled
          else {
            await client.close()
            return
          }
          connectedComputer =
            connection.label ?? descriptor["label"].string ?? connection.displayName
          if !ProcessInfo.processInfo.arguments.contains("--rpc-fixture") {
            var verified = connection
            verified.environmentID = identity ?? connection.environmentID
            verified.label = connection.label ?? descriptor["label"].string
            verified.lastConnectedAt = Date()
            let saved = savedConnections.first { $0.id == connection.id }
            verified.lastRoute = linkRoute?.kind ?? saved?.lastRoute ?? connection.lastRoute
            let live = connection.ssh?.tunnel == true ? [] : linkRoute?.routes ?? []
            verified.routes = live.isEmpty ? saved?.routes : live.map(\.remembered)
            let profiles = ConnectionProfiles.saving(verified, in: savedConnections)
            try Vault.write(JSONEncoder().encode(profiles), key: "computers")
            try Vault.write(nil, key: "remote")
            savedConnections = profiles
            self.source = .remote(verified)
            connectedComputer = verified.displayName
          }
        }
        pendingClient = client
        guard current == selection, account.generation == accountGeneration, !Task.isCancelled
        else {
          await client.close()
          return
        }
        rpc = client
        watchClose(of: client)
        ZuseTrace.log("connect", "socket up after \(ZuseTrace.ms(since: attemptStart))ms")
        healthySince = .now
        // The socket is up; the post-connect RPC calls carry their own timeouts, so the
        // connect watchdog has done its job.
        connectTimeoutTask?.cancel()
        connectTimeoutTask = nil
        // A cloud chat opened from your computer leaves its Zappers and pull requests there.
        if !(source.isCloud && parked != nil) {
          zappers.attach(client)
          pullRequests.attach(client)
        }
        if !ProcessInfo.processInfo.arguments.contains("--rpc-fixture") {
          try rememberWorkspace(self.source ?? source)
        }
        if case .environment(let id) = source {
          connectedComputer = environments.first { $0.id == id }?.label ?? "Computer"
        } else if case .cloud = source {
          connectedComputer = "Cloud workspace"
        }
        connectionState = "Synchronizing…"
        let native = await client.canonical
        if native {
          // The chat on screen comes first; the list loads beside it.
          if let open = selectedSession, open.id == restoredID, !chatIsProvisional {
            selectSession(open)
            await hydrationTask?.value
          }
          try await showLists(of: client)
        } else {
          let loaded = try await client.call("workspace.list").decode([ProjectRow].self)
          if current == selection { projects = loaded }
        }
        guard current == selection, account.generation == accountGeneration, !Task.isCancelled
        else {
          await client.close()
          return
        }
        if native {
          connectionState = "Connected"
          followLists(of: client)
        }
        ZuseTrace.log(
          "connect",
          "\(projects.count) projects, \(sessions.count) chats at \(ZuseTrace.ms(since: attemptStart))ms"
        )
        if let sessionID = restoredID {
          do {
            let session =
              try await native
              ? CanonicalWorkspace(client).session(id: sessionID)
              : client.call("session.get", ["sessionId": .string(sessionID)]).decode(
                SessionRow.self)
            guard session.id == sessionID else {
              throw ClientError(
                "The computer returned a different chat. Reconnect to reload its catalog.")
            }
            guard current == selection, account.generation == accountGeneration, !Task.isCancelled
            else {
              await client.close()
              return
            }
            selectedProject = projects.first { $0.id == session.projectId }
            await loadSessions()
            guard current == selection, account.generation == accountGeneration, !Task.isCancelled
            else { return }
            selectSession(session)
            ZuseTrace.log(
              "connect", "session opened at \(ZuseTrace.ms(since: attemptStart))ms")
          } catch let failure as ClientError where failure.code == "SessionNotFoundError" {
            guard current == selection, account.generation == accountGeneration else { return }
            try await store.saveMetadata(.null, sessionID: "__last-session")
            timelineTask?.cancel()
            hydrationTask?.cancel()
            sessionActivity.restart()
            selectedSession = nil
            transcript = Transcript()
            outbox = []
            attachments = []
            connectionProblem =
              "The previous chat is no longer on this computer. Choose another chat or create one."
            connectionState = "Connected"
            selectedProject = projects.first
            await loadSessions()
          }
        } else {
          connectionState = "Connected"
          if let project = projects.first {
            selectedProject = project
            await loadSessions()
          }
        }
      } catch {
        ZuseTrace.log(
          "connect",
          "failed at \(ZuseTrace.ms(since: attemptStart))ms cancelled=\(Task.isCancelled): \(error)"
        )
        if let pendingClient { await pendingClient.close() }
        guard current == selection, account.generation == accountGeneration, !Task.isCancelled
        else { return }
        account.recordAuthenticationFailure(error)
        connectionState = "Offline · reconnecting"
        connectionProblem = error.localizedDescription
        if (error as? ClientError)?.code == ClientError.computerUnreachable,
          case .remote(let connection) = source
        {
          computerUnreachable = true
          let saved = savedConnections.first { $0.id == connection.id } ?? connection
          connectionProblem = saved.unreachableTip(tailscale: tailscaleOn)
          connectionIssue = true
        }
        if let rpc { await rpc.close() }
        rpc = nil
        if let failure = error as? ClientError, failure.requiresUserAction {
          connectionState = "Connection needs attention"
        } else {
          scheduleRecovery()
        }
      }
      if current == selection, account.generation == accountGeneration {
        loading = false
        if let rpc, await !rpc.canonical {
          sessionCatalogTask = Task { await self.refreshSessionCatalog() }
        }
      }
    }
  }
  private func gitKey(_ session: SessionRow) -> String {
    selection.uuidString + ":" + account.generation.uuidString + ":" + (operationScope ?? "offline")
      + ":" + session.projectId + ":" + (session.worktreeId ?? "main")
  }
  func gitState(for session: SessionRow) -> JSONValue { gitStates[gitKey(session)] ?? .null }
  func requestGitState(_ session: SessionRow, refresh: Bool = false) {
    guard connectionState == "Connected", rpc != nil else { return }
    let key = gitKey(session)
    guard refresh || gitStates[key] == nil, gitQueued.insert(key).inserted else { return }
    gitQueue.append((key, session))
    guard gitWorker == nil else { return }
    gitWorker = Task {
      defer { gitWorker = nil }
      while !gitQueue.isEmpty && !Task.isCancelled {
        let (key, session) = gitQueue.removeFirst()
        defer { gitQueued.remove(key) }
        guard gitKey(session) == key, connectionState == "Connected", let rpc else { continue }
        // Only older computers answer this; the others were refusing it once per chat.
        if await rpc.canonical { continue }
        var payload: [String: JSONValue] = ["folderId": .string(session.projectId)]
        if let tree = session.worktreeId { payload["worktreeId"] = .string(tree) }
        let value = try? await rpc.call("git.prState", payload)
        guard gitKey(session) == key, !Task.isCancelled else { continue }
        if gitStates.count >= 256 { gitStates.removeAll() }
        gitStates[key] = value ?? gitStates[key] ?? .null
      }
    }
  }
  /// Shows the computer's projects and chats as it has them now.
  private func showLists(of client: RPCClient) async throws {
    let current = selection
    async let spaces = client.spaces.rows()
    let chats = try await client.chats.rows()
    let listed = CanonicalWorkspace.projects(try await spaces)
    guard current == selection, rpc === client, !Task.isCancelled else { return }
    let (active, archived) = CanonicalWorkspace.partition(chats)
    let known = Set(listed.map(\.id))
    let shown = active.filter { known.contains($0.projectId) }
    let put = archived.filter { known.contains($0.projectId) }
    catalogProblem = nil
    if let open = selectedSession,
      let row = chats.first(where: { $0["id"].string == open.id }).flatMap(
        CanonicalWorkspace.session), row != open, !row.title.isEmpty
    {
      selectedSession = row
    }
    if let project = selectedProject {
      let fresh = listed.first { $0.id == project.id }
      if fresh != project { selectedProject = fresh }
    }
    guard listed != projects || shown != sessions || put != archivedSessions else { return }
    if listed != projects { projects = listed }
    if shown != sessions { sessions = shown }
    if put != archivedSessions { archivedSessions = put }
    scheduleCatalogSave()
  }
  /// Keeps the list current for as long as this connection lasts: a chat started, renamed or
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
  func loadSessions() async {
    guard let rpc, let project = selectedProject else { return }
    if await rpc.canonical {
      await refreshSessionCatalog()
      return
    }
    let current = selection
    let result = await SessionCatalog.load([project.id]) { projectID in
      try await rpc.call("session.list", ["projectId": .string(projectID)]).decode(
        [SessionRow].self)
    }
    guard current == selection, selectedProject?.id == project.id, !Task.isCancelled else { return }
    guard result.failedProjectIDs.isEmpty else {
      catalogProblem = "This project's chats could not be loaded. Pull to refresh."
      return
    }
    sessions = sessions.filter { $0.projectId != project.id } + result.rows
    scheduleCatalogSave()
  }
  func refreshSessionCatalog() async {
    guard let rpc else { return }
    let current = selection
    if await rpc.canonical {
      do { try await showLists(of: rpc) } catch {
        guard current == selection, !Task.isCancelled else { return }
        catalogProblem = "Some project chats could not be loaded. Pull to refresh."
      }
      return
    }
    let result = await SessionCatalog.load(projects.map(\.id)) { projectID in
      try await rpc.call("session.list", ["projectId": .string(projectID)]).decode(
        [SessionRow].self)
    }
    guard current == selection, !Task.isCancelled else { return }
    let failed = Set(result.failedProjectIDs)
    sessions = result.rows + sessions.filter { failed.contains($0.projectId) }
    catalogProblem =
      failed.isEmpty ? nil : "Some project chats could not be loaded. Pull to refresh."
    if failed.isEmpty { scheduleCatalogSave() }
  }
  /// Brings an archived chat on the open computer back to the active list.
  @discardableResult func restoreChat(_ session: SessionRow) async -> Bool {
    #if DEBUG
      if ProcessInfo.processInfo.arguments.contains("--native-preview") {
        archivedSessions.removeAll { $0.id == session.id }
        sessions.append(session)
        return true
      }
    #endif
    guard let rpc, connectionState == "Connected", await rpc.canonical else {
      error = "Connect to \(connectedComputer ?? "this computer") to restore this chat."
      return false
    }
    guard restoringChats.insert(session.id).inserted else { return false }
    let current = selection
    defer { if current == selection { restoringChats.remove(session.id) } }
    do {
      try await CanonicalWorkspace(rpc).setArchived(chatID: session.id, archived: false)
      guard current == selection else { return false }
      archivedSessions.removeAll { $0.id == session.id }
      if !sessions.contains(where: { $0.id == session.id }) { sessions.append(session) }
      await refreshSessionCatalog()
      return current == selection
    } catch {
      if current == selection { self.error = error.localizedDescription }
      return false
    }
  }
  /// Archives a computer chat where it lives; it moves to Archived, ready to restore.
  @discardableResult func archiveChat(_ session: SessionRow) async -> Bool {
    #if DEBUG
      if ProcessInfo.processInfo.arguments.contains("--native-preview") {
        sessions.removeAll { $0.id == session.id }
        if !archivedSessions.contains(where: { $0.id == session.id }) {
          archivedSessions.append(session)
        }
        return true
      }
    #endif
    guard let rpc, connectionState == "Connected", await rpc.canonical else {
      error = "Connect to \(connectedComputer ?? "this computer") to archive this chat."
      return false
    }
    guard restoringChats.insert(session.id).inserted else { return false }
    let current = selection
    defer { if current == selection { restoringChats.remove(session.id) } }
    do {
      try await CanonicalWorkspace(rpc).setArchived(chatID: session.id, archived: true)
      guard current == selection else { return false }
      sessions.removeAll { $0.id == session.id }
      if !archivedSessions.contains(where: { $0.id == session.id }) {
        archivedSessions.append(session)
      }
      await refreshSessionCatalog()
      return current == selection
    } catch {
      if current == selection { self.error = error.localizedDescription }
      return false
    }
  }
  func selectSession(_ session: SessionRow) {
    #if DEBUG
      if ProcessInfo.processInfo.arguments.contains("--native-preview") {
        do { try loadPreview(selected: session) } catch { self.error = error.localizedDescription }
        return
      }
    #endif
    guard selectedSession?.id != session.id || !sessionReady else { return }
    persistDraft(immediate: true)
    if let old = selectedSession { drafts[old.id] = draft }
    timelineTask?.cancel()
    hydrationTask?.cancel()
    checkpointTask?.cancel()
    checkpointTask = nil
    heartbeatTask?.cancel()
    runtimeExpiryTask?.cancel()
    sessionActivity.restart()
    let generation = sessionGeneration
    let sameSession = selectedSession?.id == session.id
    selectedSession = session
    selectedProject = projects.first { $0.id == session.projectId } ?? selectedProject
    if !sameSession {
      transcript = Transcript()
      draft = drafts[session.id] ?? ""
      outbox = []
      attachments = []
    }
    holdTranscript(for: session.id)
    hydrationTask = Task {
      do {
        guard let archive else {
          throw ClientError("Reconnect to restore this chat's local storage.")
        }
        let record = try await archive.load(session.id)
        guard generation == sessionGeneration, !Task.isCancelled else { return }
        if !sameSession {
          // What this chat showed a moment ago is newer than what was last saved.
          if liveCanonical.isEmpty { transcript = Transcript(cached: record.messages) }
          draft = record.draft
        }
        outbox = record.pending
        attachments = record.attachments ?? []
        sessionActivity.restored(generation: generation)
        subscribe(session.id)
        let metadata = try JSONDecoder().decode(
          JSONValue.self, from: JSONEncoder().encode(session))
        do {
          try await archive.saveMetadata(metadata, sessionID: session.id)
          try await archive.saveMetadata(metadata, sessionID: "__last-session")
        } catch {
          // The chat is open; it just isn't remembered for the next launch.
          ZuseTrace.log("cache", "saving the open chat failed: \(error)")
        }
      } catch {
        guard generation == sessionGeneration, !Task.isCancelled else { return }
        sessionActivity.failedRestoration(error.localizedDescription, generation: generation)
      }
    }
  }
  /// Sets aside what was loaded of the last chat and picks up what is held of this one.
  private func holdTranscript(for sessionID: String) {
    loadingEarlier = false
    let key = (operationScope ?? "") + ":" + sessionID
    guard key != liveTranscriptKey else { return }
    if let liveTranscriptKey, !liveCanonical.isEmpty {
      heldTranscripts.removeAll { $0.key == liveTranscriptKey }
      heldTranscripts.append((liveTranscriptKey, liveCanonical))
      if heldTranscripts.count > 6 { heldTranscripts.removeFirst() }
    }
    liveTranscriptKey = key
    liveCanonical = heldTranscripts.last { $0.key == key }?.transcript ?? CanonicalTranscript()
    hasEarlierMessages = liveCanonical.hasEarlier
    if !liveCanonical.isEmpty {
      transcript.replaceCanonical(
        liveCanonical.messages(sessionID: sessionID), interactions: liveCanonical.interactions)
    }
  }
  private func forgetTranscripts() {
    heldTranscripts = []
    liveTranscriptKey = nil
    liveCanonical = CanonicalTranscript()
    hasEarlierMessages = false
    loadingEarlier = false
  }
  func retrySessionRestoration() {
    guard sessionRestorationError != nil, let session = selectedSession else { return }
    selectSession(session)
  }
  /// Rebuilds `transcript` from the live canonical state. Guarded so a trailing projection that
  /// fires after the chat changed is a no-op.
  private func projectLiveTranscript(sessionID: String, generation: UUID) {
    guard generation == sessionGeneration, selectedSession?.id == sessionID else { return }
    transcriptProjectionPending = false
    lastTranscriptProjection = .now
    if hasEarlierMessages != liveCanonical.hasEarlier {
      hasEarlierMessages = liveCanonical.hasEarlier
    }
    transcript.replaceCanonical(
      liveCanonical.messages(sessionID: sessionID), interactions: liveCanonical.interactions)
    checkpointTranscript()
  }
  /// Brings in the stretch of the open chat before what is loaded.
  func loadEarlierMessages() {
    guard hasEarlierMessages, !loadingEarlier, sessionReady, rpc != nil,
      let session = selectedSession
    else { return }
    loadingEarlier = true
    subscribe(session.id, earlier: true)
  }
  /// Streams the open chat: its latest messages first, or with `earlier`, more of it. A failure
  /// of the stream alone is retried here; only the connection itself ending reconnects.
  private func subscribe(_ sessionID: String, earlier: Bool = false) {
    guard let rpc else { return }
    let generation = sessionGeneration
    timelineTask?.cancel()
    openingTranscript = transcript.messages.isEmpty
    timelineTask = Task {
      var retries = RetryBackoff(maximum: 8)
      var earlier = earlier
      if await rpc.canonical {
        if !earlier { startCanonicalRuntime(sessionID: sessionID, generation: generation) }
        while !Task.isCancelled, generation == sessionGeneration, await rpc.isOpen {
          do {
            try await streamTranscript(
              sessionID, earlier: earlier, via: rpc, generation: generation)
          } catch {
            guard !Task.isCancelled, generation == sessionGeneration else { return }
            ZuseTrace.log("transcript", "stream failed, opening it again: \(error)")
            // On a working connection, whatever is held may be what no longer fits.
            if await rpc.isOpen { liveCanonical = CanonicalTranscript() }
          }
          guard !Task.isCancelled, generation == sessionGeneration else { return }
          earlier = false
          loadingEarlier = false
          try? await Task.sleep(for: .seconds(max(0.5, retries.nextDelay())))
        }
        return
      }
      do {
        let stream = try await rpc.stream(
          "session.events", ["sessionId": .string(sessionID), "includeRuntime": .bool(true)])
        for try await frame in stream {
          try Task.checkCancellation()
          guard generation == sessionGeneration, selectedSession?.id == sessionID else { return }
          try transcript.apply(frame, sessionID: sessionID)
          checkpointTranscript()
          if frame["kind"].string == "synchronized" {
            connectionState = "Connected"
            startHeartbeat(sessionID: sessionID, generation: generation)
            Task { await flushOutbox() }
          }
        }
        if !Task.isCancelled {
          throw ClientError("The transcript connection ended. Reconnect to continue.")
        }
      } catch {
        guard !Task.isCancelled, generation == sessionGeneration, selectedSession?.id == sessionID
        else { return }
        connectionState = "Offline · reconnecting"
        connectionProblem = error.localizedDescription
        scheduleRecovery()
      }
    }
  }
  private func streamTranscript(
    _ sessionID: String, earlier: Bool, via rpc: RPCClient, generation: UUID
  ) async throws {
    transcriptCoalesceTask?.cancel()
    transcriptCoalesceTask = nil
    transcriptProjectionPending = false
    // Let the first update project immediately so content appears without delay.
    lastTranscriptProjection = ContinuousClock.now - transcriptCoalesceInterval
    var resume: JSONValue?
    if let held = liveCanonical.resumableEntries { resume = await TranscriptResume.hint(for: held) }
    try Task.checkCancellation()
    guard generation == sessionGeneration else { return }
    let started = ContinuousClock.now
    var opening = true
    let stream = try await rpc.stream(
      "WatchDocMessages", liveCanonical.watch(sessionID, earlier: earlier, resume: resume))
    for try await update in stream {
      try Task.checkCancellation()
      guard generation == sessionGeneration, selectedSession?.id == sessionID else { return }
      try liveCanonical.apply(update)
      let justOpened = opening
      if opening {
        opening = false
        openingTranscript = false
        loadingEarlier = false
        ZuseTrace.log(
          "transcript",
          "\(earlier ? "earlier messages" : "opened") in \(ZuseTrace.ms(since: started))ms"
            + " resumed=\(update["historyResumed"].bool) more=\(liveCanonical.hasEarlier)")
      }
      if !update["historyPending"].bool {
        if connectionState != "Connected" { connectionState = "Connected" }
        if justOpened || !outbox.isEmpty { Task { await flushOutbox() } }
      }
      let now = ContinuousClock.now
      if now - lastTranscriptProjection >= transcriptCoalesceInterval {
        transcriptCoalesceTask?.cancel()
        transcriptCoalesceTask = nil
        projectLiveTranscript(sessionID: sessionID, generation: generation)
      } else {
        // Within the throttle window: remember there is newer state and schedule a single
        // trailing projection so the final tokens of a turn are never dropped.
        transcriptProjectionPending = true
        if transcriptCoalesceTask == nil {
          let delay = transcriptCoalesceInterval - (now - lastTranscriptProjection)
          transcriptCoalesceTask = Task { [weak self] in
            try? await Task.sleep(for: delay)
            guard let self else { return }
            self.transcriptCoalesceTask = nil
            if self.transcriptProjectionPending {
              self.projectLiveTranscript(sessionID: sessionID, generation: generation)
            }
          }
        }
      }
    }
  }
  /// Automatic recovery: a fresh attempt unless one is already coming up. Several triggers
  /// (foreground, network change, backoff, a failed probe) can fire together; restarting on each
  /// cancelled the attempt that was about to succeed.
  func reconnect() {
    if ["Connecting…", "Synchronizing…"].contains(connectionState) {
      ZuseTrace.log("connect", "reconnect skipped: an attempt is already in flight")
      return
    }
    retry()
  }
  /// The user asked to try again: always a fresh attempt.
  func retry() {
    guard let source else { return }
    #if DEBUG
      if Self.computerPreview != nil { return }
    #endif
    guard !enqueueing else {
      scheduleRecovery()
      return
    }
    let sessionID = selectedSession?.id ?? requestedSessionID
    if let session = selectedSession { drafts[session.id] = draft }
    // A cloud chat you asked to open keeps waking across retries; a reconnect of one you were
    // already in never wakes a computer that went to sleep.
    var wakes = false
    if case .cloud(let id) = source { wakes = cloudOpenIntent == id }
    startConnection(source, sessionID: sessionID, preserving: true, wakePausedCloud: wakes)
  }
  func loadOlder() async {
    guard !paging, let before = transcript.olderSequence, let session = selectedSession, let rpc
    else { return }
    guard let lease = sessionActivity.begin(.page) else { return }
    let generation = lease.generation
    defer { sessionActivity.end(lease) }
    do {
      let page = try await rpc.call(
        "session.messages.page",
        [
          "sessionId": .string(session.id), "beforeSequence": .number(Double(before)),
          "limit": .number(100),
        ])
      guard generation == sessionGeneration else { return }
      try transcript.prependPage(page)
      checkpointTranscript()
    } catch { if generation == sessionGeneration { self.error = error.localizedDescription } }
  }
  var canSend: Bool {
    sessionReady && selectedSession != nil && archive != nil && !sending && !enqueueing
      && !uploading && !importingAttachment
  }
  var selectedModelOptions: [String: String] {
    get {
      sessionModelOptions[(operationScope ?? "preview") + ":" + (selectedSession?.id ?? "")] ?? [:]
    }
    set {
      sessionModelOptions[(operationScope ?? "preview") + ":" + (selectedSession?.id ?? "")] =
        newValue
    }
  }
  private var sessionModelOptions: [String: [String: String]] = [:]
  func send() async {
    guard canSend, let session = selectedSession, let archive else { return }
    draftTask?.cancel()
    let originalDraft = draft
    let submittedAttachments = attachments
    let text = originalDraft.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !text.isEmpty || !attachments.isEmpty else { return }
    guard let lease = sessionActivity.begin(.enqueue) else { return }
    let generation = lease.generation
    defer { sessionActivity.end(lease) }
    do {
      let input: JSONValue? =
        submittedAttachments.isEmpty
        ? nil
        : .object([
          "text": .string(text), "attachments": .array(submittedAttachments),
          "fileRefs": .array([]),
          "skillRefs": .array([]), "annotations": .array([]),
        ])
      let pending = PendingMessage(
        sessionID: session.id, text: text, input: input, modelOptions: selectedModelOptions)
      try await archive.enqueue(pending)
      guard generation == sessionGeneration else { return }
      if draft == originalDraft { draft = "" }
      attachments.removeAll { submittedAttachments.contains($0) }
      let remainingDraft = draft
      let remainingAttachments = attachments
      try await archive.saveComposer(
        remainingDraft, attachments: remainingAttachments, sessionID: session.id)
      let pendingMessages = try await archive.load(session.id).pending
      guard generation == sessionGeneration else { return }
      outbox = pendingMessages
      sessionActivity.end(lease)
      await flushOutbox()
    } catch { self.error = error.localizedDescription }
  }
  func respondToUI(_ message: ChatMessage, text: String) async throws {
    guard sessionReady, let archive, selectedSession?.id == message.sessionId else {
      throw ClientError("Open this chat to respond.")
    }
    let generation = sessionGeneration
    try await archive.enqueue(
      PendingMessage(sessionID: message.sessionId, text: text), responseTo: message.id)
    guard generation == sessionGeneration else { return }
    let pendingMessages = try await archive.load(message.sessionId).pending
    guard generation == sessionGeneration else { return }
    outbox = pendingMessages
    await flushOutbox()
  }
  func flushOutbox(retryID: String? = nil) async {
    guard !sending, connectionState == "Connected", let session = selectedSession, let rpc,
      let archive
    else { return }
    guard let lease = sessionActivity.begin(.send) else { return }
    let generation = lease.generation
    defer { sessionActivity.end(lease) }
    do {
      let queued = try await archive.load(session.id).pending
      for message in queued {
        guard generation == sessionGeneration, connectionState == "Connected" else { return }
        guard message.delivery == .queued || message.id == retryID else { continue }
        guard let attempt = try await archive.markAttempted(message.id, sessionID: session.id)
        else {
          continue
        }
        if await rpc.canonical {
          let workspace = CanonicalWorkspace(rpc)
          try await deliver(
            try await workspace.runCommand(attempt), chatID: session.id,
            commandID: "send-" + attempt.messageID, via: workspace)
        } else {
          _ = try await rpc.call("messages.send", attempt.payload)
        }
        try await archive.remove(message.id, sessionID: session.id)
      }
    } catch {
      if generation == sessionGeneration { self.error = error.localizedDescription }
    }
    if generation == sessionGeneration {
      let pendingMessages = try? await archive.load(session.id).pending
      if generation == sessionGeneration, let pendingMessages { outbox = pendingMessages }
    }
  }
  func removePending(_ message: PendingMessage) async {
    guard let archive, !sending else { return }
    let generation = sessionGeneration
    do {
      try await archive.remove(message.id, sessionID: message.sessionID)
      let pending = try await archive.load(message.sessionID).pending
      if generation == sessionGeneration { outbox = pending }
    } catch { self.error = error.localizedDescription }
  }
  func stop() async {
    guard let session = selectedSession, let rpc else { return }
    if await rpc.canonical {
      do {
        try await deliver(
          CanonicalWorkspace.interruptCommand, chatID: session.id,
          commandID: UUID().uuidString, via: CanonicalWorkspace(rpc))
      } catch {
        self.error = error.localizedDescription
      }
      return
    }
    guard let turn = transcript.activeTurnID else { return }
    do {
      _ = try await rpc.call(
        "messages.interrupt",
        [
          "sessionId": .string(session.id), "commandId": .string(UUID().uuidString),
          "expectedTurnId": .string(turn),
        ])
    } catch { self.error = error.localizedDescription }
  }
  var operationScope: String? {
    switch source {
    case .remote(let connection): return connection.id
    case .environment(let id): return "environment:" + id
    case .cloud(let id): return (account.archiveIdentity ?? "") + ":cloud:" + id
    case nil: return nil
    }
  }
  func createChat(_ creation: ChatCreation) async throws {
    guard let rpc, connectionState == "Connected" else {
      throw ClientError("Reconnect to a computer before creating a chat.")
    }
    let generation = selection
    let session: SessionRow
    if await rpc.canonical {
      session = try await CanonicalWorkspace(rpc).create(creation)
      if let prompt = creation.initialPrompt, !prompt.isEmpty, let archive {
        let key = "initial:" + creation.operationID
        let record = try await archive.load(session.id)
        if record.responses?[key] == nil {
          try await archive.enqueue(
            PendingMessage(sessionID: session.id, text: prompt), responseTo: key)
        }
      }
    } else {
      let response = try await rpc.call("chat.create", creation.payload)
      session = try response["initialSession"].decode(SessionRow.self)
    }
    guard generation == selection, !Task.isCancelled else { throw CancellationError() }
    selectedProject = projects.first { $0.id == session.projectId }
    await loadSessions()
    guard generation == selection, !Task.isCancelled else { throw CancellationError() }
    selectSession(session)
  }
  /// Starts a new thread parented to a chat and returns its row, like desktop's "+ New tab".
  func createSideThread(parent chatID: String) async throws -> SessionRow {
    guard let rpc, connectionState == "Connected", await rpc.canonical else {
      throw ClientError("Reconnect to a computer before starting a thread.")
    }
    return try await CanonicalWorkspace(rpc).createSideThread(parentChatID: chatID)
  }
  func setModel(_ model: String) async {
    guard sessionReady, let session = selectedSession, let rpc, connectionState == "Connected",
      transcript.activeTurnID == nil
    else { return }
    let generation = sessionGeneration
    do {
      if await rpc.canonical {
        let updated = try await CanonicalWorkspace(rpc).setModel(chatID: session.id, model: model)
        guard generation == sessionGeneration else { return }
        selectedSession = updated
        sessions = sessions.map { $0.id == updated.id ? updated : $0 }
        return
      }

      _ = try await rpc.call(
        "session.setModel", ["sessionId": .string(session.id), "model": .string(model)])
      let updated = try await rpc.call("session.get", ["sessionId": .string(session.id)]).decode(
        SessionRow.self)
      guard generation == sessionGeneration else { return }
      selectedSession = updated
      sessions = sessions.map { $0.id == updated.id ? updated : $0 }
    } catch { if generation == sessionGeneration { self.error = error.localizedDescription } }
  }
  /// The current access level of a chat, or nil when the engine doesn't support per-chat access.
  func currentAccess(for session: SessionRow) async -> String? {
    guard let rpc, await rpc.canonical else { return nil }
    do {
      let config = try await CanonicalWorkspace(rpc).chatConfig(chatID: session.id)
      return AccessLevel.sandbox(config["sandbox"].string ?? AccessLevel.ask)
    } catch { return nil }
  }
  /// Changes a chat's access level; the next message runs under it.
  func setAccess(_ level: String, for session: SessionRow) async {
    guard let rpc, await rpc.canonical, connectionState == "Connected" else { return }
    do {
      try await CanonicalWorkspace(rpc).setAccess(chatID: session.id, level: level)
    } catch { self.error = error.localizedDescription }
  }
  func addProject(path: String) async throws {
    guard let rpc else { throw ClientError("Connect to a computer first.") }
    let generation = selection
    let project: ProjectRow
    if await rpc.canonical {
      project = try await CanonicalWorkspace(rpc).addProject(path: path)
    } else {
      project = try await rpc.call("workspace.add", ["path": .string(path)]).decode(ProjectRow.self)
    }
    guard generation == selection else { throw CancellationError() }
    projects.removeAll { $0.id == project.id }
    projects.append(project)
    selectedProject = project
    await loadSessions()
  }
  func attach(_ data: Data, name: String, mimeType: String) async {
    guard composerEditable, !uploading, let rpc, let session = selectedSession,
      connectionState == "Connected"
    else {
      return
    }
    guard let lease = sessionActivity.begin(.upload) else { return }
    let generation = lease.generation
    defer { sessionActivity.end(lease) }
    do {
      let ref = try await Attachments.upload(
        data, name: name, mimeType: mimeType, sessionID: session.id, rpc: rpc)
      guard generation == sessionGeneration else { return }
      attachments.append(ref)
      try await archive?.saveAttachments(attachments, sessionID: session.id)
    } catch { if generation == sessionGeneration { self.error = error.localizedDescription } }
  }
  func removeAttachment(_ id: String) {
    guard composerEditable else { return }
    attachments.removeAll { $0["id"].string == id }
    guard let archive, let session = selectedSession else { return }
    let refs = attachments
    Task {
      do { try await archive.saveAttachments(refs, sessionID: session.id) } catch {
        self.error = error.localizedDescription
      }
    }
  }
  func savedInteractionResponse(method: String, itemID: String) async throws -> InteractionResponse?
  {
    guard let archive, let session = selectedSession else { return nil }
    let generation = sessionGeneration
    let response = try await archive.interactionResponse(
      method: method, itemID: itemID, sessionID: session.id)
    guard generation == sessionGeneration else { throw CancellationError() }
    return response
  }
  private func respondToInteraction(method: String, itemID: String, fields: [String: JSONValue])
    async throws
  {
    guard let session = selectedSession, let rpc, let archive, connectionState == "Connected" else {
      throw ClientError("Reconnect before responding to the agent.")
    }
    let identity = session.id + ":" + InteractionResponse.key(method: method, itemID: itemID)
    guard respondingInteractions.insert(identity).inserted else {
      throw ClientError("This response is already being submitted.")
    }
    defer { respondingInteractions.remove(identity) }
    let generation = sessionGeneration
    let response = try await archive.prepareInteractionResponse(
      method: method, itemID: itemID, sessionID: session.id, fields: fields)
    guard generation == sessionGeneration, connectionState == "Connected" else {
      throw CancellationError()
    }
    if !response.confirmed {
      _ = try await rpc.call(response.method, response.payload)
      try await archive.confirmInteractionResponse(response)
    }
  }
  func retryInteractionResponse(_ response: InteractionResponse) async throws {
    guard selectedSession?.id == response.sessionID else { throw CancellationError() }
    try await respondToInteraction(
      method: response.method, itemID: response.itemID, fields: response.fields)
  }
  func answerQuestion(_ itemID: String, answers: [JSONValue]) async throws {
    if let rpc, await rpc.canonical, let session = selectedSession {
      guard let question = transcript.interactions.first(where: { $0["id"].string == itemID })
      else { throw ClientError("This question is no longer pending.") }
      try await deliver(
        try CanonicalWorkspace.answerCommand(
          requestID: itemID, questions: question["questions"].array, answers: answers),
        chatID: session.id, commandID: UUID().uuidString, via: CanonicalWorkspace(rpc))
      return
    }
    try await respondToInteraction(
      method: "session.answerQuestion", itemID: itemID, fields: ["answers": .array(answers)])
  }
  func cancelQuestion(_ itemID: String) async throws {
    guard let session = selectedSession, let rpc, connectionState == "Connected" else {
      throw ClientError("Reconnect before cancelling this question.")
    }
    _ = try await rpc.call(
      "session.cancelQuestion", ["sessionId": .string(session.id), "itemId": .string(itemID)])
  }
  func respondToPlan(_ itemID: String, outcome: String, feedback: String) async throws {
    var fields: [String: JSONValue] = ["outcome": .string(outcome)]
    if !feedback.isEmpty { fields["feedback"] = .string(feedback) }
    try await respondToInteraction(method: "session.plan.respond", itemID: itemID, fields: fields)
  }
  func decidePermission(_ id: String, allow: Bool) async {
    guard let rpc else { return }
    do {
      _ = try await rpc.call(
        "permission.decide",
        [
          "requestId": .string(id),
          "decision": .object(["_tag": .string(allow ? "AllowOnce" : "Deny")]),
        ])
    } catch { self.error = error.localizedDescription }
  }
  func disconnect(clearSaved: Bool = false) {
    if clearSaved { dropParkedComputer() }
    if clearSaved {
      do { try Vault.write(nil, key: "last-workspace") } catch {
        self.error = error.localizedDescription
      }
    }
    selection = UUID()
    sessionActivity.restart()
    recoveryTask?.cancel()
    heartbeatTask?.cancel()
    runtimeExpiryTask?.cancel()
    hydrationTask?.cancel()
    checkpointTask?.cancel()
    checkpointTask = nil
    connectionTask?.cancel()
    connectTimeoutTask?.cancel()
    connectTimeoutTask = nil
    sessionCatalogTask?.cancel()
    listsTask?.cancel()
    openingTranscript = false
    loadingEarlier = false
    catalogProblem = nil
    timelineTask?.cancel()
    transcriptCoalesceTask?.cancel()
    transcriptCoalesceTask = nil
    transcriptProjectionPending = false
    if connectionState == "Connected" { recordActiveComputer() }
    if let rpc, !parkingComputer { Task { await rpc.close() } }
    rpc = nil
    if !parkingComputer {
      zappers.detach()
      pullRequests.detach()
    }
    if let lease = sshLease {
      let port = sshForwardPort
      Task {
        if let port { await lease.stopForwarding(port) }
        await SSHSessionPool.shared.release(lease)
      }
    }
    sshLease = nil
    sshForwardPort = nil
    source = nil
    connectedComputer = nil
    if let archive, !parkingComputer { Task { await archive.releaseMemory() } }
    archive = nil
    attachments = []
    outbox = []
    projects = []
    sessions = []
    archivedSessions = []
    restoringChats = []
    selectedSession = nil
    selectedProject = nil
    transcript = Transcript()
    connectionState = "Not connected"
    loading = false
  }
  func signIn() async throws {
    let previous = account.archiveIdentity
    if composerEditable, let archive, let session = selectedSession {
      try await archive.saveDraft(draft, sessionID: session.id)
    }
    try await account.signIn()
    if previous != account.archiveIdentity {
      disconnect()
      forgetTranscripts()
      archives = [:]
      cloudChats = []
      pendingCloudActions = [:]
      cloudRequestsBusy = []
      cloudCatalogProblem = nil
      environments = []
      sessions = []
      projects = []
      hydratedCatalog = nil
      drafts = [:]
      draft = ""
    }
    await refreshCloud()
    if source != nil { retry() } else { restoreWorkspace() }
  }
  func signOut() async {
    clearingAccount = true
    catalogRequest = UUID()
    hydratedCatalog = nil
    defer { clearingAccount = false }
    let accountDirectory = account.archiveIdentity.map {
      archiveRoot.appendingPathComponent(ArchiveStore.storageID($0))
    }
    let retiredArchives = Array(archives.values)
    archives = [:]
    draftTask?.cancel()
    checkpointTask?.cancel()
    disconnect()
    forgetTranscripts()
    cloudChats = []
    pendingCloudActions = [:]
    cloudRequestsBusy = []
    cloudCatalogProblem = nil
    environments = []
    drafts = [:]
    draft = ""
    outbox = []
    do {
      try account.signOut()
      for store in retiredArchives { try await store.erase() }
      if let accountDirectory, FileManager.default.fileExists(atPath: accountDirectory.path) {
        try FileManager.default.removeItem(at: accountDirectory)
      }
    } catch { self.error = error.localizedDescription }
  }
  private var archiveRoot: URL {
    FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
      .appendingPathComponent("NativeArchives")
  }
  private func makeArchive(for source: Source) throws -> ArchiveStore {
    #if DEBUG
      if ProcessInfo.processInfo.arguments.contains("--rpc-fixture") {
        let scope = "fixture" + (operationScope ?? "")
        if let existing = archives[scope] { return existing }
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(
          "ZuseNativeFixture-" + UUID().uuidString)
        let key = SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }
        let store = try ArchiveStore(directory: directory, key: key)
        archives[scope] = store
        return store
      }
    #endif
    let identity: String
    switch source {
    case .cloud(let workspaceID):
      guard let accountID = account.archiveIdentity else {
        throw ClientError("Sign in again to open this account's offline storage.")
      }
      identity = "cloud|\(accountID)|\(workspaceID)"
    case .environment(let id):
      guard let accountID = account.archiveIdentity else {
        throw ClientError("Sign in to access this computer.")
      }
      identity = "environment|\(accountID)|\(id)"
    case .remote(let remote): identity = "remote|\(remote.address)"
    }
    let scope = ArchiveStore.storageID(identity)
    if let existing = archives[scope] { return existing }
    let keyName = "archive-key-" + scope
    let key: Data
    if let stored = try Vault.read(keyName) {
      key = stored
    } else {
      key = SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }
      try Vault.write(key, key: keyName)
    }
    let owner: String
    switch source {
    case .remote: owner = "remote"
    case .cloud, .environment: owner = ArchiveStore.storageID(account.archiveIdentity ?? "")
    }
    let directory = archiveRoot.appendingPathComponent(owner).appendingPathComponent(scope)
    let store = try ArchiveStore(directory: directory, key: key)
    archives[scope] = store
    return store
  }
  func persistDraft(immediate: Bool = false) {
    draftTask?.cancel()
    guard composerEditable, let session = selectedSession, let archive else { return }
    let value = draft
    draftTask = Task {
      if !immediate { try? await Task.sleep(for: .milliseconds(250)) }
      guard !Task.isCancelled else { return }
      do { try await archive.saveDraft(value, sessionID: session.id) } catch {
        self.error = error.localizedDescription
      }
    }
  }
  private func checkpointTranscript() {
    checkpointRevision = UUID()
    guard checkpointTask == nil, let session = selectedSession, let archive else { return }
    let generation = sessionGeneration
    checkpointTask = Task {
      defer { if generation == sessionGeneration { checkpointTask = nil } }
      do {
        while !Task.isCancelled, generation == sessionGeneration {
          try await Task.sleep(for: .milliseconds(500))
          guard generation == sessionGeneration else { return }
          let revision = checkpointRevision
          let messages = transcript.messages
          try await archive.saveMessages(messages, sessionID: session.id)
          let pendingMessages = try await archive.load(session.id).pending
          guard generation == sessionGeneration else { return }
          outbox = pendingMessages
          if checkpointRevision == revision { return }
        }
      } catch is CancellationError {} catch {
        if generation == sessionGeneration { self.error = error.localizedDescription }
      }
    }
  }
  /// Starts the bounded deadline for a fresh connect. If the socket has not come up by then the
  /// attempt is torn down and resolved to a retryable state, then retried with backoff — a stuck
  /// route or an asleep computer can no longer leave the UI on "Connecting…" forever.
  private static func traceDescription(_ source: Source) -> String {
    switch source {
    case .remote(let connection):
      return "computer \(ZuseTrace.redact(connection.address))"
        + " link=\(connection.pairingLink.map(ZuseTrace.redact) ?? "none")"
        + " lastRoute=\(connection.lastRoute?.rawValue ?? "none") ssh=\(connection.ssh != nil)"
    case .cloud(let id): return "cloud \(id)"
    case .environment(let id): return "environment \(id)"
    }
  }
  private func startConnectWatchdog(source: Source, selection: UUID, generation: UUID) {
    connectTimeoutTask?.cancel()
    let isCloud: Bool
    if case .cloud = source { isCloud = true } else { isCloud = false }
    let deadline = ConnectionAttempt.timeout(cloud: isCloud)
    ZuseTrace.log("watchdog", "armed \(deadline)")
    connectTimeoutTask = Task { [weak self] in
      try? await Task.sleep(for: deadline)
      guard !Task.isCancelled else { return }
      await self?.connectAttemptTimedOut(selection: selection, generation: generation)
    }
  }
  private func connectAttemptTimedOut(selection: UUID, generation: UUID) {
    // Only act on the attempt that is still in flight and still has no socket.
    guard self.selection == selection, account.generation == generation, rpc == nil,
      connectionState == "Connecting…"
    else { return }
    ZuseTrace.log("watchdog", "fired: attempt still connecting, cancelling it")
    connectTimeoutTask = nil
    // Tear the in-flight attempt down; its catch is skipped because it is cancelled, so this
    // path owns resolving the state and scheduling the retry.
    connectionTask?.cancel()
    loading = false
    connectionProblem =
      connectionProblem
      ?? "\(connectedComputer ?? "Your computer") didn’t answer in time. Reconnecting…"
    connectionState = ConnectionAttempt.retryableState
    scheduleRecovery()
  }
  /// Sends one session command. A cloud chat whose runtime only takes server-admitted commands
  /// gets it through the cloud API instead; the first refusal switches that workspace over.
  private func deliver(
    _ command: JSONValue, chatID: String, commandID: String, via workspace: CanonicalWorkspace
  ) async throws {
    if case .cloud(let workspaceID) = source, admittedWorkspaces.contains(workspaceID) {
      try await admit(command, chatID: chatID, commandID: commandID, workspaceID: workspaceID)
      return
    }
    do {
      try await workspace.queue(chatID: chatID, command: command)
    } catch  where CloudTaskCommands.requiresAdmission(error) {
      guard case .cloud(let workspaceID) = source else { throw error }
      ZuseTrace.log(
        "cloud", "\(workspaceID) takes server-admitted commands; sending through the API")
      admittedWorkspaces.insert(workspaceID)
      try await admit(command, chatID: chatID, commandID: commandID, workspaceID: workspaceID)
    }
  }
  private func admit(
    _ command: JSONValue, chatID: String, commandID: String, workspaceID: String
  ) async throws {
    let started = ContinuousClock.now
    try await cloud.submitTaskCommand(
      workspaceID: workspaceID,
      request: CloudTaskCommands.request(commandID: commandID, sessionID: chatID, command: command))
    ZuseTrace.log(
      "cloud",
      "command \(command["kind"].string ?? "?") admitted in \(ZuseTrace.ms(since: started))ms")
  }
  /// Back on your computer after a cloud chat: its connection never closed, so it is used as is
  /// and checked behind the scenes; only a dead one is replaced.
  private func adoptParkedComputer(
    _ computer: ParkedComputer, client: RPCClient, sessionID: String?
  ) {
    parked = nil
    parkedLivenessTask?.cancel()
    parkedLivenessTask = nil
    rpc = client
    archive = computer.archive
    connectedComputer = computer.name ?? computer.connection.displayName
    projects = computer.projects
    sessions = computer.sessions
    archivedSessions = computer.archived
    selectedProject = projects.first
    zappers.attach(client)
    pullRequests.attach(client)
    loading = false
    healthySince = .now
    connectionState = "Connected"
    let name = connectedComputer ?? "computer"
    ZuseTrace.log("connect", "back on \(name): reused its open connection")
    let current = selection
    resumeProbeTask?.cancel()
    resumeProbeTask = Task {
      let alive = await Self.answers(client, within: .seconds(3))
      guard !Task.isCancelled, current == selection, rpc === client else { return }
      guard alive else {
        ZuseTrace.log("connect", "the kept connection no longer answers → reconnecting")
        retry()
        return
      }
      if let sessionID {
        do {
          let session = try await CanonicalWorkspace(client).session(id: sessionID)
          guard current == selection, rpc === client else { return }
          selectedProject = projects.first { $0.id == session.projectId } ?? selectedProject
          selectSession(session)
        } catch {
          self.error = error.localizedDescription
        }
      }
      await refreshSessionCatalog()
      followLists(of: client)
    }
  }
  /// A connection that ends on its own is noticed at once instead of at the next ping: the live
  /// one is replaced, a parked one is let go while the list keeps its snapshot.
  private func watchClose(of client: RPCClient) {
    let identity = ObjectIdentifier(client)
    Task { [weak self] in
      await client.setOnClose { [weak self] error in
        Task { @MainActor in self?.connectionClosed(identity, error: error) }
      }
    }
  }
  private func connectionClosed(_ identity: ObjectIdentifier, error: Error) {
    if let parkedClient = parked?.client, ObjectIdentifier(parkedClient) == identity {
      ZuseTrace.log("connect", "parked computer's connection ended; keeping its list")
      parked?.client = nil
      return
    }
    guard let rpc, ObjectIdentifier(rpc) == identity,
      ["Connected", "Synchronizing…"].contains(connectionState), !(error is CancellationError)
    else { return }
    ZuseTrace.log("connect", "connection ended on its own → reconnecting now")
    self.rpc = nil
    connectionProblem = error.localizedDescription
    connectionState = "Offline · reconnecting"
    scheduleRecovery()
  }
  /// Pings the parked computer; a dead connection is dropped and the list keeps its last
  /// snapshot until you go back.
  private func startParkedLiveness() {
    parkedLivenessTask?.cancel()
    guard let client = parked?.client else { return }
    parkedLivenessTask = Task {
      var misses = 0
      while !Task.isCancelled {
        try? await Task.sleep(for: .seconds(15))
        guard !Task.isCancelled, parked?.client === client else { return }
        guard foreground else { continue }
        if await Self.answers(client, within: .seconds(5)) {
          misses = 0
          continue
        }
        misses += 1
        guard misses >= 2, parked?.client === client else { continue }
        ZuseTrace.log("connect", "parked computer stopped answering; keeping its list")
        Task { await client.close() }
        parked?.client = nil
        return
      }
    }
  }
  private func dropParkedComputer() {
    parkedLivenessTask?.cancel()
    parkedLivenessTask = nil
    if let client = parked?.client { Task { await client.close() } }
    parked = nil
  }
  /// A chat of your computer picked while a cloud chat is open goes back to the computer.
  func openComputerChat(_ session: SessionRow) -> Bool {
    guard case .cloud = source, let parked, parked.sessions.contains(where: { $0.id == session.id })
    else { return false }
    requestedSessionID = session.id
    startConnection(.remote(parked.connection), sessionID: session.id)
    return true
  }
  /// Where a computer's project and chat list are kept, so the next launch shows them at once.
  private static let catalogKey = "__catalog"
  /// Saves the current computer's list shortly after it changes, only from live data.
  private func scheduleCatalogSave() {
    catalogSaveTask?.cancel()
    guard let archive, rpc != nil else { return }
    let current = selection
    let snapshot = (projects, sessions)
    catalogSaveTask = Task {
      try? await Task.sleep(for: .milliseconds(500))
      guard !Task.isCancelled, current == selection else { return }
      do {
        let encoder = JSONEncoder()
        let decoder = JSONDecoder()
        let value: JSONValue = .object([
          "projects": try decoder.decode(JSONValue.self, from: encoder.encode(snapshot.0)),
          "sessions": try decoder.decode(JSONValue.self, from: encoder.encode(snapshot.1)),
        ])
        try await archive.saveMetadata(value, sessionID: Self.catalogKey)
      } catch {
        ZuseTrace.log("cache", "save failed: \(error)")
      }
    }
  }
  /// Back in the foreground: keep a connection that still answers, finish one that is still
  /// coming up, and only replace one that is gone. Replacing a healthy link threw its session
  /// away and blanked the list on every return to the app.
  private func resumeConnection() {
    guard source != nil else { return }
    if ["Connecting…", "Synchronizing…"].contains(connectionState) {
      ZuseTrace.log("resume", "attempt in flight, left running")
      return
    }
    guard let rpc, connectionState == "Connected" else {
      reconnect()
      return
    }
    resumeProbeTask?.cancel()
    let current = selection
    resumeProbeTask = Task {
      let alive = await Self.answers(rpc, within: .seconds(3))
      guard !Task.isCancelled, current == selection, self.rpc === rpc else { return }
      ZuseTrace.log("resume", alive ? "connection still answers, kept" : "no answer → reconnecting")
      if alive {
        startLiveness()
      } else if connectionState == "Connected" {
        // Unless a failed stream already started its own reconnect.
        reconnect()
      }
    }
  }
  /// While the app is open, a ping every 10 seconds; two misses in a row replace the connection.
  private func startLiveness() {
    livenessTask?.cancel()
    guard foreground, let rpc else { return }
    let current = selection
    livenessTask = Task {
      var misses = 0
      while !Task.isCancelled {
        try? await Task.sleep(for: .seconds(10))
        guard !Task.isCancelled, current == selection, self.rpc === rpc,
          connectionState == "Connected"
        else { return }
        if await Self.answers(rpc, within: .seconds(5)) {
          misses = 0
          continue
        }
        misses += 1
        ZuseTrace.log("liveness", "no answer (\(misses) in a row)")
        guard misses >= 2, !Task.isCancelled, current == selection, self.rpc === rpc else {
          continue
        }
        connectionProblem = "The connection stopped answering. Reconnecting…"
        connectionState = "Offline · reconnecting"
        reconnect()
        return
      }
    }
  }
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
  private func scheduleRecovery() {
    recoveryTask?.cancel()
    heartbeatTask?.cancel()
    runtimeExpiryTask?.cancel()
    guard foreground, networkAvailable, source != nil else { return }
    let healthyFor = healthySince.map { Double($0.duration(to: .now).components.seconds) } ?? 0
    let delay = recoveryBackoff.nextDelay(healthyForSeconds: healthyFor)
    ZuseTrace.log("recovery", "reconnect in \(delay)s")
    healthySince = nil
    recoveryTask = Task {
      try? await Task.sleep(for: .seconds(delay))
      guard !Task.isCancelled else { return }
      reconnect()
    }
  }
  private func startCanonicalRuntime(sessionID: String, generation: UUID) {
    heartbeatTask?.cancel()
    runtimeExpiryTask?.cancel()
    canonicalRuntimeRow = .null
    guard let rpc else { return }
    runtimeExpiryTask = Task {
      while !Task.isCancelled {
        try? await Task.sleep(for: .seconds(5))
        guard !Task.isCancelled, generation == sessionGeneration else { return }
        transcript.applyCanonicalRuntime(canonicalRuntimeRow, sessionID: sessionID)
      }
    }
    heartbeatTask = Task {
      while !Task.isCancelled, generation == sessionGeneration, await rpc.isOpen {
        do {
          for try await rows in await rpc.runs.updates() {
            try Task.checkCancellation()
            guard generation == sessionGeneration, selectedSession?.id == sessionID else { return }
            let row = rows.first { $0["chatId"].string == sessionID } ?? .null
            guard row != canonicalRuntimeRow else { continue }
            canonicalRuntimeRow = row
            transcript.applyCanonicalRuntime(row, sessionID: sessionID)
          }
        } catch {}
        try? await Task.sleep(for: .seconds(1))
      }
    }
  }

  private func startHeartbeat(sessionID: String, generation: UUID) {
    heartbeatTask?.cancel()
    runtimeExpiryTask?.cancel()
    guard let rpc else { return }
    heartbeatTask = Task {
      while !Task.isCancelled {
        do {
          try await Task.sleep(for: .seconds(15))
          let head = try await rpc.call("session.events.head", ["sessionId": .string(sessionID)])
          guard generation == sessionGeneration else { return }
          if let epoch = head["streamEpoch"].string, let current = transcript.epoch,
            epoch != current
          {
            scheduleRecovery()
            return
          }
          if (head["throughVersion"].int ?? 0) > transcript.version {
            try await Task.sleep(for: .seconds(2))
            guard generation == sessionGeneration else { return }
            if (head["throughVersion"].int ?? 0) > transcript.version {
              scheduleRecovery()
              return
            }
          }
        } catch {
          guard !Task.isCancelled, generation == sessionGeneration else { return }
          connectionState = "Offline · reconnecting"
          connectionProblem = error.localizedDescription
          scheduleRecovery()
          return
        }
      }
    }
  }
  func sceneChanged(active: Bool) {
    foreground = active
    if active {
      PairedNetwork.changed()
      // The computer reconnect and the cloud refresh are independent: a stuck computer must not
      // delay cloud chats, and a slow cloud fetch must not delay the computer. A cloud failure
      // stays as a retryable notice rather than a one-shot alert.
      resumeConnection()
      Task { await refreshCloud(reportErrors: false) }
    } else {
      persistDraft(immediate: true)
      // The open chat's streams stay: the connection may well outlive a glance at another app.
      recoveryTask?.cancel()
      resumeProbeTask?.cancel()
      livenessTask?.cancel()
      livenessTask = nil
    }
  }

  /// Waits for a computer's connection to work or fail.
  func waitForConnection(_ id: String, timeout: Duration = .seconds(30)) async -> Bool {
    let deadline = ContinuousClock.now.advanced(by: timeout)
    while ContinuousClock.now < deadline, !Task.isCancelled {
      guard activeConnectionID == id else { return false }
      if rpc != nil && ["Connected", "Synchronizing…"].contains(connectionState) { return true }
      if connectionState == "Connection needs attention" { return false }
      try? await Task.sleep(for: .milliseconds(250))
    }
    return false
  }

  /// Opens the computer if needed and times one engine round trip, in milliseconds.
  func measureRoundTrip(to connection: RemoteConnection) async throws -> Int {
    if activeConnectionID != connection.id {
      openRemote(connection)
    } else if rpc == nil && !loading {
      reconnect()
    }
    guard await waitForConnection(connection.id, timeout: .seconds(25)), let rpc else {
      throw ClientError(connectionProblem ?? "Couldn’t reach \(connection.displayName).")
    }
    let started = ContinuousClock.now
    let native = await rpc.canonical
    _ = try await rpc.call(native ? "EngineInfo" : "connect.describe")
    let elapsed = started.duration(to: .now).components
    return Int(elapsed.seconds) * 1000 + Int(elapsed.attoseconds / 1_000_000_000_000_000)
  }
}
