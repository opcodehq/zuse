import SwiftUI
import ZuseCore

/// What the live chat list says about an Intern conversation.
struct InternChatInfo: Equatable {
  var title: String?
  var spaceId: String?
  var harness: String?
  var model: String?
  var archived: Bool
  var lastMessagePreview: String?
  var lastMessageAt: Date?
}

/// A command whose outcome is unknown. Retrying resends this exact envelope.
struct UnconfirmedInternCommand: Identifiable, Equatable {
  let command: InternCommand
  let label: String
  var id: String { command.commandId }
}

/// Live Intern state for the open computer: `WatchInterns` plus the chat and session rows the
/// Intern screens need, and the command path that mutates it.
@MainActor @Observable final class InternStore {
  /// Whether the open computer hosts Interns (`interns.v1` in `ControlInfo`).
  private(set) var available = false
  private(set) var loaded = false
  /// Why the last attempt to read this computer's Interns failed, until one succeeds.
  private(set) var loadProblem: String?
  /// The Interns people make, without the `lead`, which has its own place.
  private(set) var interns: [Intern] = []
  /// The Intern that answers the owner's own chats, once it was started.
  private(set) var lead: Intern?
  /// Whether this computer can run a lead.
  private(set) var leadOffered = false
  var everyone: [Intern] { (lead.map { [$0] } ?? []) + interns }
  private(set) var members: Set<String> = []
  private(set) var chats: [String: InternChatInfo] = [:]
  private(set) var sessionRows: [String: (status: InternRunStatus, updatedAt: Date)] = [:]
  /// What each chat is doing now, idle ones left out. Changes only when a chat starts, stops or
  /// needs something, unlike `sessionRows`, so a list can follow it.
  private(set) var running: [String: InternRunStatus] = [:]
  @ObservationIgnored private var expiry: Task<Void, Never>?
  /// Commands in flight, by Intern.
  private(set) var busy: [String: String] = [:]
  private(set) var unconfirmed: [String: UnconfirmedInternCommand] = [:]
  /// The latest failure to show, by Intern.
  var failure: [String: String] = [:]
  private(set) var preview = false
  private var rpc: RPCClient?
  private var tasks: [Task<Void, Never>] = []
  private var previewFiles: [String: [InternFile]] = [:]
  private var previewEvents: [String: [InternEvent]] = [:]

  func intern(_ id: String) -> Intern? { everyone.first { $0.id == id } }

  /// Whether a chat belongs under an Intern rather than in its project.
  func keepsChat(_ id: String, parentChatId: String? = nil, threadId: String? = nil) -> Bool {
    InternMembership.keepsChat(id, parentChatId: parentChatId, threadId: threadId, members: members)
  }

  func runStatus(of chat: String) -> InternRunStatus? {
    guard let row = sessionRows[chat],
      Date().timeIntervalSince(row.updatedAt) < InternRunStatus.staleAfter
    else { return nil }
    return row.status
  }
  func rank(of worker: InternWorker) -> InternThreadRank {
    worker.queued ? .queued : InternMembership.rank(runStatus(of: worker.chatId))
  }
  func orderedThreads(_ intern: Intern) -> [InternWorker] {
    intern.orderedThreads { rank(of: $0) }
  }
  func workingCount(_ intern: Intern) -> Int {
    intern.workers.filter { runStatus(of: $0.chatId) == .working }.count
  }
  /// A thread's title: its chat title once it has one, else its objective.
  func title(of chat: String, fallback: String) -> String {
    let title = chats[chat]?.title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    return title.isEmpty ? fallback : title
  }
  /// The Intern is listed before its computer has checked out its project. Its conversation exists
  /// only after that, with its hello already sent when it was asked for one.
  func preparing(_ intern: Intern) -> Bool {
    intern.lead == nil && chats[intern.coordinatorChatId] == nil
  }
  /// The ordinary chat row used to open an Intern conversation in the transcript.
  func session(for chat: String, fallbackTitle: String, known: [SessionRow]) -> SessionRow {
    if let session = known.first(where: { $0.id == chat }) { return session }
    let info = chats[chat]
    return SessionRow(
      id: chat, projectId: info?.spaceId ?? CanonicalWorkspace.projectless,
      title: title(of: chat, fallback: fallbackTitle), providerId: info?.harness ?? "",
      model: info?.model ?? "", worktreeId: nil)
  }

  // MARK: Connection

  /// Follows this client from now on. What is known stays until it answers, so a reconnect
  /// doesn't empty the screen.
  func attach(_ client: RPCClient) {
    for task in tasks { task.cancel() }
    tasks = []
    rpc = client
    tasks.append(
      Task { [weak self] in
        guard await client.canonical else { return }
        var backoff = RetryBackoff()
        while true {
          do {
            let info = try await client.call("ControlInfo")
            let advertised = info["capabilities"].array
            guard InternProtocol.capabilities.contains(where: { advertised.contains(.string($0)) })
            else { return }
            break
          } catch {
            // Engines without `ControlInfo` predate Interns.
            if ClientError.isMissingMethod(error) { return }
            // Anything else is this attempt failing: say so and ask again, rather than leave
            // a computer that has Interns looking like it needs an update.
            guard !Task.isCancelled, let self, self.rpc === client else { return }
            self.loadProblem = error.localizedDescription
            try? await Task.sleep(for: .seconds(backoff.nextDelay()))
            guard !Task.isCancelled else { return }
          }
        }
        guard let self, !Task.isCancelled, self.rpc === client else { return }
        self.available = true
        self.tasks.append(
          Task { [weak self] in
            // Failing means the connection is ending; the next one asks again.
            guard let info = try? await client.call("EngineInfo"), let self, self.rpc === client
            else { return }
            self.leadOffered = info["capabilities"].array.contains(.string(Lead.capability))
          })
        self.watch(client) {
          try await client.stream(InternProtocol.Legacy.watch)
        } apply: { store, value in
          store.apply(interns: value)
        } failed: { store, error in
          // Never spin forever: say what went wrong and keep retrying underneath.
          store.loadProblem = error.localizedDescription
          store.loaded = true
        }
        self.watch(client) {
          await client.chats.updates()
        } apply: { store, rows in
          let next = await Self.chatInfo(rows)
          if store.rpc === client, next != store.chats { store.chats = next }
          // Running chats touch the list many times a second.
          try? await Task.sleep(for: .milliseconds(300))
        }
        self.watch(client) {
          await client.runs.updates()
        } apply: { store, rows in
          store.apply(sessions: rows)
        }
      })
  }

  func detach() {
    for task in tasks { task.cancel() }
    tasks = []
    rpc = nil
    guard !preview else { return }
    available = false
    loaded = false
    loadProblem = nil
    interns = []
    lead = nil
    leadOffered = false
    members = []
    chats = [:]
    sessionRows = [:]
    settleRunning()
    busy = [:]
    failure = [:]
  }

  /// Keeps one subscription alive for as long as this client is attached.
  private func watch<Value: Sendable>(
    _ client: RPCClient,
    open: @escaping @Sendable () async throws -> AsyncThrowingStream<Value, Error>,
    apply: @escaping @MainActor (InternStore, Value) async -> Void,
    failed: (@MainActor (InternStore, Error) -> Void)? = nil
  ) {
    tasks.append(
      Task { [weak self] in
        var backoff = RetryBackoff()
        while !Task.isCancelled {
          let started = ContinuousClock.now
          do {
            var received = false
            for try await value in try await open() {
              received = true
              guard let self, self.rpc === client else { return }
              await apply(self, value)
            }
            // A watch that ends before its first value failed too (an engine whose list read
            // fails ends the stream quietly); without this the tab would load forever.
            if !received, !Task.isCancelled, let self, self.rpc === client {
              failed?(
                self, ClientError("The computer stopped the list before sending anything."))
            }
          } catch {
            guard !Task.isCancelled, let self, self.rpc === client else { return }
            failed?(self, error)
          }
          guard !Task.isCancelled else { return }
          let healthy = Double(started.duration(to: .now).components.seconds)
          try? await Task.sleep(for: .seconds(backoff.nextDelay(healthyForSeconds: healthy)))
        }
      })
  }

  private func apply(interns value: JSONValue) {
    loadProblem = nil
    let all = Intern.snapshot(value)
    interns = all.filter { $0.lead == nil }
    lead = all.first { $0.lead != nil }
    members = InternMembership.members(all)
    loaded = true
  }
  private nonisolated static func chatInfo(_ rows: [JSONValue]) async -> [String: InternChatInfo] {
    let formatter = ISO8601DateFormatter()
    formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    let plain = ISO8601DateFormatter()
    var next: [String: InternChatInfo] = [:]
    for chat in rows {
      guard let id = chat["id"].string else { continue }
      let stamp = chat["lastMessageAt"].string
      next[id] = InternChatInfo(
        title: chat["title"].string, spaceId: chat["spaceId"].string,
        harness: chat["config"]["harness"].string, model: chat["config"]["model"].string,
        archived: chat["archived"].bool, lastMessagePreview: chat["lastMessagePreview"].string,
        lastMessageAt: stamp.flatMap { formatter.date(from: $0) ?? plain.date(from: $0) })
    }
    return next
  }
  private func apply(sessions rows: [JSONValue]) {
    let formatter = ISO8601DateFormatter()
    formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    let plain = ISO8601DateFormatter()
    var next: [String: (status: InternRunStatus, updatedAt: Date)] = [:]
    for row in rows {
      guard let chat = row["chatId"].string,
        let status = row["status"].string.flatMap(InternRunStatus.init(rawValue:)),
        let stamp = row["updatedAt"].string,
        let updated = formatter.date(from: stamp) ?? plain.date(from: stamp)
      else { continue }
      if let existing = next[chat], existing.updatedAt > updated { continue }
      next[chat] = (status, updated)
    }
    sessionRows = next
    settleRunning()
  }
  private func settleRunning() {
    let now = Date()
    let fresh = sessionRows.compactMapValues { row in
      row.status != .idle && now.timeIntervalSince(row.updatedAt) < InternRunStatus.staleAfter
        ? row.status : nil
    }
    if fresh != running { running = fresh }
    expiry?.cancel()
    guard !fresh.isEmpty else { return }
    // A host that crashes sends nothing more, so its rows have to run out on their own.
    expiry = Task { [weak self] in
      try? await Task.sleep(for: .seconds(InternRunStatus.staleAfter))
      guard !Task.isCancelled else { return }
      self?.settleRunning()
    }
  }

  // MARK: Reads

  func files(_ internID: String, history: Bool = false) async throws -> [InternFile] {
    if preview {
      let files = previewFiles[internID] ?? []
      return history ? files : InternDrive.latest(files)
    }
    guard let rpc else { throw ClientError("Connect to this computer to read its Drive.") }
    return try await rpc.call(
      InternProtocol.Legacy.files, [InternProtocol.Legacy.idField: .string(internID), "history": .bool(history)]
    ).decode([InternFile].self)
  }
  func events(_ internID: String) async throws -> [InternEvent] {
    if preview { return previewEvents[internID] ?? [] }
    guard let rpc else { throw ClientError("Connect to this computer to read reports.") }
    return try await rpc.call(InternProtocol.Legacy.events, [InternProtocol.Legacy.idField: .string(internID)])
      .decode([InternEvent].self)
  }
  func acknowledge(_ internID: String, events: [String]) async {
    if preview {
      previewEvents[internID] = previewEvents[internID]?.map {
        var event = $0
        if events.contains(event.id) { event.acknowledged = true }
        return event
      }
      return
    }
    guard let rpc, !events.isEmpty else { return }
    do {
      _ = try await rpc.call(
        InternProtocol.Legacy.ackEvents,
        [InternProtocol.Legacy.idField: .string(internID), "eventIds": .array(events.map(JSONValue.string))])
    } catch { failure[internID] = error.localizedDescription }
  }

  // MARK: Lead

  /// Cards answered or skipped here. An id names one stop of one chat, so it never comes back for
  /// another.
  private var leadAnswered: Set<String> = []
  /// What the owner wrote on each card, kept until it is sent.
  var leadDrafts: [String: String] = [:]
  /// The card on top; without one, the chat that waits longest.
  var leadPicked: String?
  private(set) var leadChanging = false
  /// Cards can be answered faster than a computer confirms them, so they go one after the other.
  @ObservationIgnored private var leadTurn: Task<Intern?, Never>?

  var leadMode: LeadMode? { lead?.lead?.mode }
  /// The chats that wait for the owner, longest waiting first.
  var leadCases: [LeadCase] {
    lead?.lead?.cases.filter { !leadAnswered.contains($0.id) } ?? []
  }

  func answer(_ card: LeadCase, _ text: String) {
    settle(card, .send(caseID: card.id, text: text))
  }
  func skip(_ card: LeadCase) { settle(card, .skip(caseID: card.id)) }

  /// The card goes at once, and comes back with its reply when the computer couldn't take it.
  private func settle(_ card: LeadCase, _ command: LeadCommand) {
    guard leadAnswered.insert(card.id).inserted else { return }
    Task {
      if await tell(command) != nil {
        leadDrafts.removeValue(forKey: card.id)
      } else {
        leadAnswered.remove(card.id)
      }
    }
  }

  /// Starts the lead when the computer has none. Returns it once its mode is set.
  @discardableResult func setLeadMode(_ mode: LeadMode) async -> Intern? {
    guard !leadChanging else { return nil }
    leadChanging = true
    defer { leadChanging = false }
    return await tell(.setMode(mode))
  }

  private func tell(_ command: LeadCommand) async -> Intern? {
    let action = InternAction.lead(command)
    if action.sharesWithAI {
      guard await AIConsent.shared.request() else { return nil }
    }
    let before = leadTurn
    let turn = Task { [weak self] in
      _ = await before?.value
      return await self?.deliver(action)
    }
    leadTurn = turn
    return await turn.value
  }

  /// The lead after `action`, or nil when it wasn't applied; `failure` then says why.
  private func deliver(_ action: InternAction) async -> Intern? {
    failure.removeValue(forKey: Lead.internID)
    if preview {
      applyPreview(action)
      return lead
    }
    do {
      let command = InternCommand(internId: Lead.internID, expectedRevision: nil, action: action)
      let result = try await InternCommands.send(command) { [weak self] method, payload in
        guard let rpc = await self?.rpc else {
          throw ClientError("The connection is unavailable.")
        }
        return try await rpc.call(method, payload)
      }
      if let result, (lead?.revision ?? -1) <= result.revision {
        lead = result
        members = InternMembership.members(everyone)
      }
      return result ?? lead
    } catch {
      failure[Lead.internID] = error.localizedDescription
      return nil
    }
  }

  private func applyPreview(_ action: InternAction) {
    guard case .lead(let command) = action, var next = lead else { return }
    switch command {
    case .setMode(let mode): next.lead?.mode = mode
    case .send(let id, _), .skip(let id): next.lead?.cases.removeAll { $0.id == id }
    }
    next.revision += 1
    lead = next
  }

  // MARK: Commands

  /// Runs `action` against the revision on screen. Returns whether it was applied.
  @discardableResult func perform(_ action: InternAction, on intern: Intern, label: String) async
    -> Bool
  {
    await send(
      InternCommand(internId: intern.id, expectedRevision: intern.revision, action: action),
      label: label)
  }
  /// Resends an unconfirmed command with its original ID.
  @discardableResult func retry(_ pending: UnconfirmedInternCommand) async -> Bool {
    await send(pending.command, label: pending.label)
  }
  func dismiss(_ pending: UnconfirmedInternCommand) {
    if unconfirmed[pending.command.internId] == pending {
      unconfirmed.removeValue(forKey: pending.command.internId)
    }
  }

  /// Creates an Intern on the open computer. Returns its ID once the engine applied it, or
  /// throws a message to show in the New Intern sheet. The draft's ID and command are fixed,
  /// so retrying after an unconfirmed answer resends the same envelope.
  func create(_ draft: InternDraft) async throws -> String {
    try await AIConsent.shared.require()
    if preview {
      guard let config = draft.config(homeDeviceID: "preview-mac", repositoryDeviceID: "") else {
        throw ClientError("Add a name, project and model first.")
      }
      let intern = Intern(
        id: draft.internID, revision: 0, config: config, status: .active,
        coordinatorChatId: "intern-\(draft.internID)-0")
      interns.insert(intern, at: 0)
      members = InternMembership.members(everyone)
      return intern.id
    }
    // An earlier attempt whose answer was lost may already have landed.
    if interns.contains(where: { $0.id == draft.internID }) { return draft.internID }
    guard let rpc else { throw ClientError("Connect to your computer to create an Intern.") }
    guard available else {
      throw ClientError("Update Zuse on this computer to use Interns.")
    }
    let home: String
    let repositoryDevice: String
    do {
      home = try await rpc.call("EngineInfo")["deviceId"].string ?? ""
      let spaces = try await rpc.spaces.rows()
      repositoryDevice =
        spaces.first { $0["id"].string == draft.projectID }?["deviceId"].string ?? home
    } catch {
      throw ClientError("Couldn’t reach your computer. Try again in a moment.")
    }
    guard let command = draft.command(homeDeviceID: home, repositoryDeviceID: repositoryDevice)
    else { throw ClientError("Add a name, project and model first.") }
    busy[draft.internID] = "Create"
    defer { busy.removeValue(forKey: draft.internID) }
    do {
      let result = try await InternCommands.send(command) { [weak self] method, payload in
        guard let rpc = await self?.rpc else {
          throw ClientError("The connection is unavailable.")
        }
        return try await rpc.call(method, payload)
      }
      if let result, !interns.contains(where: { $0.id == result.id }) {
        interns.insert(result, at: 0)
        members = InternMembership.members(everyone)
      }
      return draft.internID
    } catch {
      throw ClientError(error.localizedDescription)
    }
  }

  private func send(_ command: InternCommand, label: String) async -> Bool {
    let id = command.internId
    if command.action.sharesWithAI {
      guard await AIConsent.shared.request() else { return false }
    }
    guard busy[id] == nil else { return false }
    busy[id] = label
    defer { busy.removeValue(forKey: id) }
    failure.removeValue(forKey: id)
    if preview {
      applyPreview(command.action, to: id)
      unconfirmed.removeValue(forKey: id)
      return true
    }
    do {
      let result = try await InternCommands.send(command) { [weak self] method, payload in
        guard let rpc = await self?.rpc else {
          throw ClientError("The connection is unavailable.")
        }
        return try await rpc.call(method, payload)
      }
      if unconfirmed[id]?.command == command { unconfirmed.removeValue(forKey: id) }
      if let result, let index = interns.firstIndex(where: { $0.id == id }),
        interns[index].revision <= result.revision
      {
        interns[index] = result
      } else if result == nil, case .delete = command.action {
        interns.removeAll { $0.id == id }
      }
      members = InternMembership.members(everyone)
      return true
    } catch {
      switch error {
      case .unconfirmed:
        unconfirmed[id] = UnconfirmedInternCommand(command: command, label: label)
      case .staleRevision, .rejected:
        if unconfirmed[id]?.command == command { unconfirmed.removeValue(forKey: id) }
        failure[id] = error.localizedDescription
      }
      return false
    }
  }

  // MARK: Preview

  #if DEBUG
    /// `--loading-preview`: a computer with Interns whose first snapshot hasn't arrived.
    func loadLoadingPreview() {
      available = true
      loaded = false
      interns = []
    }
    /// `--home-preview`: when the sample chats last had a message, so the Chats list can order
    /// and date them. Leaves whether the computer hosts Interns alone.
    func loadPreviewActivity(_ dates: [String: Date], running: [String: InternRunStatus] = [:]) {
      for (id, status) in running { sessionRows[id] = (status, .distantFuture) }
      settleRunning()
      for (id, date) in dates where chats[id] == nil {
        chats[id] = InternChatInfo(archived: false, lastMessageAt: date)
      }
    }
    func loadPreview(
      interns: [Intern], lead: Intern? = nil, chats: [String: InternChatInfo],
      running: [String: InternRunStatus], files: [String: [InternFile]],
      events: [String: [InternEvent]]
    ) {
      preview = true
      available = true
      loaded = true
      self.interns = interns
      self.lead = lead
      leadOffered = lead != nil
      members = InternMembership.members(everyone)
      self.chats = chats
      sessionRows = running.mapValues { ($0, Date.distantFuture) }
      settleRunning()
      previewFiles = files
      previewEvents = events
    }
  #endif

  /// Offline previews apply the common actions locally so every screen can be exercised.
  private func applyPreview(_ action: InternAction, to id: String) {
    guard let index = interns.firstIndex(where: { $0.id == id }) else { return }
    var intern = interns[index]
    switch action {
    case .setStatus(let status): intern.status = status
    case .decide(let decision):
      if let at = intern.decisions.firstIndex(where: { $0.id == decision.id }) {
        intern.decisions[at] = decision
      }
    case .commentIssue(let issueId, let text, let replyTo):
      if let at = intern.issues.firstIndex(where: { $0.id == issueId }) {
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        intern.issues[at].activity.append(
          InternIssueActivity(
            id: UUID().uuidString, createdAt: now, kind: "comment", text: text, replyTo: replyTo))
        if intern.issues[at].details.status == .needsYou {
          intern.issues[at].details.owner = .intern
          intern.issues[at].details.status =
            intern.issues[at].threads.isEmpty ? .todo : .inProgress
        }
      }
    case .editIssue(let issueId, let details):
      if let at = intern.issues.firstIndex(where: { $0.id == issueId }) {
        intern.issues[at].details = details
      }
    case .releaseWorker(let chatId), .archiveWorker(let chatId):
      intern.workers.removeAll { $0.chatId == chatId }
    case .writeFile(let path, let content, let expected):
      previewFiles[id, default: []].append(
        InternFile(path: path, version: expected + 1, content: content))
    case .restoreFile(let path, let version, let expected):
      if let old = previewFiles[id]?.first(where: { $0.path == path && $0.version == version }) {
        previewFiles[id, default: []].append(
          InternFile(path: path, version: expected + 1, content: old.content))
      }
    case .freshConversation:
      intern.previousCoordinatorChats.append(intern.coordinatorChatId)
      intern.coordinatorChatId = "intern-\(intern.id)-\(intern.revision + 1)"
    case .delete:
      interns.remove(at: index)
      members = InternMembership.members(everyone)
      return
    default: break
    }
    intern.revision += 1
    interns[index] = intern
    members = InternMembership.members(everyone)
  }
}
