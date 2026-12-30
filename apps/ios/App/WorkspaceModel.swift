import CryptoKit
import Network
import SwiftUI
import ZuseCore
import ZuseShare

/// What an open cloud chat is doing before it can answer.
enum CloudStartup: Equatable {
  /// A new chat whose machine or agent isn't ready yet.
  case launching(CloudStartupProgress, since: Date)
  /// A new chat whose machine is up and has its first message.
  case thinking
  /// A chat whose machine was asleep.
  case waking
  /// A chat whose machine is already up.
  case connecting

  /// Under your last message.
  var inline: ChatStarting {
    if case .launching(let progress, let since) = self { return .steps(progress, since: since) }
    return .line(title)
  }
  var title: String {
    switch self {
    case .launching(let progress, _):
      (progress.steps.first { $0.state == .active }?.title ?? "Starting machine") + "…"
    case .thinking: "Thinking…"
    case .waking: "Waking machine…"
    case .connecting: "Connecting…"
    }
  }
}

/// A new cloud chat on its way up.
private struct CloudLaunch {
  let workspaceID: String
  var since = Date()
  let repository: String?
  let agent: String?
  var progress: CloudStartupProgress
  /// One per failure, so an unanswered "Try again" can be repeated safely.
  var retryID = UUID().uuidString.lowercased()
  init(workspaceID: String, repository: String?, agent: String?) {
    self.workspaceID = workspaceID
    self.repository = repository
    self.agent = agent
    progress = CloudStartupProgress(workspace: nil, repository: repository, agent: agent)
  }
}

@MainActor @Observable final class WorkspaceModel {
  let account = Account()
  /// Every computer the app is connected or connecting to, by `Source.key`.
  private var places: [String: ComputerConnection] = [:]
  /// The computer (or cloud workspace) the open chat and new chats use.
  private(set) var focused: ComputerConnection?
  /// Your computer behind a cloud chat: where its Interns and pull requests are, and where
  /// leaving the chat goes back to.
  private(set) var home: ComputerConnection?
  private let noInterns = InternStore()
  /// What other apps shared, on its way into messages.
  @ObservationIgnored lazy var sharing = Sharing(self)
  #if os(iOS)
    /// Running chats on the lock screen and in widgets.
    @ObservationIgnored lazy var progress = LiveProgress(self)
    /// Widgets agents made, for the Home Screen.
    @ObservationIgnored lazy var homeWidgets = HomeWidgets(self)
  #endif
  @ObservationIgnored private lazy var noPullRequests = makePullRequestStore()
  func makePullRequestStore() -> PullRequestStore {
    PullRequestStore { [weak self] in
      guard let self, self.account.signedIn, !self.clearingAccount else { return nil }
      return self.cloud
    }
  }
  /// Where new Interns are made: your computer, as before, never a computer the list fell back
  /// to (the New Intern sheet's projects, models and "Runs on" all come from it).
  var internHome: InternStore { (home ?? focused)?.interns ?? noInterns }
  /// The computer whose Interns the Interns tab shows: yours, or, when it has none, a connected
  /// computer that hosts some (an Intern lives on the computer it was made on, so one made on a
  /// server never shows up on your laptop's list). Once picked, that computer stays picked while
  /// it is connected and has Interns, so an open Intern keeps its owner.
  var internsComputer: ComputerConnection? {
    let primary = home ?? focused
    if let primary, primary.interns.preview || !primary.interns.interns.isEmpty { return primary }
    func hosts(_ computer: ComputerConnection) -> Bool {
      computer !== primary && computer.connected && !computer.interns.interns.isEmpty
    }
    if let pinned = internFallback, hosts(pinned), listed.contains(where: { $0 === pinned }) {
      return pinned
    }
    guard let hosting = listed.first(where: hosts) else { return primary }
    internFallback = hosting
    return hosting
  }
  @ObservationIgnored private weak var internFallback: ComputerConnection?
  var interns: InternStore { internsComputer?.interns ?? noInterns }
  /// The name of the computer whose Interns are showing.
  var internsComputerName: String? { internsComputer?.name }
  /// The computer whose Lead is showing: yours, or, when it has none, a connected one that runs
  /// one.
  var leadComputer: ComputerConnection? {
    let primary = home ?? focused
    if primary?.interns.lead != nil { return primary }
    return listed.first { $0.connected && $0.interns.lead != nil } ?? primary
  }
  var lead: InternStore { leadComputer?.interns ?? noInterns }
  func leadCard(for chat: String) -> LeadCase? {
    lead.leadCases.first { $0.chatId == chat }
  }
  /// The Lead's conversation.
  var leadChat: SessionRow? {
    lead.lead.map {
      lead.session(for: $0.coordinatorChatId, fallbackTitle: "Lead", known: listedSessions)
    }
  }
  var pullRequests: PullRequestStore { (home ?? focused)?.pullRequests ?? noPullRequests }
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
  var connectedComputer: String? { focused?.name }
  private(set) var gitStates: [String: JSONValue] = [:]
  private var gitQueue: [(String, SessionRow)] = []
  private var gitQueued = Set<String>()
  private var gitWorker: Task<Void, Never>?
  var projects: [ProjectRow] {
    get { focused?.projects ?? [] }
    set { focused?.projects = newValue }
  }
  var sessions: [SessionRow] {
    get { focused?.sessions ?? [] }
    set { focused?.sessions = newValue }
  }
  /// Archived chats on the computer in focus.
  var archivedSessions: [SessionRow] {
    get { focused?.archivedSessions ?? [] }
    set { focused?.archivedSessions = newValue }
  }
  var modelCatalog: [ModelProvider] { focused?.modelCatalog ?? [] }
  func loadModelCatalog(force: Bool = false) async throws -> [ModelProvider] {
    guard let focused else { throw ClientError("Connect to a computer first.") }
    return try await focused.loadModelCatalog(force: force)
  }
  /// Chats with a restore request in flight.
  var restoringChats = Set<String>()
  var selectedProject: ProjectRow?
  var selectedSession: SessionRow?
  var transcript = Transcript()
  var error: String?
  var connectionState: String {
    get { focused?.state ?? "Not connected" }
    set { focused?.state = newValue }
  }
  var connectionIssue: Bool { focused?.issue ?? false }
  var connectionNoticeVisible: Bool { focused?.noticeVisible ?? false }
  var connectionProblem: String? {
    get { focused?.problem }
    set { focused?.problem = newValue }
  }
  /// The chat the user asked to open whose connection is still coming up. Only this, or a chat
  /// opened directly, may be put on screen; restores and reconnects never navigate.
  private(set) var requestedSessionID: String?
  /// True once for the requested chat, clearing the request.
  func takeOpenRequest(for sessionID: String) -> Bool {
    guard requestedSessionID == sessionID else { return false }
    requestedSessionID = nil
    return true
  }
  var loading: Bool { focused?.loading ?? false }
  var clearingAccount = false
  private var sessionActivity = SessionActivity()
  var sessionReady: Bool { sessionActivity.isReady }
  var composerEditable: Bool { sessionReady && !enqueueing && viewOnlyNote == nil }
  /// Why the open chat takes no messages: a teammate shared it for viewing only.
  var viewOnlyNote: String? { openCloudChat?.viewOnlyNote }
  var sessionSelection: UUID { sessionActivity.generation }
  var sessionRestorationError: String? { sessionActivity.restorationError }
  var sending: Bool { sessionActivity.isActive(.send) }
  private var enqueueing: Bool { sessionActivity.isActive(.enqueue) }
  private var respondingInteractions = Set<String>()
  var paging: Bool { sessionActivity.isActive(.page) }
  var draft = ""
  var rpc: RPCClient? { focused?.rpc }
  private var timelineTask: Task<Void, Never>?
  /// Changes whenever another computer comes into focus.
  private var selection = UUID()
  private var source: Source? { focused?.source }
  /// The chat to open once the computer in focus answers.
  private var openingSessionID: String?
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
  /// A local computer's chat: messages waiting for its connection or a retry.
  var outbox: [PendingMessage] = []
  /// Sent from the open chat and not in its transcript yet.
  private var sent: [PendingMessage] = []
  /// The open cloud chat's messages the server has not answered for yet, and which of them have
  /// been asked for without an answer.
  private var cloudRows: [OutboxRow] = []
  private var cloudUnanswered = Set<String>()
  /// Each cloud workspace's sender. It outlives chats, views and connections.
  @ObservationIgnored private var outboxes: [String: MessageOutbox] = [:]
  /// The noting, on this device, that a workspace has messages to send: before its first row.
  @ObservationIgnored private var outboxListed: [String: Task<Void, Error>] = [:]
  /// How often the senders were ended: what began before the last time starts none again.
  @ObservationIgnored private var outboxStops = 0
  /// Chats already looked through, this launch, for what an earlier version left unsent.
  @ObservationIgnored private var adopted = Set<String>()
  /// Ids the open chat shows already: in its transcript, or as a record of the server's.
  private var shownIDs: Set<String> {
    Set(transcript.messages.suffix(500).flatMap { [$0.id, $0.content["_entryId"].string ?? ""] })
  }
  /// The open chat's transcript, with what the server's records add to a message.
  var shownMessages: [ChatMessage] {
    ChatTimeline.marking(placed().messages, settingsKept: conversation.settingsKept)
  }
  /// The transcript, and what is shown after it, with the messages that never ran in their place.
  private func placed(sending: [ChatMessage] = []) -> (
    messages: [ChatMessage], after: [ChatMessage]
  ) {
    guard let session = selectedSession else { return (transcript.messages, sending) }
    return conversation.placed(
      in: transcript.messages, sending: sending, sessionID: session.id,
      except: { launches($0) })
  }
  /// The message a new chat was started with, which the chat shows itself until its transcript does.
  private func launches(_ record: MessageRecord) -> Bool {
    record.origin == "launch" && selectedSession.map { launchMessages[$0.id] != nil } == true
  }
  /// Whether the open chat's transcript has a message.
  func hasRow(_ record: MessageRecord) -> Bool {
    transcript.messages.contains {
      $0.id == record.messageID || $0.content["_entryId"].string == record.messageID
    }
  }
  /// Sent messages shown at the end of the chat until the transcript catches up. Each shows
  /// once: the server's record of a message takes the place of this device's row.
  var sendingMessages: [ChatMessage] {
    let launch = selectedSession.flatMap { launchMessages[$0.id] }
    let shown = shownIDs.union(conversation.records.map(\.messageID))
    return (launch.map { [$0] } ?? [])
      + placed(sending: recordedMessages).after
      + cloudRows.filter { $0.refusal == nil && !$0.followUp && !shown.contains($0.id) }
      .compactMap(\.preview)
      + sent.filter { message in
        deliversSoon || !outbox.contains { $0.id == message.id }
      }.compactMap(\.preview)
  }
  /// What the server has for the chat's computer and the transcript doesn't show yet, from here or
  /// from another device.
  private var recordedMessages: [ChatMessage] {
    guard let session = selectedSession, launchMessages[session.id] == nil else { return [] }
    let shown = shownIDs.union(sent.map(\.messageID))
    let recorded = conversation.onTheirWay.filter { !shown.contains($0.messageID) }
      .compactMap { $0.sendingMessage(in: session.id) }
    return ChatTimeline.marking(recorded, settingsKept: conversation.settingsKept)
  }
  /// A local computer's messages waiting for a connection or a retry.
  var waitingMessages: [PendingMessage] {
    guard deliversSoon else { return outbox }
    return outbox.filter { message in
      !sent.contains { $0.id == message.id } && !followUps.contains { $0.id == message.id }
    }
  }
  /// Cloud messages asked for without an answer so far, or being removed: still on their way.
  var unansweredMessages: [OutboxRow] {
    let recorded = Set(conversation.records.map(\.messageID))
    return cloudRows.filter {
      $0.refusal == nil && !recorded.contains($0.id)
        && ($0.cancelling != nil || cloudUnanswered.contains($0.id))
    }
  }
  /// Cloud messages placed to run that only a person can get going again.
  var heldMessages: [MessageRecord] { conversation.held }
  /// Cloud messages the server refused. Their text is back in the composer.
  var refusedMessages: [OutboxRow] { cloudRows.filter { $0.refusal != nil } }
  /// The open cloud chat's messages and settings, as the server's records reads say.
  private var conversation = CloudConversation()
  /// The server says the open cloud chat is no longer there.
  private(set) var chatGone = false
  /// The open chat is a cloud chat: the cloud answers for it whether or not its computer is up.
  var isCloudChat: Bool { source?.isCloud == true }
  /// The messages that ended without anybody having dealt with it, but for those that show in the
  /// chat with why they ended.
  var messageNotices: [MessageRecord] {
    guard transcript.activeTurnID == nil else { return [] }
    return conversation.notices.filter { !$0.endedUnrun || launches($0) || hasRow($0) }
  }
  /// Waiting on the open chat's computer, or in the cloud, for the agent to finish.
  private var queue = MessageQueue()
  /// Follow-ups on their way there.
  private var followUps: [PendingMessage] = []
  struct QueuedMessage: Identifiable {
    let id: String
    let text: String
    let files: Int
    /// Missing while it is still on its way to the queue.
    let row: MessageQueue.Row?
  }
  /// The messages waiting for the agent, apart from those the chat shows already.
  var queuedMessages: [QueuedMessage] {
    let waiting = cloudRows.filter { $0.followUp && $0.refusal == nil }
    guard !queue.rows.isEmpty || !followUps.isEmpty || !waiting.isEmpty else { return [] }
    let shown = Set(sent.map(\.messageID)).union(
      transcript.messages.suffix(100).compactMap { $0.content["_entryId"].string })
    let known = shown.union(queue.rows.map(\.messageID))
      .union(conversation.records.map(\.messageID))
    return queue.rows.filter { !shown.contains($0.messageID) }.map {
      QueuedMessage(id: $0.messageID, text: $0.text, files: $0.files, row: $0)
    }
      + followUps.filter { deliversSoon && !known.contains($0.messageID) }.map {
        QueuedMessage(
          id: $0.messageID, text: $0.text, files: $0.input?["attachments"].array.count ?? 0,
          row: nil)
      }
      + waiting.filter { !known.contains($0.id) }.map {
        QueuedMessage(id: $0.id, text: $0.text, files: $0.attachments.count, row: nil)
      }
  }
  var queuePaused: Bool { queue.paused && transcript.activeTurnID == nil }
  /// The queued messages being steered, sent or removed.
  private(set) var actingOnQueue = Set<String>()
  private var queueTask: Task<Void, Never>?
  private var historyTask: Task<Void, Never>?
  /// Sent messages are on their way, or will be once the cloud chat's computer is up.
  private var deliversSoon: Bool {
    connectionState == "Connected" || isCloudChat
  }
  /// What each new cloud chat was started with, by session, shown until its transcript has it.
  private var launchMessages: [String: ChatMessage] = [:]
  /// New cloud chats that aren't up yet, by session.
  private var launches: [String: CloudLaunch] = [:]
  private var launchTask: Task<Void, Never>?
  /// A just-created cloud chat shown immediately while its computer boots in the background, so the
  /// launch drops straight into the conversation instead of a blocking setup screen.
  private var provisionalCloudSession: SessionRow?
  private var archive: ArchiveStore? { focused?.archive }
  private var archives: [String: ArchiveStore] = [:]
  private var catalogRequest = UUID()
  var catalogProblem: String? { focused?.listProblem }
  private var hydratedCatalog: String?
  private var draftTask: Task<Void, Never>?
  private var checkpointTask: Task<Void, Never>?
  /// The checkpoint that owns `checkpointTask`; one that was cancelled no longer does.
  private var checkpointID = UUID()
  private var checkpointRevision = UUID()
  private var heartbeatTask: Task<Void, Never>?
  /// The open chat's settings, as its next message uses them.
  struct ChatSettings: Equatable {
    let chat: String
    var access: String
    var reasoning: String?
    /// The account the chat names; nil runs it on its agent's active one.
    var account: String?
  }
  /// What was read last; it may still be another chat's.
  var chatSettings: ChatSettings?
  /// The open chat's settings, or nil until they are known or when its computer has none.
  var openChatSettings: ChatSettings? {
    chatSettings?.chat == selectedSession?.id ? chatSettings : nil
  }
  /// The model, reasoning and permissions picked in cloud chats, for their next message.
  @ObservationIgnored private var cloudChoices =
    UserDefaults.standard.data(forKey: "cloudChat.choices").flatMap {
      try? JSONDecoder().decode(CloudChatChoices.self, from: $0)
    } ?? CloudChatChoices()
  {
    didSet {
      guard cloudChoices != oldValue else { return }
      UserDefaults.standard.set(
        try? JSONEncoder().encode(cloudChoices), forKey: "cloudChat.choices")
    }
  }
  /// Starts new chats on a computer that works when the one in focus doesn't.
  func preferReachableComputer() {
    guard source?.isCloud != true, rpc == nil else { return }
    if let other = listed.first(where: { $0 !== focused && $0.connected }) {
      focus(on: other.source)
    } else if focused == nil, savedConnections.isEmpty,
      let environment = environments.first(where: \.canonicalAccount) ?? environments.first
    {
      openEnvironment(environment)
    }
  }
  /// Picks the project for a new chat, on the computer that has it.
  func chooseProject(_ id: String) -> Bool {
    guard
      let computer = listed.first(where: { $0.projects.contains { $0.id == id } }),
      let project = computer.projects.first(where: { $0.id == id })
    else { return false }
    if computer !== focused { focus(on: computer.source) }
    selectedProject = project
    NewChatMemory.shared.choices.cloud = false
    NewChatMemory.shared.choices.pick(
      project: id, repository: project.remoteRepository ?? project.repositoryId,
      place: operationScope ?? "")
    return true
  }
  /// An environment that one of the user's connected primary computers is connected to.
  struct PrimaryEnvironment: Identifiable, Equatable {
    let hostName: String
    let computer: ConnectedComputer
    var id: String { computer.deviceId ?? computer.id }
    var name: String { computer.displayName }
  }
  /// What computers called themselves when last connected, by environment.
  private var computerNames =
    UserDefaults.standard.dictionary(forKey: "computer.names") as? [String: String] ?? [:]
  func learnName(_ name: String?, of environment: String) {
    guard let name = ComputerName.known(name), computerNames[environment] != name else { return }
    computerNames[environment] = name
    UserDefaults.standard.set(computerNames, forKey: "computer.names")
  }
  /// An account computer's name: the one it was linked with, else its own.
  func computerName(_ environment: String, label: String?) -> String {
    ComputerName.known(label) ?? computerNames[environment] ?? ComputerName.placeholder
  }
  func computerName(_ environment: RemoteEnvironment) -> String {
    computerName(environment.id, label: environment.label)
  }
  /// The account's computers, without the ones listed as paired.
  var accountComputers: [RemoteEnvironment] {
    ConnectionProfiles.unpaired(environments, besides: savedConnections)
  }
  /// The same computer on the account, for a paired one that is linked too.
  func accountEnvironment(for connection: RemoteConnection) -> RemoteEnvironment? {
    guard account.signedIn, let id = connection.environmentID else { return nil }
    return environments.first { $0.id == id }
  }
  /// Entries that look like an older pairing or link of a connected computer.
  var outdatedComputers: [(old: ComputerReference, current: ComputerReference)] {
    let references =
      savedConnections.map { ComputerReference.saved($0.id) }
      + accountComputers.map { ComputerReference.account($0.id) }
    let outdated = ListedComputer.outdated(
      references.map { reference in
        ListedComputer(
          key: reference.key, name: name(of: reference),
          endpoint: savedConnection(reference)?.endpoint, connected: isConnected(reference))
      })
    return references.compactMap { old in
      guard let key = outdated[old.key], let current = references.first(where: { $0.key == key })
      else { return nil }
      return (old, current)
    }
  }
  /// Every other listed computer `reference` could be an older entry of.
  func mergeTargets(for reference: ComputerReference) -> [ComputerReference] {
    (savedConnections.map { .saved($0.id) } + accountComputers.map { .account($0.id) })
      .filter { $0 != reference }
  }
  func savedConnection(_ reference: ComputerReference) -> RemoteConnection? {
    guard case .saved(let id) = reference else { return nil }
    return savedConnections.first { $0.id == id }
  }
  func name(of reference: ComputerReference) -> String {
    switch reference {
    case .saved: return savedConnection(reference)?.displayName ?? ComputerName.placeholder
    case .account(let id):
      return computerName(id, label: environments.first { $0.id == id }?.label)
    }
  }
  func isConnected(_ reference: ComputerReference) -> Bool {
    places[reference.key]?.status == .connected
  }
  /// Environments connected on the user's primary computer(s) that aren't already listed in
  /// Paired or Zuse account.
  var primaryConnectedComputers: [PrimaryEnvironment] {
    let knownDeviceIDs = Set(
      savedConnections.compactMap(\.environmentID)
        + environments.map(\.id)
        + listed.compactMap(\.deviceID))
    let knownLinks = Set(savedConnections.compactMap(\.pairingLink))
    var seen = Set<String>()
    var results: [PrimaryEnvironment] = []
    for host in listed where !host.source.isCloud {
      for peer in host.connectedComputers {
        if let deviceID = peer.deviceId, knownDeviceIDs.contains(deviceID) { continue }
        if let envID = peer.accountEnvironmentID, knownDeviceIDs.contains(envID) { continue }
        if let link = peer.reachablePairingLink, knownLinks.contains(link) { continue }
        let dedupKey = peer.deviceId ?? peer.accountEnvironmentID ?? peer.id
        guard seen.insert(dedupKey).inserted else { continue }
        results.append(PrimaryEnvironment(hostName: host.displayName, computer: peer))
      }
    }
    return results
  }
  /// Connects directly to an environment discovered from the primary device.
  func openPrimaryEnvironment(_ item: PrimaryEnvironment) {
    if let link = item.computer.reachablePairingLink {
      Task {
        do {
          try await pair(link, label: ComputerName.known(item.computer.label))
        } catch {
          self.error = error.localizedDescription
        }
      }
    } else if let envID = item.computer.accountEnvironmentID, account.signedIn {
      focus(on: .environment(envID))
    } else {
      error =
        "\(item.name) is only reachable from \(item.hostName). Turn on remote access or Zuse account linking on it to connect from this device."
    }
  }
  /// The computers whose chats the list shows: the one in focus first, then every saved one.
  private var listed: [ComputerConnection] {
    var seen = Set<ObjectIdentifier>()
    let saved = savedConnections.map { places[Source.remote($0).key] }
    let envPlaces = accountComputers.map { places[Source.environment($0.id).key] }
    return ([home, source?.isCloud == true ? nil : focused] + saved + envPlaces).compactMap { $0 }
      .filter { seen.insert(ObjectIdentifier($0)).inserted }
  }
  let usage = UsageStore()
  /// The computers whose usage counts, each once even when it is listed twice.
  var usageComputers: [UsageComputer] {
    #if DEBUG
      if UsageSamples.shown { return UsageSamples.computers }
    #endif
    let all = listed.filter { !$0.source.isCloud }.map { computer in
      UsageComputer(
        id: computer.deviceID ?? computer.source.key, name: computer.displayName,
        state: computer.status, rpc: computer.connected ? computer.rpc : nil)
    }
    var seen = Set<String>()
    return all.compactMap { entry in
      guard seen.insert(entry.id).inserted else { return nil }
      return all.first { $0.id == entry.id && $0.rpc != nil } ?? entry
    }
  }
  private func merged<Row: Identifiable>(_ rows: KeyPath<ComputerConnection, [Row]>) -> [Row]
  where Row.ID == String {
    let computers = listed
    guard computers.count > 1 else { return computers.first?[keyPath: rows] ?? [] }
    var seen = Set<String>()
    return computers.flatMap { $0[keyPath: rows] }.filter { seen.insert($0.id).inserted }
  }
  var listedProjects: [ProjectRow] { merged(\.projects) }
  var listedSessions: [SessionRow] { merged(\.sessions) }
  var listedArchivedSessions: [SessionRow] { merged(\.archivedSessions) }
  var listedAddedSessions: [SessionRow] { merged(\.addedSessions) }
  /// When each listed chat last had a message.
  var listedActivity: [String: Date] {
    listed.reduce(into: [:]) { dates, computer in
      for (id, chat) in computer.interns.chats {
        if let date = chat.lastMessageAt { dates[id] = date }
      }
      // A chat is as recent as the latest of its sessions.
      for session in computer.addedSessions {
        guard let thread = session.threadId, let date = dates[session.id] else { continue }
        dates[thread] = max(date, dates[thread] ?? .distantPast)
      }
    }
  }
  /// Whether a chat belongs under an Intern, on any computer, rather than in the list.
  func internKeepsChat(_ id: String, threadId: String?) -> Bool {
    // Its name alone says so even while the Intern's computer is offline or loading.
    InternMembership.keepsChat(id, threadId: threadId, members: [])
      || listed.contains { $0.interns.keepsChat(id, threadId: threadId) }
  }
  /// Whether the list has computer chats to show: always, unless a cloud chat is the only place
  /// connected (its own sessions are not computer chats).
  var listsComputerChats: Bool { !listed.isEmpty }
  /// What a listed chat is doing now, counting the sessions added to it. Nil when it is idle, or
  /// its computer is out of reach and may have finished since.
  func runStatus(of chat: String) -> InternRunStatus? {
    for computer in listed where computer.connected || computer.state == "Preview · offline" {
      let ids = [chat] + computer.addedSessions.filter { $0.threadId == chat }.map(\.id)
      let states = ids.compactMap { computer.interns.running[$0] }
      if let state = [InternRunStatus.awaitingInput, .working, .errored]
        .first(where: states.contains)
      {
        return state
      }
    }
    return nil
  }
  /// Which computer each chat is on, when the list mixes several.
  var chatComputers: [String: ComputerConnection] {
    let computers = listed.filter { !$0.sessions.isEmpty || !$0.archivedSessions.isEmpty }
    guard computers.count > 1 else { return [:] }
    return computers.reduce(into: [:]) { owners, computer in
      for session in computer.sessions + computer.archivedSessions
      where owners[session.id] == nil { owners[session.id] = computer }
    }
  }
  /// Another computer works, so one that doesn't shouldn't take over the list.
  var anotherComputerConnected: Bool {
    source?.isCloud != true && listed.contains { $0 !== focused && $0.connected }
  }
  /// The computer a chat is on.
  private func computer(with session: SessionRow) -> ComputerConnection? {
    func has(_ computer: ComputerConnection) -> Bool {
      computer.sessions.contains { $0.id == session.id }
        || computer.addedSessions.contains { $0.id == session.id }
        || computer.sessions.contains { $0.id == session.threadId }
        || computer.archivedSessions.contains { $0.id == session.id }
    }
    if let focused, has(focused) { return focused }
    return listed.first(where: has)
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
  /// Reading an empty cloud chat's saved messages.
  private(set) var loadingHistory = false
  private var lastTranscriptProjection = ContinuousClock.now
  private var transcriptProjectionPending = false
  private var transcriptCoalesceTask: Task<Void, Never>?
  private let transcriptCoalesceInterval: Duration = .milliseconds(100)
  private var sessionGeneration: UUID { sessionActivity.generation }
  private var foreground = true
  private var networkAvailable = true
  private var networkOnWiFi = false
  private var networkOnCellular = false
  private let network = NWPathMonitor()
  var linkRoute: PairedRouteStatus? { focused?.route }
  var showsLinkInterruption: Bool { focused?.interrupted == true && connectionState == "Connected" }
  /// The routes to a computer, with what the open connection has learned about them.
  func routeRows(for connection: RemoteConnection) -> [ComputerRouteRow] {
    guard connection.pairingLink != nil, connection.ssh?.tunnel != true else { return [] }
    let live = computer(for: connection)?.route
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
    guard focused?.unreachable == true, let id = activeConnectionID,
      let saved = savedConnections.first(where: { $0.id == id })
    else { return false }
    return !saved.knownRoutes.contains { $0.kind == .tailnet }
  }
  /// What to say about a computer that can't be reached.
  func unreachableTip(for connection: RemoteConnection) -> String? {
    let saved = savedConnections.first { $0.id == connection.id } ?? connection
    return saved.unreachableTip(
      tailscale: tailscaleOn, onWiFi: networkOnWiFi, onCellular: networkOnCellular)
  }
  /// The connection state, plus the route it is using once there is one.
  var connectionSummary: String {
    if showsLinkInterruption { return "Reconnecting…" }
    guard connectionState == "Connected", let label = activeRouteLabel else {
      return connectionState
    }
    return linkRoute?.rttMs.map { "\(label) · \($0) ms" } ?? label
  }
  var activeRouteLabel: String? { focused?.routeLabel }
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
  /// What the open cloud chat is doing before it can answer; `nil` once it can.
  var cloudStartup: CloudStartup? {
    #if DEBUG
      if let previewCloudStartup { return previewCloudStartup }
    #endif
    guard case .cloud(let workspaceID) = source, let open = selectedSession else { return nil }
    if let launch = launches[open.id], !launch.progress.finished {
      return .launching(launch.progress, since: launch.since)
    }
    // Lasting reconnects are surfaced by `connectionNotice`.
    if connectionIssue { return nil }
    let connected = connectionState == "Connected"
    if launchMessages[open.id] != nil { return .thinking }
    if connected { return nil }
    let chat = cloudChats.first { $0.workspaceId == workspaceID }
    return chat?.state == "ready" && chat?.isTransitioning == false ? .connecting : .waking
  }
  /// What the open cloud chat says under your last message until its agent answers. Nothing is on
  /// its way for a message that waits for a person, or in a chat that is gone.
  var startingInChat: ChatStarting? {
    guard let starting = cloudStartup?.inline else { return nil }
    if case .steps = starting { return starting }
    return chatGone || conversation.waitsForPerson ? nil : starting
  }
  /// The open cloud chat's startup for its header: only once it takes a moment, and not while
  /// the conversation already says it under your message.
  var cloudStartupHeading: String? {
    guard let cloudStartup, sendingMessages.allSatisfy({ $0.content["_ended"] != .null })
    else { return nil }
    if case .launching = cloudStartup, transcript.messages.last?.role == "user" { return nil }
    #if DEBUG
      if previewCloudStartup != nil { return cloudStartup.title }
    #endif
    return connectionNoticeVisible ? cloudStartup.title : nil
  }
  /// The open cloud chat as the catalog lists it.
  var openCloudChat: CloudChat? {
    guard case .cloud(let workspaceID) = source else { return nil }
    return cloudChats.first { $0.workspaceId == workspaceID }
  }
  /// The conversation already says the open chat couldn't start, so nothing else should.
  var cloudStartFailed: Bool {
    if case .launching(let progress, _) = cloudStartup { return progress.failure != nil }
    return false
  }
  /// Watches a new cloud chat come up while it is on screen.
  private func followLaunch(_ sessionID: String) {
    launchTask?.cancel()
    launchTask = Task { [weak self] in
      while !Task.isCancelled {
        guard let self, let launch = launches[sessionID] else { return }
        if foreground, networkAvailable, selectedSession?.id == sessionID,
          let row = try? await cloud.workspace(id: launch.workspaceID)
        {
          guard !Task.isCancelled, launches[sessionID]?.workspaceID == launch.workspaceID else {
            return
          }
          let progress = CloudStartupProgress(
            workspace: row, repository: launch.repository, agent: launch.agent)
          if progress.settled {
            launches[sessionID] = nil
            return
          }
          if progress != launches[sessionID]?.progress {
            ZuseTrace.log(
              "cloud",
              "launch \(progress.steps.first { $0.state != .done }?.title ?? "ready")")
            launches[sessionID]?.progress = progress
          }
        }
        // A failed start can still be fixed from somewhere else.
        let failed = launches[sessionID]?.progress.failure != nil
        try? await Task.sleep(for: .seconds(failed ? 10 : 2))
      }
    }
  }
  /// Starts the open cloud chat's machine again after it failed.
  func retryCloudStart() {
    guard let open = selectedSession, let launch = launches[open.id],
      let retry = launch.progress.retry
    else { return }
    launchTask?.cancel()
    var next = CloudLaunch(
      workspaceID: launch.workspaceID, repository: launch.repository, agent: launch.agent)
    launches[open.id] = next
    Task {
      do {
        try await cloud.retryStart(
          workspaceID: launch.workspaceID, retry, commandID: launch.retryID)
      } catch {
        next = launch
        self.error = "Couldn’t start it again. Check your connection and try once more."
      }
      guard launches[open.id] != nil else { return }
      launches[open.id] = next
      guard selectedSession?.id == open.id else { return }
      followLaunch(open.id)
      if next.progress.failure == nil { self.retry() }
    }
  }
  #if DEBUG
    /// `--cloud-startup-preview`'s stand-in for a cloud chat that is still starting.
    var previewCloudStartup: CloudStartup?
    func previewLaunch(_ text: String, sessionID: String) {
      launchMessages[sessionID] = Self.launchMessage(text, sessionID: sessionID)
    }
  #endif
  /// Already accepted by the cloud, so it isn't marked as sending.
  private static func launchMessage(_ text: String, sessionID: String) -> ChatMessage? {
    let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !text.isEmpty else { return nil }
    return ChatMessage(
      id: "launch:" + sessionID, sessionId: sessionID, role: "user",
      content: .object(["_tag": .string("text"), "text": .string(text)]),
      createdAt: Date().formatted(.iso8601))
  }
  /// A saved computer's connection.
  func computer(for connection: RemoteConnection) -> ComputerConnection? {
    places[Source.remote(connection).key]
  }
  func computer(forEnvironment id: String) -> ComputerConnection? {
    places[Source.environment(id).key]
  }
  func state(for connection: RemoteConnection) -> ComputerState {
    computer(for: connection)?.status ?? .idle
  }
  func state(forEnvironment id: String) -> ComputerState {
    computer(forEnvironment: id)?.status ?? .idle
  }
  func statusLine(for connection: RemoteConnection) -> String {
    let current = state(for: connection)
    let computer = computer(for: connection)
    let saved = savedConnections.first { $0.id == connection.id } ?? connection
    return ComputerStatusText.line(
      current, route: current == .connected ? computer?.routeLabel : nil,
      rttMs: current == .connected ? computer?.roundTrip : nil,
      lastConnected: saved.lastConnectedAt)
  }
  /// The Computers button's dot; nil hides it when nothing is set up.
  var computersIndicator: ComputerState? {
    guard !savedConnections.isEmpty || !environments.isEmpty else { return nil }
    // The computer in focus, unless another is doing better.
    let states = listed.map(\.status)
    return states.contains(.connected) ? .connected : states.first { $0 != .idle } ?? .idle
  }
  func recordComputer(_ computer: ComputerConnection, route: RouteKind? = nil) {
    guard let active = computer.remote,
      let index = savedConnections.firstIndex(where: { $0.id == active.id })
    else { return }
    var updated = savedConnections
    updated[index].lastConnectedAt = Date()
    if !computer.tunneled {
      if let route { updated[index].lastRoute = route }
      if let routes = computer.route?.routes, !routes.isEmpty {
        updated[index].routes = routes.map(\.remembered)
      }
    }
    do {
      try Vault.write(JSONEncoder().encode(updated), key: "computers")
      savedConnections = updated
    } catch { self.error = error.localizedDescription }
  }
  /// Saves a computer that answered and proved who it is.
  func rememberComputer(_ connection: RemoteConnection, via computer: ComputerConnection) throws {
    if ProcessInfo.processInfo.arguments.contains("--rpc-fixture") { return }
    let saved = savedConnections.first { $0.id == connection.id }
    var verified = connection
    verified.lastConnectedAt = Date()
    verified.lastRoute = computer.route?.kind ?? saved?.lastRoute ?? connection.lastRoute
    let live = computer.tunneled ? [] : computer.route?.routes ?? []
    verified.routes = live.isEmpty ? saved?.routes : live.map(\.remembered)
    // A known computer keeps its place: several connect at once, in no particular order.
    var profiles = ConnectionProfiles.saving(verified, in: savedConnections)
    if let index = savedConnections.firstIndex(where: { $0.id == verified.id }) {
      profiles.insert(profiles.removeFirst(), at: min(index, profiles.count))
    }
    try Vault.write(JSONEncoder().encode(profiles), key: "computers")
    try Vault.write(nil, key: "remote")
    savedConnections = profiles
    connectSavedComputers()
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
    var key: String {
      switch self {
      case .remote(let connection): return connection.id
      case .cloud(let id): return "cloud:" + id
      case .environment(let id): return "environment:" + id
      }
    }
  }

  func restoreWorkspace() {
    defer { connectSavedComputers() }
    restoreSelectedWorkspace()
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
          if account.signedIn, cloudIdentity == saved.account {
            focus(on: .cloud(saved.id))
            return
          }
        case .environment:
          if account.signedIn, account.archiveIdentity == saved.account {
            focus(on: saved.kind == .cloud ? .cloud(saved.id) : .environment(saved.id))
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
    guard case .cloud = source else { return }
    ZuseTrace.log("connect", "left the cloud chat")
    if let home { focus(on: home.source) } else if let recentComputer { openRemote(recentComputer) }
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
      let wifi = path.usesInterfaceType(.wifi) || path.usesInterfaceType(.wiredEthernet)
      let cellular = path.usesInterfaceType(.cellular)
      ZuseTrace.log(
        "network",
        "path \(path.status) wifi=\(wifi) cell=\(cellular)"
          + " expensive=\(path.isExpensive)")
      // Fires for Wi-Fi to cellular too, where the old socket is silently dead.
      let physical = path.availableInterfaces.first {
        [.wifi, .cellular, .wiredEthernet].contains($0.type)
      }
      TailnetManager.shared.networkChanged(interface: physical?.name)
      PairedNetwork.changed()
      Task { @MainActor in
        guard let self else { return }
        self.networkAvailable = available
        self.networkOnWiFi = wifi
        self.networkOnCellular = cellular
        for place in self.places.values {
          place.drive { $0.networkChanged(available: available) }
        }
      }
    }
    network.start(queue: DispatchQueue(label: "sh.zuse.native.network"))
    if let support = FileManager.default.urls(
      for: .applicationSupportDirectory, in: .userDomainMask
    ).first {
      PairedNetwork.setRoutesDirectory(support.appendingPathComponent("paired-routes").path)
    }
    #if os(iOS)
      // Started in the background too, when a Live Activity begins and has a token to pass on.
      _ = progress
    #endif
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
          focus(on: .remote(first), sessionID: requestedSessionID)
          connectSavedComputers()
        }
      }
      if ProcessInfo.processInfo.arguments.contains("--native-preview") {
        focus(on: .remote(Self.previewComputer))
        if Self.computerPreview == nil { focused?.name = nil }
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
    private static let previewComputer: RemoteConnection = {
      var computer = RemoteConnection(
        address: "ws://192.168.1.5:27657/api/paired-rpc/preview", token: "",
        environmentID: "preview", label: "Studio Mac", pairingLink: "preview")
      guard let name = computerPreview else { return RemoteConnection(address: "", token: "") }
      computer.lastConnectedAt = Date(timeIntervalSinceNow: -300)
      let lan = ComputerRoute(kind: .lan, address: "192.168.1.5", answers: name == "lan")
      let tailnet = ComputerRoute(kind: .tailnet, address: "100.101.102.103")
      computer.routes = name == "lan-only" ? [lan.remembered] : [lan.remembered, tailnet]
      return computer
    }()
    private func loadComputerPreview() {
      guard let name = Self.computerPreview else { return }
      let computer = Self.previewComputer
      let lan = ComputerRoute(kind: .lan, address: "192.168.1.5", answers: name == "lan")
      let tailnet = ComputerRoute(kind: .tailnet, address: "100.101.102.103")
      savedConnections = [computer]
      if name == "away" {
        connectionState = "Offline · reconnecting"
        focused?.unreachable = true
        focused?.issue = true
        connectionProblem = computer.unreachableTip(tailscale: tailscaleOn)
        return
      }
      let kind: RouteKind = name == "tailscale" ? .tailnet : .lan
      focused?.route = PairedRouteStatus(
        state: "connected", kind: kind, label: kind.label, rttMs: kind == .lan ? 4 : 31,
        resumable: true, routes: name == "lan-only" ? [lan.remembered] : [lan, tailnet])
      connectionState = "Connected"
    }
  #endif
  // The workspace picked on this device: a token's org_id claim is not a choice to work there.
  var cloud: CloudClient { cloud(in: selectedWorkspace.organizationID) }
  /// For what is the account's own, whichever workspace is on screen.
  var personalCloud: CloudClient { cloud(in: nil) }
  /// Everything the app is connected to right now.
  var connectedPlaces: [ComputerConnection] { places.values.filter(\.connected) }
  /// Whether a computer is still one of the person's, connected or not.
  func isListed(_ key: String) -> Bool {
    savedConnections.contains { $0.id == key }
      || accountComputers.contains { Source.environment($0.id).key == key }
  }
  private func cloud(in organizationID: String?) -> CloudClient {
    #if DEBUG
      if CloudPreview.enabled || CloudPreview.inTests {
        return CloudPreview.client(organizationID: organizationID)
      }
    #endif
    let generation = account.generation
    return CloudClient(baseURL: account.apiURL, organizationID: organizationID) {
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
    // What earlier launches left unsent goes out whatever is on screen, chats loaded or not.
    let stops = outboxStops
    Task { await startOutboxes(stops) }
    // With nothing picked yet, the list decides which workspace to load.
    if restoreSelectedWorkspace() {
      if workspacesStale { Task { await refreshWorkspaces() } }
    } else {
      // Moving to another one loads it.
      if await refreshWorkspaces() { return }
      guard account.signedIn, !Task.isCancelled else { return }
    }
    let request = UUID()
    catalogRequest = request
    let identity = cloudIdentity
    let accountURL = account.apiURL
    let accountGeneration = account.generation
    let client = cloud
    var catalog: ArchiveStore?
    do {
      let store = try makeArchive(for: .cloud(catalogID))
      catalog = store
      if hydratedCatalog != identity {
        let cached = try await store.load("catalog").metadata
        guard account.generation == accountGeneration, catalogRequest == request else { return }
        if let cached {
          cloudChats = (try? cached["chats"].decode([CloudChat].self)) ?? []
          Task { await adoptPending(stops) }
          // Computers are the account's; switching workspaces doesn't go back to older ones.
          if environments.isEmpty {
            environments = (try? cached["environments"].decode([RemoteEnvironment].self)) ?? []
          }
        }
        hydratedCatalog = identity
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
      Task { await adoptPending(stops) }
      cloudCatalogProblem = nil
    case .failure(let failure):
      account.recordAuthenticationFailure(failure)
      // Perhaps no longer a member here: the list says so, and which workspace to use instead.
      if (failure as? ClientError)?.code == "access-unavailable",
        await refreshWorkspaces()
      {
        return
      }
      guard catalogRequest == request else { return }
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

  // MARK: Workspaces

  /// The account's workspaces as last listed, those it can open chats in.
  private(set) var accountWorkspaces: [AccountWorkspace] = []
  /// Where cloud chats, repositories and agents come from. Computers are the account's.
  private(set) var selectedWorkspace = AccountWorkspace.personal
  /// Changes with every switch, so what started before leaving a workspace and coming back to it
  /// isn't taken for what is on screen now.
  private(set) var workspaceVisit = UUID()
  /// The account `selectedWorkspace` was settled for.
  @ObservationIgnored private var workspacesAccount: String?
  @ObservationIgnored private var workspacesLoaded: Date?
  private(set) var workspacesProblem: String?
  private static let savedWorkspaceKey = "account.workspace"
  private struct SavedWorkspace: Codable {
    let account: String
    let workspace: AccountWorkspace
  }
  /// What cloud state on this device belongs to: the account, in the selected workspace.
  var cloudIdentity: String? {
    account.archiveIdentity.map {
      AccountWorkspace.identity(account: $0, workspace: selectedWorkspace)
    }
  }
  private var catalogID: String {
    selectedWorkspace.organizationID.map { "__catalog|" + $0 } ?? "__catalog"
  }
  private var workspacesStale: Bool {
    workspacesLoaded.map { Date.now.timeIntervalSince($0) > 300 } ?? true
  }
  /// Takes up the workspace picked last time. False when this account hasn't settled on one.
  @discardableResult private func restoreSelectedWorkspace() -> Bool {
    guard let identity = account.archiveIdentity else { return false }
    if workspacesAccount == identity { return true }
    guard let data = UserDefaults.standard.data(forKey: Self.savedWorkspaceKey),
      let saved = try? JSONDecoder().decode(SavedWorkspace.self, from: data),
      saved.account == identity
    else { return false }
    workspacesAccount = identity
    selectedWorkspace = saved.workspace
    return true
  }
  private func settle(on workspace: AccountWorkspace) {
    guard let identity = account.archiveIdentity else { return }
    workspacesAccount = identity
    selectedWorkspace = workspace
    UserDefaults.standard.set(
      try? JSONEncoder().encode(SavedWorkspace(account: identity, workspace: workspace)),
      forKey: Self.savedWorkspaceKey)
  }
  /// Lists the account's workspaces again. When the selected one can't be opened any more,
  /// moves to another and returns true. A list that didn't load changes nothing.
  @discardableResult func refreshWorkspaces() async -> Bool {
    guard account.signedIn else { return false }
    let generation = account.generation
    restoreSelectedWorkspace()
    let listed: [AccountWorkspace]
    do {
      listed = try await cloud.accountWorkspaces()
    } catch {
      if account.generation == generation {
        account.recordAuthenticationFailure(error)
        workspacesProblem = error.localizedDescription
      }
      return false
    }
    guard account.generation == generation else { return false }
    workspacesProblem = nil
    workspacesLoaded = .now
    accountWorkspaces = listed.filter(\.canOpen)
    // Compared after the request: another workspace may have been picked meanwhile.
    let previous = selectedWorkspace
    let next = AccountWorkspace.choose(from: listed, saved: previous.id)
    if next.id == previous.id {
      settle(on: next)
      return false
    }
    guard await selectWorkspace(next) else { return false }
    // The personal space moving into a workspace of its own isn't a loss to report.
    if !previous.isPersonal {
      let name = account.displayName
      error =
        "You can’t open \(previous.title(accountName: name)) any more. Showing \(next.title(accountName: name))."
    }
    return true
  }
  /// Works in another workspace: its cloud chats replace this one's. Computers stay connected.
  /// False when it couldn't leave the one it is in.
  @discardableResult func selectWorkspace(_ next: AccountWorkspace) async -> Bool {
    guard account.signedIn else { return false }
    guard next.id != selectedWorkspace.id else { return true }
    if case .cloud = source {
      // Leaving the chat keeps its draft; it belongs to the workspace being left.
      do { try Vault.write(nil, key: "last-workspace") } catch {
        self.error = error.localizedDescription
        return false
      }
      leaveFocus()
    }
    workspaceVisit = UUID()
    catalogRequest = UUID()
    hydratedCatalog = nil
    cloudChats = []
    pendingCloudActions = [:]
    cloudRequestsBusy = []
    cloudCatalogProblem = nil
    settle(on: next)
    for place in places.values { place.pullRequests.cloudChanged() }
    noPullRequests.cloudChanged()
    await refreshCloud(reportErrors: false)
    return true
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
    guard chat.canArchive || (action != .archive && action != .unarchive) else {
      error =
        "Only the person who created this chat can \(action == .archive ? "archive" : "restore") it."
      return false
    }
    guard cloudRequestsBusy.insert(chat.workspaceId).inserted else { return false }
    let generation = account.generation
    let client = cloud
    let identity = cloudIdentity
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
          leaveFocus()
        }
      }
      _ = try await client.control(
        workspaceID: chat.workspaceId, action: action, commandID: intent.id)
      guard account.generation == generation else { return false }
      try Vault.write(nil, key: key)
      pendingCloudActions.removeValue(forKey: chat.workspaceId)
      guard cloudIdentity == identity else { return false }
      await refreshCloud()
      guard account.generation == generation, cloudIdentity == identity else { return false }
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
  /// `provisional` and `prompt` describe a chat that was just created, so it opens on its first
  /// message at once.
  func openCloud(
    workspaceID: String, sessionID: String, provisional: SessionRow? = nil, prompt: String = "",
    repository: String? = nil, agent: String? = nil
  ) {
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
      provisionalCloudSession = provisional
      if let launch = Self.launchMessage(prompt, sessionID: sessionID) {
        launchMessages[sessionID] = launch
      }
      let chat = cloudChats.first { $0.workspaceId == workspaceID }
      // Also a chat started elsewhere, or before the app was last closed.
      if launches[sessionID] == nil,
        provisional != nil
          || ["queued", "provisioning", "setup", "failed"].contains(chat?.state ?? "")
      {
        launches[sessionID] = CloudLaunch(
          workspaceID: workspaceID, repository: repository ?? chat?.repositoryName, agent: agent)
      }
      // Only someone who can continue the chat may wake its computer; its history reads without.
      focus(on: .cloud(workspaceID), sessionID: sessionID, waking: chat?.isViewOnly != true)
      if launches[sessionID] != nil { followLaunch(sessionID) }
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
    selectSession(
      SessionRow(
        id: chat.sessionID, projectId: chat.projectId, title: chat.title, providerId: "",
        model: "", worktreeId: nil))
  }
  func openEnvironment(_ environment: RemoteEnvironment) {
    focus(on: .environment(environment.id))
  }
  func deviceProof() throws -> DeviceProof {
    let key = try Vault.read("dpop-key") ?? DeviceProof.generateKey()
    try Vault.write(key, key: "dpop-key")
    return try DeviceProof(rawKey: key)
  }
  func openRemote(_ connection: RemoteConnection) {
    do { focus(on: .remote(try connection.validated())) } catch {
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
      letGo(of: connection.id)
      #if os(iOS)
        homeWidgets.forget(connection.id)
      #endif
      if let target = connection.ssh?.target {
        Task { await SSHSessionPool.shared.close(target) }
      }
    } catch { self.error = error.localizedDescription }
  }
  /// Takes a computer off the list. `fromAccount` also ends its link to the account, for every
  /// device; without it a paired computer that is linked too stays listed through the account.
  /// Nothing changes here unless the account let go of it.
  @discardableResult
  func removeComputer(_ reference: ComputerReference, fromAccount: Bool) async -> Bool {
    let connection = savedConnection(reference)
    var linked: String?
    if case .account(let id) = reference {
      linked = id
    } else if fromAccount, let connection {
      linked = accountEnvironment(for: connection)?.id
    }
    if let linked {
      let generation = account.generation
      do {
        try await cloud.unlinkEnvironment(linked)
        guard account.generation == generation else { return false }
      } catch {
        account.recordAuthenticationFailure(error)
        self.error = error.localizedDescription
        return false
      }
      environments.removeAll { $0.id == linked }
      if let data = try? Vault.read("last-workspace"),
        let location = try? JSONDecoder().decode(WorkspaceLocation.self, from: data),
        location.kind == .environment, location.id == linked
      {
        try? Vault.write(nil, key: "last-workspace")
      }
      letGo(of: Source.environment(linked).key)
      #if os(iOS)
        homeWidgets.forget(Source.environment(linked).key)
      #endif
      // Also replaces a list that was being fetched while the computer was still on it.
      Task { await refreshCloud() }
    }
    if let connection { forgetComputer(connection) }
    return true
  }
  /// Joins an older entry of a computer into its current one, which keeps its own pairing and
  /// chats. The older one goes everywhere it was listed, or it would come back from the account.
  @discardableResult
  func mergeComputer(_ old: ComputerReference, into current: ComputerReference) async -> Bool {
    guard old != current else { return false }
    let name = name(of: old)
    let wasInFocus = focused != nil && focused === places[old.key]
    guard await removeComputer(old, fromAccount: true) else { return false }
    if let kept = savedConnection(current) {
      if ComputerName.known(kept.label) == nil, ComputerName.known(name) != nil {
        renameComputer(kept, label: name)
      }
      if wasInFocus { openRemote(kept) }
    } else if wasInFocus, case .account(let id) = current {
      focus(on: .environment(id))
    }
    return true
  }
  func renameComputer(_ connection: RemoteConnection, label: String) {
    do {
      var updated = connection
      updated.label = label.trimmingCharacters(in: .whitespacesAndNewlines)
      let profiles = savedConnections.map { $0.id == connection.id ? updated : $0 }
      try Vault.write(JSONEncoder().encode(profiles), key: "computers")
      savedConnections = profiles
      computer(for: connection)?.update(.remote(updated))
    } catch { self.error = error.localizedDescription }
  }
  /// Opens an invitation. `ssh` records how the link was obtained; with `tunnel` set, a
  /// loopback invitation is reached through an SSH port forward.
  /// `allowLoopback` is for pairing the computer this app runs on.
  func pair(
    _ value: String, certificatePin: String? = nil, ssh: SSHAccess? = nil,
    allowLoopback: Bool = false, label: String? = nil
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
        address: address, token: "", label: label ?? ssh?.target.host,
        pairingLink: value, ssh: ssh)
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
      location = WorkspaceLocation(kind: .cloud, id: id, account: cloudIdentity)
    case .environment(let id):
      location = WorkspaceLocation(kind: .environment, id: id, account: account.archiveIdentity)
    }
    try Vault.write(JSONEncoder().encode(location), key: "last-workspace")
  }
  /// Brings a computer or cloud workspace into focus, opening it if it isn't open yet, and one
  /// of its chats when asked.
  private func focus(on source: Source, sessionID: String? = nil, waking: Bool = false) {
    var source = source
    // One computer, one connection: a paired one also goes through the account by itself.
    if case .environment(let id) = source,
      let paired = savedConnections.first(where: { $0.environmentID == id }),
      let connection = try? paired.validated()
    {
      source = .remote(connection)
    }
    leaveChat()
    let place = place(for: source)
    selection = UUID()
    focused?.note { $0.eager = false }
    place.note { $0.eager = true }
    focused = place
    if !source.isCloud { home = place }
    prunePlaces()
    openingSessionID = sessionID
    if waking, !place.connected {
      // Also when an attempt that wouldn't wake it is under way.
      place.wakesCloud = true
      place.reopen()
    } else {
      place.open()
    }
    if place.rpc != nil { broughtIntoFocus(place) }
    if let sessionID { showSavedChat(sessionID) }
    if place.connected { Task { await connectionReady(place) } }
  }
  private func broughtIntoFocus(_ place: ComputerConnection) {
    place.attachStores(pullRequests: !place.source.isCloud || home == nil)
    if ProcessInfo.processInfo.arguments.contains("--rpc-fixture") { return }
    do { try rememberWorkspace(place.source) } catch { self.error = error.localizedDescription }
  }
  private func place(for source: Source) -> ComputerConnection {
    if let place = places[source.key] {
      place.update(source)
      return place
    }
    let place = ComputerConnection(source, in: self)
    let (foreground, networkAvailable) = (foreground, networkAvailable)
    place.note {
      $0.eager = false
      if !foreground { $0.leftForeground() }
      _ = $0.networkChanged(available: networkAvailable)
    }
    places[source.key] = place
    return place
  }
  /// Connects every saved computer, so each one's chats are live and open at once.
  private func connectSavedComputers() {
    prunePlaces()
    for connection in savedConnections where places[connection.id] == nil {
      guard let connection = try? connection.validated() else { continue }
      place(for: .remote(connection)).open()
    }
  }
  /// Lets go of places that are neither in use nor saved.
  private func prunePlaces() {
    let saved = Set(savedConnections.map(\.id))
    for (key, place) in places where place !== focused && place !== home && !saved.contains(key) {
      place.close()
      places[key] = nil
    }
  }
  /// Closes a computer that is no longer listed, in focus or not.
  private func letGo(of key: String) {
    if let place = places[key] {
      if place === focused { leaveFocus() } else if place === home { home = nil }
    }
    prunePlaces()
  }
  /// Nothing is in focus any more; another connected computer takes over if there is one.
  private func leaveFocus() {
    guard let place = focused else { return }
    leaveChat()
    selection = UUID()
    focused = nil
    if home === place { home = nil }
    place.close()
    prunePlaces()
    if let next = home ?? listed.first(where: \.connected) { focus(on: next.source) }
  }
  /// Puts the chat on screen away, keeping what was typed.
  func leaveChat() {
    persistDraft(immediate: true)
    if let session = selectedSession { drafts[session.id] = draft }
    sessionActivity.restart()
    stopFollowingRuns()
    hydrationTask?.cancel()
    finishCheckpoint()
    timelineTask?.cancel()
    transcriptCoalesceTask?.cancel()
    transcriptCoalesceTask = nil
    transcriptProjectionPending = false
    openingTranscript = false
    loadingEarlier = false
    openingSessionID = nil
    if let archive { Task { await archive.releaseMemory() } }
    attachments = []
    outbox = []
    sent = []
    cloudRows = []
    clearQueue()
    historyTask?.cancel()
    loadingHistory = false
    restoringChats = []
    selectedSession = nil
    selectedProject = nil
    transcript = Transcript()
  }
  /// Shows a chat from what is saved on this device while its computer answers.
  private func showSavedChat(_ sessionID: String) {
    // A freshly launched cloud chat: show the conversation immediately and let the computer
    // finish booting in the background, the way desktop drops straight into the thread. What is
    // written meanwhile waits, and the transcript replaces this once the runtime connects.
    if let provisional = provisionalCloudSession, provisional.id == sessionID {
      provisionalCloudSession = nil
      selectSession(provisional)
      return
    }
    provisionalCloudSession = nil
    if let known = sessions.first(where: { $0.id == sessionID }) {
      selectSession(known)
      return
    }
    guard let archive else { return }
    let current = selection
    Task {
      guard let saved = try? await archive.load(sessionID).metadata,
        let session = try? saved.decode(SessionRow.self), current == selection,
        selectedSession == nil, openingSessionID == sessionID
      else { return }
      selectSession(session)
    }
  }
  /// A connection came up. The chat on screen comes first; the lists load after it.
  func connectionOpened(_ place: ComputerConnection) async {
    guard place === focused else {
      if !place.source.isCloud { place.attachStores(pullRequests: place === home) }
      return
    }
    broughtIntoFocus(place)
    guard let open = selectedSession, sessionReady else { return }
    subscribe(open.id)
  }
  /// A connection has its lists: the chat that was asked for, or open before, is checked and
  /// followed. Opening the app or a computer without one lands on the chat list.
  func connectionReady(_ place: ComputerConnection) async {
    #if os(iOS)
      progress.connected(place)
      homeWidgets.connected(place)
    #endif
    guard place === focused, let client = place.rpc else { return }
    guard let sessionID = selectedSession?.id ?? openingSessionID else {
      if selectedProject == nil { selectedProject = projects.first }
      return
    }
    let current = selection
    do {
      let session =
        try await client.canonical
        ? CanonicalWorkspace(client).session(id: sessionID)
        : client.call("session.get", ["sessionId": .string(sessionID)]).decode(SessionRow.self)
      guard session.id == sessionID else {
        throw ClientError(
          "The computer returned a different chat. Reconnect to reload its catalog.")
      }
      guard current == selection, rpc === client,
        selectedSession == nil || selectedSession?.id == sessionID
      else { return }
      openingSessionID = nil
      selectedProject = projects.first { $0.id == session.projectId } ?? selectedProject
      selectSession(session)
      ZuseTrace.log("connect", "chat \(sessionID) is on its computer")
    } catch let failure as ClientError where failure.code == "SessionNotFoundError" {
      guard current == selection, rpc === client,
        selectedSession == nil || selectedSession?.id == sessionID
      else { return }
      // A cloud computer that is starting doesn't list its chats yet, and a session added to one
      // is there once its first message is. Either way the chat stays on screen.
      if place.source.isCloud, let open = selectedSession {
        openingSessionID = nil
        selectSession(open)
        return
      }
      try? await archive?.saveMetadata(.null, sessionID: "__last-session")
      leaveChat()
      connectionProblem =
        "The previous chat is no longer on this computer. Choose another chat or create one."
      selectedProject = projects.first
    } catch {
      // The connection itself failing is handled where it fails.
      if current == selection, rpc === client { self.error = error.localizedDescription }
    }
  }
  func connectionLost(_ place: ComputerConnection, error: Error) {
    account.recordAuthenticationFailure(error)
    if place === focused { stopFollowingRuns() }
  }
  /// A computer's lists changed: the open chat follows its new title or model.
  func listsChanged(_ place: ComputerConnection, chats: [JSONValue]) {
    guard place === focused else { return }
    if !startedSessions.isEmpty {
      let listed = Set(chats.compactMap { $0["id"].string })
      startedSessions.removeAll { listed.contains($0.id) }
    }
    if let open = selectedSession,
      let chat = chats.first(where: { $0["id"].string == open.id }),
      let saved = CanonicalWorkspace.session(chat)
    {
      // Where the server keeps the settings, the computer's row only follows them.
      let config = conversation.settings?.settings ?? chat["config"]
      if source?.isCloud == true { cloudChoices.settle(chat: open.id, config: config) }
      showSettings(config, of: open)
      let row = withCloudChoice(saved)
      guard row != open, !row.title.isEmpty else { return followProject() }
      selectedSession = row
    }
    followProject()
  }
  private func followProject() {
    if let project = selectedProject {
      let fresh = projects.first { $0.id == project.id }
      if fresh != project { selectedProject = fresh }
    }
  }
  private func gitKey(_ session: SessionRow) -> String {
    selection.uuidString + ":" + account.generation.uuidString + ":" + (operationScope ?? "offline")
      + ":" + session.projectId + ":" + (session.worktreeId ?? "main")
  }
  func gitState(for session: SessionRow) -> JSONValue { gitStates[gitKey(session)] ?? .null }
  func requestGitState(_ session: SessionRow, refresh: Bool = false) {
    guard connectionState == "Connected", rpc != nil, computer(with: session) === focused else {
      return
    }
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
  /// Reads every computer's lists again.
  func refreshSessionCatalog() async {
    let reads = listed.map { place in
      Task {
        do { try await place.refreshLists() } catch {
          guard place.connected else { return }
          place.listProblem = "Some project chats could not be loaded. Pull to refresh."
        }
      }
    }
    for read in reads { await read.value }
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
    let computer = computer(with: session) ?? focused
    guard let computer, let rpc = computer.rpc, computer.connected, await rpc.canonical else {
      error = "Connect to \(computer?.displayName ?? "this computer") to restore this chat."
      return false
    }
    guard restoringChats.insert(session.id).inserted else { return false }
    defer { restoringChats.remove(session.id) }
    do {
      try await CanonicalWorkspace(rpc).setArchived(chatID: session.id, archived: false)
      computer.archivedSessions.removeAll { $0.id == session.id }
      if !computer.sessions.contains(where: { $0.id == session.id }) {
        computer.sessions.append(session)
      }
      try? await computer.refreshLists()
      return true
    } catch {
      self.error = error.localizedDescription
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
    // A cloud computer refuses this; its whole chat is archived through the cloud.
    let session = chat(of: session)
    if let open = openCloudChat, open.sessionID == session.id {
      return await controlCloud(open, action: .archive)
    }
    let computer = computer(with: session) ?? focused
    guard let computer, let rpc = computer.rpc, computer.connected, await rpc.canonical else {
      error = "Connect to \(computer?.displayName ?? "this computer") to archive this chat."
      return false
    }
    guard restoringChats.insert(session.id).inserted else { return false }
    defer { restoringChats.remove(session.id) }
    do {
      try await CanonicalWorkspace(rpc).setArchived(chatID: session.id, archived: true)
      computer.sessions.removeAll { $0.id == session.id }
      if !computer.archivedSessions.contains(where: { $0.id == session.id }) {
        computer.archivedSessions.append(session)
      }
      try? await computer.refreshLists()
      return true
    } catch {
      self.error = error.localizedDescription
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
    // A chat on another computer brings that computer into focus.
    if let computer = computer(with: session), computer !== focused {
      focus(on: computer.source)
    }
    openingSessionID = nil
    persistDraft(immediate: true)
    if let old = selectedSession {
      drafts[old.id] = draft
      keepSessionPage(old.id)
    }
    timelineTask?.cancel()
    hydrationTask?.cancel()
    finishCheckpoint()
    heartbeatTask?.cancel()
    runtimeExpiryTask?.cancel()
    sessionActivity.restart()
    let generation = sessionGeneration
    let sameSession = selectedSession?.id == session.id
    selectedSession = withCloudChoice(session)
    selectedProject = projects.first { $0.id == session.projectId } ?? selectedProject
    if !sameSession {
      transcript = Transcript()
      draft = drafts[session.id] ?? ""
      outbox = []
      sent = []
      cloudRows = []
      attachments = []
      clearQueue()
    }
    holdTranscript(for: session.id)
    hydrationTask = Task {
      do {
        guard let archive else {
          throw ClientError("Reconnect to restore this chat's local storage.")
        }
        if case .cloud(let workspaceID) = source {
          _ = await adoptPending(session.id, in: workspaceID, archive: archive)
        }
        let record = try await archive.load(session.id)
        guard generation == sessionGeneration, !Task.isCancelled else { return }
        if !sameSession {
          // What this chat showed a moment ago is newer than what was last saved.
          if liveCanonical.isEmpty { transcript = Transcript(cached: record.messages) }
          draft = record.draft
        }
        outbox = record.pending
        // What didn't get through before waits where it can be retried.
        sent.removeAll { message in record.pending.contains { $0.id == message.id } }
        followUps.removeAll { message in record.pending.contains { $0.id == message.id } }
        attachments = record.attachments ?? []
        cloudRows = record.outbox ?? []
        sessionActivity.restored(generation: generation)
        loadCloudHistory(session.id, generation: generation)
        if case .cloud(let workspaceID) = source {
          let stops = outboxStops
          Task {
            guard stops == outboxStops else { return }
            await (try? await messageOutbox(workspaceID, archive: archive))?.start()
            await outboxChanged(.changed(sessionID: session.id), in: workspaceID)
          }
        }
        followQueue(session.id, generation: generation)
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
    sessionPages = [:]
    launchMessages = [:]
    launches = [:]
    launchTask?.cancel()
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
    // A cloud computer that is still starting has none of the chat yet; what is saved here stays.
    if liveCanonical.isEmpty, source?.isCloud == true, !transcript.messages.isEmpty { return }
    historyTask?.cancel()
    transcript.replaceCanonical(
      liveCanonical.messages(sessionID: sessionID), interactions: liveCanonical.interactions)
    if launchMessages[sessionID] != nil, transcript.messages.contains(where: { $0.role == "user" })
    {
      launchMessages[sessionID] = nil
    }
    settleSent()
    checkpointTranscript()
  }
  /// Brings a cloud chat up to date from what the cloud keeps of it, while its computer wakes.
  private func loadCloudHistory(_ sessionID: String, generation: UUID) {
    historyTask?.cancel()
    loadingHistory = false
    guard case .cloud(let workspaceID) = source, launches[sessionID] == nil else { return }
    loadingHistory = transcript.messages.isEmpty
    historyTask = Task {
      defer { if generation == sessionGeneration { loadingHistory = false } }
      do {
        let latest = try await cloud.history(workspaceID: workspaceID, sessionID: sessionID)
        guard !Task.isCancelled, generation == sessionGeneration, liveCanonical.isEmpty,
          !latest.isEmpty
        else { return }
        let merged = CloudHistory.merge(cached: transcript.messages, latest: latest)
        guard merged != transcript.messages else { return }
        transcript.replaceCanonical(merged, interactions: transcript.interactions)
        settleSent()
        checkpointTranscript()
        ZuseTrace.log("cloud", "showing \(merged.count) saved rows while \(workspaceID) wakes")
      } catch {
        // The computer itself has the chat; this only shows it sooner.
        ZuseTrace.log("cloud", "history of \(workspaceID) unavailable: \(error)")
      }
    }
  }
  /// A sent message the transcript has caught up with is the transcript's to show.
  private func settleSent() {
    guard !sent.isEmpty else { return }
    let arrived = Set(
      transcript.messages.suffix(500).flatMap { [$0.id, $0.content["_entryId"].string ?? ""] })
    sent.removeAll { arrived.contains($0.messageID) }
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
        if !earlier {
          startCanonicalRuntime(sessionID: sessionID, generation: generation)
          followQueue(sessionID, generation: generation)
        }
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
          settleSent()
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
        guard !Task.isCancelled, generation == sessionGeneration, selectedSession?.id == sessionID,
          self.rpc === rpc
        else { return }
        focused?.fail(error)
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
        if connectionState != "Connected", self.rpc === rpc { connectionState = "Connected" }
        if justOpened || !outbox.isEmpty { Task { await flushOutbox() } }
      }
      let now = ContinuousClock.now
      if now - lastTranscriptProjection >= transcriptCoalesceInterval, !ScreenMotion.active {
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
            // A swipe or scroll comes first, unless it goes on and on.
            let held = ContinuousClock.now
            while ScreenMotion.active, ContinuousClock.now - held < .seconds(1) {
              try? await Task.sleep(for: .milliseconds(50))
            }
            guard let self, !Task.isCancelled else { return }
            self.transcriptCoalesceTask = nil
            if self.transcriptProjectionPending {
              self.projectLiveTranscript(sessionID: sessionID, generation: generation)
            }
          }
        }
      }
    }
  }
  /// A fresh connection in place of whatever there is.
  func retry() { focused?.reopen() }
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
    composerEditable && selectedSession != nil && archive != nil && !sending
      && !uploading && !importingAttachment && sharing.here.isEmpty
  }
  var selectedModelOptions: [String: String] {
    get {
      if let reasoning = openChatSettings?.reasoning { return ["reasoning": reasoning] }
      return sessionModelOptions[
        (operationScope ?? "preview") + ":" + (selectedSession?.id ?? "")] ?? [:]
    }
    set {
      sessionModelOptions[(operationScope ?? "preview") + ":" + (selectedSession?.id ?? "")] =
        newValue
      if openChatSettings != nil || isCloudChat, let level = newValue["reasoning"] {
        setReasoning(level)
      }
    }
  }
  private var sessionModelOptions: [String: [String: String]] = [:]
  /// Sends what is in the composer; the id of the message it became, when it was saved.
  @discardableResult func send() async -> String? {
    guard canSend, await AIConsent.shared.request() else { return nil }
    guard canSend, let session = selectedSession, let archive else { return nil }
    draftTask?.cancel()
    let originalDraft = draft
    let submittedAttachments = attachments
    let text = originalDraft.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !text.isEmpty || !attachments.isEmpty else { return nil }
    guard let lease = sessionActivity.begin(.enqueue) else { return nil }
    let generation = lease.generation
    defer { sessionActivity.end(lease) }
    do {
      var row: OutboxRow?
      var pending: PendingMessage?
      if case .cloud(let workspaceID) = source {
        // The message runs with what the chat shows now, whatever is picked while it is sent.
        await settingsChange?.value
        let picked = cloudChoices.picked(chat: session.id)
        let settings = await cloudSettings(of: session)
        guard generation == sessionGeneration else { return nil }
        // An Intern takes what is said while it works into the turn it is on, whatever is
        // picked: changed settings apply from its next turn. Any other chat's message waits.
        let running = transcript.activeTurnID != nil
        let steers = running && internKeepsChat(session.id, threadId: session.threadId)
        row = try OutboxRow(
          workspaceID: workspaceID, sessionID: session.id, text: text,
          attachments: submittedAttachments, settings: settings, pick: picked,
          followUp: running && !steers, steer: steers)
      } else {
        let input: JSONValue? =
          submittedAttachments.isEmpty
          ? nil
          : PendingMessage.input(text: text, attachments: submittedAttachments)
        pending = PendingMessage(
          sessionID: session.id, text: text, input: input, modelOptions: selectedModelOptions,
          followUp: transcript.activeTurnID != nil)
      }
      // Shown before it is saved or sent, so sending feels immediate.
      draft = ""
      attachments = []
      if let row { cloudRows.append(row) }
      if let pending {
        if pending.followUp == true { followUps.append(pending) } else { sent.append(pending) }
      }
      do {
        if let row {
          // Saved first; from here the outbox sends it, whatever happens to this chat's view.
          try await messageOutbox(row.workspaceID, archive: archive).send(row)
        } else if let pending {
          try await archive.enqueue(pending)
        }
      } catch {
        // Back in this chat's composer, ahead of anything typed since, even if another chat is
        // open by now.
        func restored(_ typed: String) -> String {
          typed.isEmpty || typed == originalDraft ? originalDraft : originalDraft + "\n\n" + typed
        }
        if selectedSession?.id == session.id, self.archive === archive {
          cloudRows.removeAll { $0.id == row?.id }
          sent.removeAll { $0.id == pending?.id }
          followUps.removeAll { $0.id == pending?.id }
          draft = restored(draft)
          attachments =
            submittedAttachments + attachments.filter { !submittedAttachments.contains($0) }
          try? await archive.saveComposer(draft, attachments: attachments, sessionID: session.id)
        } else if let saved = try? await archive.load(session.id) {
          let added = (saved.attachments ?? []).filter { !submittedAttachments.contains($0) }
          try? await archive.saveComposer(
            restored(saved.draft), attachments: submittedAttachments + added,
            sessionID: session.id)
        }
        throw error
      }
      guard let pending else {
        // What came back from an earlier message meanwhile is saved with the composer.
        sessionActivity.end(lease)
        if !draft.isEmpty { persistDraft(immediate: true) }
        return row?.id
      }
      guard generation == sessionGeneration else { return pending.messageID }
      let pendingMessages = try await archive.load(session.id).pending
      guard generation == sessionGeneration else { return pending.messageID }
      outbox = pendingMessages
      sessionActivity.end(lease)
      await flushOutbox()
      return pending.messageID
    } catch {
      self.error = error.localizedDescription
      return nil
    }
  }
  func respondToUI(_ message: ChatMessage, text: String) async throws {
    try await AIConsent.shared.require()
    guard sessionReady, let archive, selectedSession?.id == message.sessionId else {
      throw ClientError("Open this chat to respond.")
    }
    let generation = sessionGeneration
    if case .cloud(let workspaceID) = source {
      let row = try OutboxRow(workspaceID: workspaceID, sessionID: message.sessionId, text: text)
      try await messageOutbox(workspaceID, archive: archive).send(row, responseTo: message.id)
      if generation == sessionGeneration { cloudRows.append(row) }
      return
    }
    try await archive.enqueue(
      PendingMessage(sessionID: message.sessionId, text: text), responseTo: message.id)
    guard generation == sessionGeneration else { return }
    let pendingMessages = try await archive.load(message.sessionId).pending
    guard generation == sessionGeneration else { return }
    outbox = pendingMessages
    await flushOutbox()
  }
  /// Whether a local computer's message goes out by itself: one it may already have isn't sent
  /// again without being asked.
  func sendsItself(_ message: PendingMessage) -> Bool {
    message.rejected == nil && message.delivery == .queued
  }
  /// Sends what waits for a local computer.
  func flushOutbox(retryID: String? = nil) async {
    if !AIConsent.shared.allowed {
      // Waiting messages ask once by themselves; a retry always asks.
      let asks =
        retryID != nil || (!AIConsent.shared.declined && outbox.contains(where: sendsItself))
      guard asks, await AIConsent.shared.request() else { return }
    }
    guard !sending, !isCloudChat, connectionState == "Connected", let rpc,
      let session = selectedSession, let archive
    else { return }
    guard let lease = sessionActivity.begin(.send) else { return }
    let generation = lease.generation
    defer { sessionActivity.end(lease) }
    do {
      // A message runs with the settings picked before it was sent.
      await settingsChange?.value
      for message in try await archive.load(session.id).pending {
        guard generation == sessionGeneration else { return }
        let retry = message.id == retryID
        // A refused message holds the queue so later ones cannot overtake it.
        if message.rejected != nil, !retry { break }
        guard retry || sendsItself(message) else { continue }
        guard
          try await deliver(
            message, of: session, via: rpc, archive: archive, generation: generation)
        else { break }
        try await archive.remove(message.id, sessionID: session.id)
        guard generation == sessionGeneration else { return }
        followUps.removeAll { $0.id == message.id }
      }
    } catch {
      if generation == sessionGeneration { self.error = error.localizedDescription }
    }
    if generation == sessionGeneration {
      let pendingMessages = try? await archive.load(session.id).pending
      if generation == sessionGeneration, let pendingMessages {
        outbox = pendingMessages
        // What didn't go through waits where it can be retried or removed.
        sent.removeAll { message in pendingMessages.contains { $0.id == message.id } }
        followUps.removeAll { message in pendingMessages.contains { $0.id == message.id } }
      }
    }
  }
  /// Sends one message to the open chat's local computer. False when it stays here, refused,
  /// which its row says.
  private func deliver(
    _ message: PendingMessage, of session: SessionRow, via rpc: RPCClient, archive: ArchiveStore,
    generation: UUID
  ) async throws -> Bool {
    // Everything that can fail without the message having left comes before it is marked as
    // attempted.
    var command: JSONValue?
    do {
      if await rpc.canonical { command = try await CanonicalWorkspace(rpc).runCommand(message) }
    } catch {
      guard !InternCommands.outcomeUnknown(error) else { throw error }
      try await archive.reject(
        message.id, sessionID: session.id, reason: error.localizedDescription)
      return false
    }
    guard generation == sessionGeneration else { return false }
    // A transcript may have shown it meanwhile.
    guard let attempt = try await archive.markAttempted(message.id, sessionID: session.id) else {
      return true
    }
    if generation == sessionGeneration, message.delivery == .uncertain,
      !sent.contains(where: { $0.id == message.id }), message.followUp != true
    {
      sent.append(message)
    }
    do {
      if let command {
        try await deliver(
          command, chatID: session.id, commandID: "send-" + attempt.messageID,
          via: CanonicalWorkspace(rpc), queued: attempt.followUp == true)
      } else {
        _ = try await rpc.call("messages.send", attempt.payload)
      }
      return true
    } catch {
      guard let failure = error as? ClientError, failure.answered,
        !InternCommands.outcomeUnknown(failure)
      else { throw error }
      try await archive.reject(message.id, sessionID: session.id, reason: failure.message)
      return false
    }
  }
  /// What the open cloud chat's next message runs with; nil when that is the chat's own to say.
  private func cloudSettings(of session: SessionRow) async -> JSONValue? {
    var settings = conversation.settings?.settings
    if settings == nil, let rpc, connectionState == "Connected" {
      settings = try? await chatConfig(session, via: rpc)
    }
    return settings.map { cloudChoices.applied(to: $0, chat: session.id) }
  }
  func removePending(_ message: PendingMessage) async {
    guard let archive, !sending else { return }
    let generation = sessionGeneration
    do {
      try await archive.remove(message.id, sessionID: message.sessionID)
      let pending = try await archive.load(message.sessionID).pending
      if generation == sessionGeneration {
        sent.removeAll { $0.id == message.id }
        followUps.removeAll { $0.id == message.id }
        outbox = pending
      }
    } catch {
      self.error = error.localizedDescription
    }
  }

  // MARK: Cloud outbox

  /// The sender of one cloud workspace's messages, made once and kept until sign-out.
  /// It throws only when this device could not note that the workspace has messages to send.
  private func messageOutbox(
    _ workspaceID: String, archive: ArchiveStore, organizationID: String?? = nil
  ) async throws -> MessageOutbox {
    // Its messages stay in the workspace they were written in, under whoever is signed in now.
    let organizationID = organizationID ?? selectedWorkspace.organizationID
    let stops = outboxStops
    if outboxListed[workspaceID] == nil {
      let account = try makeArchive(for: .cloud("__outbox"))
      outboxListed[workspaceID] = Task {
        try await account.noteOutboxWorkspace(workspaceID, organizationID: organizationID)
      }
    }
    do { try await outboxListed[workspaceID]?.value } catch {
      outboxListed[workspaceID] = nil
      throw error
    }
    guard outboxStops == stops else { throw CancellationError() }
    if let existing = outboxes[workspaceID] { return existing }
    var backoff: [Duration] = [.milliseconds(500), .seconds(1), .seconds(2), .seconds(4), .seconds(5)]
    #if DEBUG
      backoff = CloudPreview.backoff ?? backoff
    #endif
    let outbox = MessageOutbox(
      workspaceID: workspaceID, store: archive,
      transport: { [weak self] in await self?.cloud(in: organizationID).raw($0, $1, body: $2) },
      backoff: backoff,
      notify: { [weak self] event in await self?.outboxChanged(event, in: workspaceID) })
    outboxes[workspaceID] = outbox
    return outbox
  }
  /// Sends what earlier launches left unanswered, whichever chats it belongs to and whether or
  /// not any of them is ever opened.
  private func startOutboxes(_ stops: Int) async {
    guard let listed = try? await makeArchive(for: .cloud("__outbox"), existing: true)
      .outboxWorkspaces()
    else { return }
    for (workspaceID, organization) in listed {
      guard account.signedIn, outboxStops == stops,
        let archive = try? makeArchive(for: .cloud(workspaceID), existing: true),
        let outbox = try? await messageOutbox(
          workspaceID, archive: archive, organizationID: .some(organization.string))
      else { continue }
      await outbox.start()
    }
  }
  /// What an earlier version of the app left unsent in the listed cloud chats goes out under
  /// the ids it had, at launch: no chat needs to be opened for it.
  private func adoptPending(_ stops: Int) async {
    for chat in cloudChats {
      for sessionID in Set([chat.initialSessionId, chat.sessionID])
      where outboxStops == stops && !adopted.contains(chat.workspaceId + "/" + sessionID) {
        guard let archive = try? makeArchive(for: .cloud(chat.workspaceId), existing: true),
          await adoptPending(sessionID, in: chat.workspaceId, archive: archive)
        else { continue }
        adopted.insert(chat.workspaceId + "/" + sessionID)
      }
    }
  }
  /// False while something is still to be carried over: the chat's settings could not be read.
  private func adoptPending(_ sessionID: String, in workspaceID: String, archive: ArchiveStore)
    async -> Bool
  {
    guard let pending = try? await archive.load(sessionID).pending else { return false }
    if pending.isEmpty { return true }
    guard
      let read = try? await cloud.records(
        workspaceID: workspaceID, sessionID: sessionID, since: nil),
      (try? await archive.adoptPending(
        sessionID, workspaceID: workspaceID, settings: CloudSettings(read["settings"])?.settings))
        == true
    else { return false }
    await (try? await messageOutbox(workspaceID, archive: archive))?.start()
    return true
  }
  /// Ends every sender: the account is leaving this device, or (in a test) the app is.
  func stopOutboxes() async {
    queueTask?.cancel()
    outboxStops += 1
    adopted = []
    let stopped = Array(outboxes.values)
    outboxes = [:]
    outboxListed = [:]
    for outbox in stopped {
      for lane in await outbox.stop() { await lane.value }
    }
  }
  private func outboxChanged(_ event: MessageOutbox.Event, in workspaceID: String) async {
    if case .settingsKept(let chat, let sent) = event { return dropPicks(sent, of: chat) }
    guard case .cloud(let open) = source, open == workspaceID, let session = selectedSession
    else { return }
    switch event {
    case .changed(session.id):
      guard let state = await outboxes[workspaceID]?.rows(session.id),
        selectedSession?.id == session.id
      else { return }
      cloudRows = state.rows
      cloudUnanswered = state.unanswered
    case .givenBack(session.id, let messageID, let text, let files):
      // Off the screen before its text is in the composer, so that nobody sends it twice. A
      // refused one's row is back, saying why, with the change that follows.
      cloudRows.removeAll { $0.id == messageID }
      cloudUnanswered.remove(messageID)
      sent.removeAll { $0.messageID == messageID }
      conversation.takeBack(messageID)
      showQueue(conversation.queue)
      // Ahead of anything typed since.
      draft = [text, draft].filter { !$0.isEmpty }.joined(separator: "\n\n")
      attachments = files + attachments.filter { !files.contains($0) }
      persistDraft(immediate: true)
    case .receipt(session.id):
      await refreshCloudQueue(session.id, generation: sessionGeneration)
    default: break
    }
  }
  /// What a cloud message's row says: why it was refused, or that it is still on its way.
  static func status(of row: OutboxRow) -> String {
    if let refusal = row.refusal { return "Not sent · " + refusal.words }
    return row.cancelling != nil ? "Removing…" : "Not delivered yet. Trying again…"
  }
  /// Removes a cloud message this device still holds: a refused one is only its notice; any
  /// other is cancelled.
  func remove(_ row: OutboxRow) async {
    guard row.refusal != nil else {
      return await cancelMessage(row.id, in: row.sessionID, text: row.text)
    }
    guard case .cloud(let workspaceID) = source, let outbox = outboxes[workspaceID] else { return }
    do { try await outbox.dismiss(row.id, sessionID: row.sessionID) } catch {
      self.error = error.localizedDescription
    }
  }
  /// Cancels a message of the open cloud chat, whether or not the server has it yet. The outbox
  /// asks the server until it answers `cancelled`: then the message is gone, or with `toEdit`
  /// its text is back in the composer. A message that already started stays as it is.
  func cancelMessage(
    _ messageID: String, in sessionID: String, text: String, toEdit: Bool = false
  ) async {
    guard case .cloud(let workspaceID) = source, let archive else { return }
    // A message this device has no row for comes back with the files its record names.
    let files: [JSONValue] =
      toEdit
      ? (conversation.record(messageID)?.paths ?? []).map { .object(["path": .string($0)]) } : []
    do {
      try await messageOutbox(workspaceID, archive: archive).cancel(
        messageID, sessionID: sessionID, text: text, attachments: files, toEdit: toEdit)
    } catch { self.error = error.localizedDescription }
  }
  /// Whether the server's records of the open chat have this message.
  func hasRecord(_ messageID: String) -> Bool { conversation.record(messageID) != nil }
  /// Whether a waiting message can come back into the composer whole: a phone's composer holds
  /// only files that are on the chat's computer.
  func canRewrite(_ message: QueuedMessage) -> Bool {
    guard isCloudChat, let record = conversation.record(message.id) else { return message.files == 0 }
    return record.files == record.paths.count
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
      if let message = creation.initialMessage(sessionID: session.id), let archive {
        let key = "initial:" + creation.operationID
        let record = try await archive.load(session.id)
        if record.responses?[key] == nil {
          try await archive.enqueue(message, responseTo: key)
        }
      }
    } else {
      let response = try await rpc.call("chat.create", creation.payload)
      session = try response["initialSession"].decode(SessionRow.self)
    }
    guard generation == selection, !Task.isCancelled else { throw CancellationError() }
    selectedProject = projects.first { $0.id == session.projectId }
    try? await focused?.refreshLists()
    guard generation == selection, !Task.isCancelled else { throw CancellationError() }
    // The new chat goes on screen even when its page closes before this selection is seen.
    requestedSessionID = session.id
    selectSession(session)
  }
  // MARK: Sessions

  /// The chat a session belongs to: itself, unless it was added to another.
  func chat(of session: SessionRow) -> SessionRow {
    guard let thread = session.threadId else { return session }
    if let chat = listedSessions.first(where: { $0.id == thread }) { return chat }
    if source?.isCloud == true {
      guard let chat = openCloudChat, chat.sessionID != session.id else { return session }
      return sessions.first { $0.id == chat.sessionID }
        ?? SessionRow(
          id: chat.sessionID, projectId: chat.projectId, title: chat.title,
          providerId: session.providerId, model: session.model, worktreeId: nil)
    }
    return listedArchivedSessions.first { $0.id == thread }
      ?? SessionRow(
        id: thread, projectId: session.projectId, title: session.title,
        providerId: session.providerId, model: session.model, worktreeId: nil)
  }
  /// The chat whose session is open.
  var selectedChat: SessionRow? { selectedSession.map(chat) }
  /// The sessions added to a chat, oldest first.
  func addedSessions(to chat: SessionRow) -> [SessionRow] {
    if source?.isCloud == true {
      guard openCloudChat?.sessionID == chat.id else { return [] }
      let known = focused?.addedSessions.filter { $0.id != chat.id } ?? []
      return known
        + startedSessions.filter { session in
          session.threadId == chat.id && !known.contains { $0.id == session.id }
        }
    }
    return (computer(with: chat) ?? focused)?.addedSessions.filter { $0.threadId == chat.id } ?? []
  }
  /// Whether `addedSessions` is all there is, rather than what is known so far. A cloud computer
  /// only learns of a session with its first message.
  func knowsAllSessions(of chat: SessionRow) -> Bool {
    guard source?.isCloud != true, let computer = computer(with: chat) else { return false }
    return computer.connected && computer.sessions.contains { $0.id == chat.id }
  }
  /// Cloud sessions started here that their computer hasn't listed yet.
  private var startedSessions: [SessionRow] = []
  /// Adds a session to the open chat: a fresh conversation in the same checkout.
  func createSession(in chat: SessionRow) async throws -> SessionRow {
    guard let rpc, connectionState == "Connected", await rpc.canonical else {
      throw ClientError("Reconnect before starting a session.")
    }
    guard case .cloud(let workspaceID) = source else {
      let place = focused
      let session = try await CanonicalWorkspace(rpc).createSession(chatID: chat.id)
      if let place, !place.addedSessions.contains(where: { $0.id == session.id }) {
        place.addedSessions.append(session)
      }
      return session
    }
    let id = UUID().uuidString.lowercased()
    try await cloud.submitTaskCommand(
      workspaceID: workspaceID,
      request: CloudTaskCommands.createSession(commandID: UUID().uuidString, sessionID: id))
    // Its first message runs what it shows: the chat's settings, with what is picked for the next.
    let parent = sessions.first { $0.id == chat.id } ?? chat
    cloudChoices.inherit(from: chat.id, to: id)
    let session = withCloudChoice(
      SessionRow(
        id: id, projectId: chat.projectId, title: "New chat", providerId: parent.providerId,
        model: parent.model, worktreeId: nil, threadId: chat.id))
    startedSessions.append(session)
    return session
  }
  private func chatConfig(_ session: SessionRow, via rpc: RPCClient) async throws -> JSONValue {
    if source?.isCloud == true, selectedSession?.id == session.id,
      let kept = conversation.settings?.settings
    {
      return kept
    }
    return try await CanonicalWorkspace(rpc).chatConfig(
      chatID: session.id, addedTo: source?.isCloud == true ? chat(of: session).id : nil)
  }
  /// What a session showed last, for its page while another one is in front.
  private(set) var sessionPages: [String: [ChatMessage]] = [:]
  func keepSessionPage(_ id: String) {
    if sessionPages.count > 8 {
      // This chat's pages may be on screen; the others' can go.
      let open = selectedChat.map { [$0.id] + addedSessions(to: $0).map(\.id) } ?? []
      sessionPages = sessionPages.filter { open.contains($0.key) }
    }
    if !transcript.messages.isEmpty { sessionPages[id] = transcript.messages }
  }
  func loadSessionPage(_ id: String) async {
    guard sessionPages[id] == nil, let archive,
      let messages = try? await archive.load(id).messages, !messages.isEmpty,
      sessionPages[id] == nil, self.archive === archive
    else { return }
    sessionPages[id] = Transcript(cached: messages).messages
  }

  /// Changes what the open chat's next message runs on: another model, or another agent. A turn
  /// under way keeps its own. `levels` are the model's reasoning levels, when known.
  func setModel(_ model: String, agent: String, levels: [String]?) {
    changeSettings { await $0.changeModel(model, agent: agent, levels: levels) }
  }
  /// Settings change one after another: each builds on the config the last one left.
  @discardableResult
  private func changeSettings(_ change: @escaping (WorkspaceModel) async -> Void) -> Task<
    Void, Never
  > {
    let last = settingsChange
    let task = Task {
      await last?.value
      await change(self)
    }
    settingsChange = task
    return task
  }
  @ObservationIgnored private var settingsChange: Task<Void, Never>?
  /// Shows a chat's saved config, with what is picked for its next message.
  private func showSettings(_ saved: JSONValue, of session: SessionRow) {
    guard case .object = saved, selectedSession?.id == session.id else { return }
    let saved = conversation.settings?.settings ?? saved
    let config =
      source?.isCloud == true ? cloudChoices.applied(to: saved, chat: session.id) : saved
    let settings = ChatSettings(
      chat: session.id, access: AccessLevel.sandbox(config["sandbox"].string ?? AccessLevel.ask),
      reasoning: config["reasoning"].string, account: config.account)
    if settings != chatSettings { chatSettings = settings }
  }
  func loadChatSettings() async {
    guard let session = selectedSession else { return }
    if isCloudChat, let kept = conversation.settings?.settings {
      return showSettings(kept, of: session)
    }
    guard let rpc, await rpc.canonical, let config = try? await chatConfig(session, via: rpc)
    else { return }
    showSettings(config, of: session)
  }
  /// Changes the open chat's reasoning level; the next message runs with it.
  func setReasoning(_ level: String) {
    guard let session = selectedSession else { return }
    if openChatSettings != nil { chatSettings?.reasoning = level }
    if isCloudChat {
      changeSettings { workspace in
        guard workspace.selectedSession?.id == session.id else { return }
        // Just opened, they may still be on their way: the pick stands over what they turn out to be.
        workspace.cloudChoices.pick(
          reasoning: level, chat: session.id, config: workspace.conversation.settings?.settings)
        await workspace.loadChatSettings()
      }
      return
    }
    guard let rpc else { return }
    changeSettings { workspace in
      guard workspace.rpc === rpc, await rpc.canonical, workspace.connectionState == "Connected"
      else { return await workspace.loadChatSettings() }
      do {
        try await CanonicalWorkspace(rpc).setReasoning(chatID: session.id, level: level)
      } catch { workspace.error = error.localizedDescription }
      await workspace.loadChatSettings()
    }
  }
  /// The accounts the open chat's agents can run on.
  var chatLogins: [AgentLogin] {
    #if DEBUG
      if ProcessInfo.processInfo.arguments.contains("--native-preview") {
        return Self.previewLogins
      }
    #endif
    return isCloudChat ? chatModelLogins : focused?.agentLogins ?? []
  }
  /// The account picked in the open chat.
  var chatAccount: String? {
    openChatSettings?.account
      ?? (isCloudChat ? selectedSession.flatMap { cloudChoices.account(chat: $0.id) } : nil)
  }
  /// Moves the open chat to another account; the next message runs on it.
  func setAccount(_ login: AgentLogin) {
    guard let session = selectedSession else { return }
    if openChatSettings != nil { chatSettings?.account = login.id }
    if isCloudChat {
      changeSettings { workspace in
        guard workspace.selectedSession?.id == session.id else { return }
        workspace.cloudChoices.pick(
          account: login.id, of: login.agent, chat: session.id,
          config: workspace.conversation.settings?.settings)
        await workspace.loadChatSettings()
      }
      return
    }
    guard let rpc else { return }
    changeSettings { workspace in
      guard workspace.rpc === rpc, await rpc.canonical, workspace.connectionState == "Connected"
      else { return await workspace.loadChatSettings() }
      do {
        try await CanonicalWorkspace(rpc).setAccount(chatID: session.id, account: login.id)
      } catch { workspace.error = error.localizedDescription }
      await workspace.loadChatSettings()
    }
  }
  private func changeModel(_ model: String, agent: String, levels: [String]?) async {
    if isCloudChat { return await changeCloudModel(model, agent: agent, levels: levels) }
    guard sessionReady, let session = selectedSession, let rpc, connectionState == "Connected"
    else { return }
    let generation = sessionGeneration
    do {
      if await rpc.canonical {
        let updated = try await CanonicalWorkspace(rpc).setModel(
          chatID: session.id, harness: agent, model: model, levels: levels)
        guard generation == sessionGeneration else { return }
        selectedSession = updated
        sessions = sessions.map { $0.id == updated.id ? updated : $0 }
        await loadChatSettings()
        return
      }
      guard agent == session.providerId, transcript.activeTurnID == nil else { return }
      _ = try await rpc.call(
        "session.setModel", ["sessionId": .string(session.id), "model": .string(model)])
      let updated = try await rpc.call("session.get", ["sessionId": .string(session.id)]).decode(
        SessionRow.self)
      guard generation == sessionGeneration else { return }
      selectedSession = updated
      sessions = sessions.map { $0.id == updated.id ? updated : $0 }
    } catch { if generation == sessionGeneration { self.error = error.localizedDescription } }
  }
  /// The pick is this device's until the chat's next message carries it, so its computer isn't
  /// needed.
  private func changeCloudModel(_ model: String, agent: String, levels: [String]?) async {
    guard let session = selectedSession else { return }
    // Just opened, they may still be on their way: the pick stands over what they turn out to be.
    let config = conversation.settings?.settings
    let reasoning =
      config.map { cloudChoices.applied(to: $0, chat: session.id)["reasoning"].string }
      ?? cloudChoices.reasoning(chat: session.id)
    cloudChoices.pick(
      .harness, agent, chat: session.id, saved: config.map { $0["harness"].string ?? "" })
    cloudChoices.pick(
      .model, model, chat: session.id, saved: config.map { $0["model"].string ?? "" })
    // The level stays where the new model has it. The saved model has its saved one.
    let back = agent == config?["harness"].string && model == config?["model"].string
    let kept = reasoning.flatMap { levels?.contains($0) == true ? $0 : nil }
    cloudChoices.pick(reasoning: back ? nil : kept, chat: session.id, config: config)
    selectedSession = session.with(providerId: agent, model: model)
    if let config { showSettings(config, of: session) }
  }
  /// The models the open cloud chat can run, as the cloud lists them, awake or asleep.
  private(set) var chatModels: [ModelProvider] = []
  /// The connected accounts that pay for them.
  private var chatModelLogins: [AgentLogin] = []
  /// Why they can't be listed right now, when they can't.
  private(set) var chatModelsProblem: String?
  @ObservationIgnored private var chatModelsOf: String?
  @ObservationIgnored private var chatModelsTask: Task<Void, Never>?
  /// Reads them again: an agent or an account may have been connected since.
  func refreshChatModels() {
    if !isCloudChat { focused?.refreshLogins() }
    guard case .cloud(let workspaceID) = source, chatModelsTask == nil else { return }
    let client = cloud
    chatModelsTask = Task {
      let listed = try? await client.models(workspaceID: workspaceID)
      guard !Task.isCancelled else { return }
      chatModelsTask = nil
      guard case .cloud(workspaceID) = source else { return }
      if let listed {
        chatModelsOf = workspaceID
        chatModelsProblem = nil
        if chatModels != listed.agents { chatModels = listed.agents }
        if chatModelLogins != listed.logins { chatModelLogins = listed.logins }
      } else if chatModelsOf != workspaceID {
        chatModelsProblem = "Couldn’t load this chat’s models."
      }
    }
  }
  /// The current access level of a chat, or nil when the engine doesn't support per-chat access.
  func currentAccess(for session: SessionRow) async -> String? {
    guard let rpc, await rpc.canonical else { return nil }
    do {
      var config = try await chatConfig(session, via: rpc)
      if source?.isCloud == true { config = cloudChoices.applied(to: config, chat: session.id) }
      return AccessLevel.sandbox(config["sandbox"].string ?? AccessLevel.ask)
    } catch { return nil }
  }
  /// Changes a chat's access level; the next message runs under it.
  func setAccess(_ level: String, for session: SessionRow) async {
    if chatSettings?.chat == session.id { chatSettings?.access = level }
    await changeSettings { await $0.changeAccess(level, for: session) }.value
  }
  private func changeAccess(_ level: String, for session: SessionRow) async {
    guard let rpc, await rpc.canonical, connectionState == "Connected" else { return }
    do {
      if source?.isCloud == true {
        let config = try await chatConfig(session, via: rpc)
        cloudChoices.pick(
          .sandbox, AccessLevel.sandbox(level), chat: session.id,
          saved: config["sandbox"].string ?? "")
        return
      }
      try await CanonicalWorkspace(rpc).setAccess(chatID: session.id, level: level)
    } catch {
      self.error = error.localizedDescription
      await loadChatSettings()
    }
  }
  /// Takes in what the server says of the open chat's messages and settings. What is picked on
  /// this device stays here until a message carries it.
  private func show(_ fresh: CloudConversation, of chat: String) {
    guard fresh != conversation else { return }
    let settings = conversation.settings
    conversation = fresh
    showQueue(fresh.queue)
    // What waits its turn is the queue's to show, and what ended is the notice's.
    let elsewhere = Set(
      fresh.records.filter {
        $0.inQueue || [.failed, .cancelled, .interrupted].contains($0.state)
      }.map(\.messageID))
    sent.removeAll { elsewhere.contains($0.messageID) }
    guard let kept = fresh.settings, kept != settings, let config = kept.settings,
      let open = selectedSession, open.id == chat
    else { return }
    cloudChoices.settle(chat: chat, config: config)
    showNext(config, of: open)
  }
  /// The chat kept its own settings instead of those a message named: they show again.
  private func dropPicks(_ sent: JSONValue, of chat: String) {
    guard cloudChoices.drop(sent, chat: chat), let open = selectedSession, open.id == chat,
      let config = conversation.settings?.settings
    else { return }
    showNext(config, of: open)
  }
  /// Shows what a cloud chat's next message runs with, given what the chat is saved with.
  private func showNext(_ config: JSONValue, of open: SessionRow) {
    let chat = open.id
    showSettings(config, of: open)
    let next = cloudChoices.applied(to: config, chat: chat)
    if let agent = next["harness"].string, let model = next["model"].string,
      agent != open.providerId || model != open.model
    {
      selectedSession = open.with(providerId: agent, model: model)
    }
  }
  func settle(_ messageID: String, retry: Bool) async {
    guard let record = conversation.record(messageID) else { return }
    await settle(record, retry: retry)
  }
  /// Retries a message that ended unfinished, or stops showing it.
  func settle(_ notice: MessageRecord, retry: Bool) async {
    guard case .cloud(let workspaceID) = source, let session = selectedSession,
      !actingOnQueue.contains(notice.id)
    else { return }
    let generation = sessionGeneration
    actingOnQueue.insert(notice.id)
    defer { if generation == sessionGeneration { actingOnQueue.remove(notice.id) } }
    do {
      _ = try await cloud.act(
        retry ? .retry : .dismiss, workspaceID: workspaceID, sessionID: session.id,
        messageID: notice.messageID)
    } catch {
      if generation == sessionGeneration { self.error = error.localizedDescription }
    }
    await refreshCloudQueue(session.id, generation: generation)
  }
  /// A cloud chat, with the model picked for its next message.
  private func withCloudChoice(_ session: SessionRow) -> SessionRow {
    guard source?.isCloud == true else { return session }
    let agent = cloudChoices.agent(
      chat: session.id, harness: session.providerId, model: session.model)
    return session.with(providerId: agent.harness, model: agent.model)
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
    try? await focused?.refreshLists()
  }
  func attach(_ file: ComposerFile) async {
    let generation = sessionGeneration
    do { _ = try await upload(file) } catch {
      if generation == sessionGeneration { self.error = error.localizedDescription }
    }
  }
  /// Puts a file into the open chat's message. False when the chat can't take it now, or was left
  /// before all of it was there.
  func upload(
    _ file: ComposerFile, progress: @escaping @MainActor (Double) -> Void = { _ in }
  ) async throws -> Bool {
    guard composerEditable, !uploading, let rpc, let session = selectedSession,
      connectionState == "Connected"
    else { return false }
    guard !isCloudChat || file.data.count <= CloudLaunchFiles.maximumBytes else {
      throw ClientError("\(file.name) is too large. Cloud chats take files up to 20 MB.")
    }
    guard let lease = sessionActivity.begin(.upload) else { return false }
    let generation = lease.generation
    defer { sessionActivity.end(lease) }
    let ref = try await Attachments.upload(
      file.data, name: file.name, mimeType: file.mimeType, sessionID: session.id, rpc: rpc
    ) { await progress($0) }
    guard generation == sessionGeneration else { return false }
    attachments.append(ref)
    try await archive?.saveAttachments(attachments, sessionID: session.id)
    return true
  }
  /// Adds shared text to the open chat's message and saves it there. False when the chat can't
  /// take it now.
  func addToDraft(_ text: String) async throws -> Bool {
    guard composerEditable, let session = selectedSession, let archive else { return false }
    draftTask?.cancel()
    draft = SharedText.append(text, to: draft)
    try await archive.saveDraft(draft, sessionID: session.id)
    return true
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
  /// Closes a computer's connection until it is opened again.
  func disconnect(_ computer: ComputerConnection) {
    if computer === focused {
      do { try Vault.write(nil, key: "last-workspace") } catch {
        self.error = error.localizedDescription
      }
      leaveFocus()
    } else {
      computer.close()
    }
  }
  private func closeEverything() {
    leaveChat()
    selection = UUID()
    focused = nil
    home = nil
    for place in places.values { place.close() }
    noPullRequests.detach()
    places = [:]
    forgetTranscripts()
  }
  func signIn() async throws {
    let previous = account.archiveIdentity
    if composerEditable, let archive, let session = selectedSession {
      try await archive.saveDraft(draft, sessionID: session.id)
    }
    try await account.signIn()
    if previous != account.archiveIdentity {
      closeEverything()
      await stopOutboxes()
      archives = [:]
      cloudChats = []
      pendingCloudActions = [:]
      cloudRequestsBusy = []
      cloudCatalogProblem = nil
      environments = []
      hydratedCatalog = nil
      accountWorkspaces = []
      selectedWorkspace = .personal
      workspacesAccount = nil
      workspacesLoaded = nil
      drafts = [:]
      draft = ""
    }
    await refreshCloud()
    if let focused {
      if !focused.connected { focused.reopen() }
    } else {
      restoreWorkspace()
    }
  }
  /// Asks the server to delete the account, then clears it from this device. Throws, leaving
  /// everything as it was, when the server didn't accept.
  func deleteAccount() async throws {
    try await cloud.deleteAccount()
    await signOut()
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
    #if os(iOS)
      await progress.signOut()
      homeWidgets.signOut()
    #endif
    await stopOutboxes()
    archives = [:]
    draftTask?.cancel()
    checkpointTask?.cancel()
    closeEverything()
    cloudChats = []
    pendingCloudActions = [:]
    cloudRequestsBusy = []
    cloudCatalogProblem = nil
    environments = []
    drafts = [:]
    draft = ""
    outbox = []
    sent = []
    NewChatDraft.shared.erase()
    sharing.signedOut()
    cloudChoices = CloudChatChoices()
    computerNames = [:]
    UserDefaults.standard.removeObject(forKey: "computer.names")
    startedSessions = []
    accountWorkspaces = []
    selectedWorkspace = .personal
    workspacesAccount = nil
    workspacesLoaded = nil
    UserDefaults.standard.removeObject(forKey: Self.savedWorkspaceKey)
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
  /// With `existing`, only an archive this device already has; it throws rather than make one.
  func makeArchive(for source: Source, existing: Bool = false) throws -> ArchiveStore {
    #if DEBUG
      if CloudPreview.answers != nil
        || ProcessInfo.processInfo.arguments.contains("--rpc-fixture")
      {
        let scope = "fixture" + source.key
        if let existing = archives[scope] { return existing }
        // A test that launches the app twice keeps its archives in a folder of its own.
        let directory =
          CloudPreview.archives?.appendingPathComponent(scope)
          ?? FileManager.default.temporaryDirectory.appendingPathComponent(
            "ZuseNativeFixture-" + UUID().uuidString)
        if existing, !FileManager.default.fileExists(atPath: directory.path) {
          throw ClientError("Nothing is saved for this workspace.")
        }
        let key =
          CloudPreview.archives == nil
          ? SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }
          : Data(repeating: 7, count: 32)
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
    let owner: String
    switch source {
    case .remote: owner = "remote"
    case .cloud, .environment: owner = ArchiveStore.storageID(account.archiveIdentity ?? "")
    }
    let directory = archiveRoot.appendingPathComponent(owner).appendingPathComponent(scope)
    if existing, !FileManager.default.fileExists(atPath: directory.path) {
      throw ClientError("Nothing is saved for this workspace.")
    }
    let keyName = "archive-key-" + scope
    let key: Data
    if let stored = try Vault.read(keyName) {
      key = stored
    } else {
      key = SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }
      try Vault.write(key, key: keyName)
    }
    let store = try ArchiveStore(directory: directory, key: key)
    archives[scope] = store
    return store
  }
  func persistDraft(immediate: Bool = false) {
    draftTask?.cancel()
    guard composerEditable, let session = selectedSession, let archive else { return }
    let value = draft
    let save = Task {
      if !immediate { try? await Task.sleep(for: .milliseconds(250)) }
      guard !Task.isCancelled else { return }
      do { try await archive.saveDraft(value, sessionID: session.id) } catch {
        self.error = error.localizedDescription
      }
    }
    // Leaving a chat saves what was typed whatever opens next.
    if !immediate { draftTask = save }
  }
  /// Saves what a waiting checkpoint hasn't yet, before the chat or the app goes away.
  private func finishCheckpoint() {
    guard checkpointTask != nil else { return }
    checkpointTask?.cancel()
    checkpointTask = nil
    guard let session = selectedSession, let archive, !transcript.messages.isEmpty else { return }
    let messages = transcript.messages
    Task {
      do { try await archive.saveMessages(messages, sessionID: session.id) } catch {
        ZuseTrace.log("cache", "saving the chat failed: \(error)")
      }
    }
  }
  private func checkpointTranscript() {
    checkpointRevision = UUID()
    guard checkpointTask == nil, let session = selectedSession, let archive else { return }
    let generation = sessionGeneration
    let id = UUID()
    checkpointID = id
    checkpointTask = Task {
      defer { if checkpointID == id { checkpointTask = nil } }
      do {
        while !Task.isCancelled, generation == sessionGeneration {
          // Each save writes the whole chat, so a reply being written is saved now and then
          // rather than as it grows; leaving the chat or the app saves the rest.
          try await Task.sleep(
            for: transcript.activeTurnID == nil ? .milliseconds(500) : .seconds(5))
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
  private func stopFollowingRuns() {
    heartbeatTask?.cancel()
    runtimeExpiryTask?.cancel()
  }
  /// Sends one session command: to a local computer itself, and for a cloud chat to the cloud,
  /// which hands it to the chat's computer. A `queued` run waits for the agent to finish its turn.
  private func deliver(
    _ command: JSONValue, chatID: String, commandID: String, via workspace: CanonicalWorkspace,
    queued: Bool = false
  ) async throws {
    if case .cloud(let workspaceID) = source {
      try await cloud.submitTaskCommand(
        workspaceID: workspaceID,
        request: CloudTaskCommands.request(
          commandID: commandID, sessionID: chatID, command: command))
    } else if queued {
      try await workspace.queueMessage(chatID: chatID, run: command)
    } else {
      try await workspace.queue(chatID: chatID, command: command)
    }
  }
  // MARK: Queue

  private func clearQueue() {
    queueTask?.cancel()
    queue = MessageQueue()
    conversation = CloudConversation()
    chatGone = false
    cloudUnanswered = []
    followUps = []
    actingOnQueue = []
  }
  /// Keeps `queue` up to date while the chat is open. A cloud chat's records are read again now
  /// and then, and more often while something in them can change.
  private func followQueue(_ sessionID: String, generation: UUID) {
    queueTask?.cancel()
    if case .cloud(let workspaceID) = source {
      if chatModelsOf != workspaceID {
        chatModelsTask?.cancel()
        chatModelsTask = nil
        chatModelsOf = nil
        chatModels = []
        chatModelLogins = []
        chatModelsProblem = nil
      }
      // The cloud answers for the chat while its computer sleeps.
      queueTask = Task {
        while !Task.isCancelled, generation == sessionGeneration {
          if chatModelsOf != workspaceID { refreshChatModels() }
          await refreshCloudQueue(sessionID, generation: generation)
          let lively =
            transcript.activeTurnID != nil || !queue.rows.isEmpty || !recordedMessages.isEmpty
            || !sent.isEmpty || !cloudRows.isEmpty
          try? await Task.sleep(for: .seconds(lively ? 3 : 15))
        }
      }
      return
    }
    guard let rpc else { return }
    queueTask = Task {
      while !Task.isCancelled, generation == sessionGeneration, await rpc.isOpen {
        do {
          for try await frame in try await rpc.stream("WatchQueue", ["chatId": .string(sessionID)])
          {
            try Task.checkCancellation()
            guard generation == sessionGeneration, selectedSession?.id == sessionID else { return }
            showQueue(MessageQueue(frame))
          }
        } catch {
          guard !Task.isCancelled else { return }
          ZuseTrace.log("queue", "watch failed: \(error)")
        }
        try? await Task.sleep(for: .seconds(5))
      }
    }
  }
  /// Reads what changed in the open cloud chat's records since the last read. A message the
  /// server has a record of is the server's: this device's row of it goes.
  private func refreshCloudQueue(_ sessionID: String, generation: UUID) async {
    guard case .cloud(let workspaceID) = source else { return }
    let client = cloud
    var more = true
    while more {
      let since = conversation.revision
      let read: JSONValue
      do {
        read = try await client.records(
          workspaceID: workspaceID, sessionID: sessionID, since: since)
      } catch {
        if generation == sessionGeneration, selectedSession?.id == sessionID,
          CloudClient.chatIsGone(error)
        {
          chatGone = true
        }
        return
      }
      guard generation == sessionGeneration, selectedSession?.id == sessionID else { return }
      chatGone = false
      var fresh = conversation
      // A server that says "more" without moving on is not asked for ever.
      more = fresh.merge(read) && fresh.revision != since
      show(fresh, of: sessionID)
    }
  }
  private func showQueue(_ fresh: MessageQueue) {
    if fresh != queue { queue = fresh }
  }
  /// Sends a waiting message now, or removes it; true once it has left the queue.
  @discardableResult
  func act(_ action: QueueAction, on row: MessageQueue.Row) async -> Bool {
    guard let session = selectedSession, !actingOnQueue.contains(row.id) else {
      return false
    }
    let generation = sessionGeneration
    actingOnQueue.insert(row.id)
    defer { if generation == sessionGeneration { actingOnQueue.remove(row.id) } }
    do {
      guard case .cloud(let workspaceID) = source else {
        guard let rpc else { return false }
        return try await CanonicalWorkspace(rpc).act(action, on: row, chatID: session.id)
      }
      if action == .remove {
        await cancelMessage(row.messageID, in: session.id, text: row.text)
        return true
      }
      _ = try await cloud.act(
        .joinTurn, workspaceID: workspaceID, sessionID: session.id, messageID: row.messageID)
      guard generation == sessionGeneration else { return true }
      queue.rows.removeAll { $0.id == row.id }
      // In the chat at once; its computer takes a moment to pick it up.
      sent.append(
        PendingMessage(sessionID: session.id, text: row.text, messageID: row.messageID))
      return true
    } catch {
      if generation == sessionGeneration {
        self.error = error.localizedDescription
        await refreshCloudQueue(session.id, generation: generation)
      }
      return false
    }
  }
  /// Takes a waiting message back into the composer.
  func rewrite(_ row: MessageQueue.Row) async {
    let generation = sessionGeneration
    if isCloudChat, let session = selectedSession {
      // Its text is back once the server says it is cancelled.
      return await cancelMessage(row.messageID, in: session.id, text: row.text, toEdit: true)
    }
    guard await act(.remove, on: row), generation == sessionGeneration else { return }
    let typed = draft.trimmingCharacters(in: .whitespacesAndNewlines)
    draft = typed.isEmpty ? row.text : row.text + "\n\n" + draft
    persistDraft()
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
            throw ClientError("The chat restarted on your computer. Reconnecting…")
          }
          if (head["throughVersion"].int ?? 0) > transcript.version {
            try await Task.sleep(for: .seconds(2))
            guard generation == sessionGeneration else { return }
            if (head["throughVersion"].int ?? 0) > transcript.version {
              throw ClientError("The chat fell behind your computer. Reconnecting…")
            }
          }
        } catch {
          guard !Task.isCancelled, generation == sessionGeneration, self.rpc === rpc else {
            return
          }
          focused?.fail(error)
          return
        }
      }
    }
  }
  func sceneChanged(active: Bool) {
    foreground = active
    if active {
      // Repairs built-in Tailscale first if iOS suspended it, then has live links look again.
      TailnetManager.shared.wake()
      // The computer reconnect and the cloud refresh are independent: a stuck computer must not
      // delay cloud chats, and a slow cloud fetch must not delay the computer. A cloud failure
      // stays as a retryable notice rather than a one-shot alert.
      for place in places.values { place.drive { $0.cameToForeground() } }
      Task { await refreshCloud(reportErrors: false) }
      #if os(iOS)
        progress.refresh()
        homeWidgets.refresh()
      #endif
    } else {
      persistDraft(immediate: true)
      finishCheckpoint()
      // The open chat's streams stay: the connection may well outlive a glance at another app.
      for place in places.values {
        place.cancelCheck()
        place.note { $0.leftForeground() }
      }
    }
  }

  /// Waits for a computer's connection to work or fail.
  func waitForConnection(_ id: String, timeout: Duration = .seconds(30)) async -> Bool {
    let deadline = ContinuousClock.now.advanced(by: timeout)
    while ContinuousClock.now < deadline, !Task.isCancelled {
      guard let computer = places[id] else { return false }
      if computer.rpc != nil { return true }
      if computer.state == "Connection needs attention" { return false }
      try? await Task.sleep(for: .milliseconds(250))
    }
    return false
  }

  /// Opens the computer if needed and times one engine round trip, in milliseconds.
  func measureRoundTrip(to connection: RemoteConnection) async throws -> Int {
    let computer = place(for: .remote(connection))
    computer.open()
    guard await waitForConnection(connection.id, timeout: .seconds(25)), let rpc = computer.rpc
    else {
      throw ClientError(computer.problem ?? "Couldn’t reach \(connection.displayName).")
    }
    let started = ContinuousClock.now
    let native = await rpc.canonical
    _ = try await rpc.call(native ? "EngineInfo" : "connect.describe")
    let elapsed = started.duration(to: .now).components
    return Int(elapsed.seconds) * 1000 + Int(elapsed.attoseconds / 1_000_000_000_000_000)
  }
}
