import Foundation

/// One message of a cloud chat between Send and the server's answer. It is saved before anything
/// is sent, and `body` is what is sent, byte for byte, however often.
public struct OutboxRow: Codable, Identifiable, Sendable, Equatable {
  public let messageID: String
  public let workspaceID: String
  public let sessionID: String
  /// The request, fixed when Send was tapped: its settings are that moment's.
  public private(set) var body: String
  /// What the person had picked, sent before the chat's settings were known: the agent, model,
  /// reasoning level or access. `body` names no settings until the chat's are read; then it names
  /// them with this, and this goes. It is never sent without.
  public private(set) var pick: JSONValue?
  public let text: String
  /// The composer's own references to its files, for giving the draft back.
  public let attachments: [JSONValue]
  /// It waits for the turn before it rather than starting one or joining the one that runs.
  public let followUp: Bool
  public let createdAt: Date
  /// Why the person took it back; the server is asked to cancel it rather than to take it.
  public enum Cancel: String, Codable, Sendable {
    /// Removed: once cancelled it is gone.
    case discard
    /// To be written again: once cancelled its text and files are a draft.
    case edit
  }
  public var cancelling: Cancel?
  /// The server refused it. Its text is back in the composer; the row only says why.
  public var refusal: CloudMessages.Refusal?
  public var id: String { messageID }

  public init(
    workspaceID: String, sessionID: String, text: String, attachments: [JSONValue] = [],
    settings: JSONValue? = nil, pick: JSONValue? = nil, followUp: Bool = false,
    steer: Bool = false, messageID: String = UUID().uuidString
  ) throws {
    self.pick = settings == nil ? pick : nil
    self.messageID = messageID
    self.workspaceID = workspaceID
    self.sessionID = sessionID
    self.text = text
    self.attachments = attachments
    self.followUp = followUp
    createdAt = Date()
    body = try CloudMessages.submit(
      messageID: messageID, text: text, files: CloudMessages.files(attachments),
      settings: settings, intent: steer ? .joinTurn : followUp ? .queue : .run)
  }
  /// A row that only asks the server to cancel a message it already has.
  public init(
    cancelling messageID: String, to cancel: Cancel, workspaceID: String, sessionID: String,
    text: String, attachments: [JSONValue] = []
  ) {
    self.messageID = messageID
    self.workspaceID = workspaceID
    self.sessionID = sessionID
    self.text = text
    self.attachments = attachments
    followUp = false
    createdAt = Date()
    body = ""
    cancelling = cancel
  }
  /// With the chat's saved settings known, the request as it goes out.
  func naming(_ saved: JSONValue) throws -> OutboxRow {
    guard let pick else { return self }
    var row = self
    row.body = try CloudMessages.naming(body, settings: CloudChatChoices.with(pick, over: saved))
    row.pick = nil
    return row
  }
  /// As its chat shows it until the server's record takes its place.
  public var preview: ChatMessage? {
    PendingMessage(sessionID: sessionID, text: text, messageID: messageID).preview
  }
}

extension ArchiveStore {
  private var outboxIndex: URL { directory.appendingPathComponent("outbox-index.sealed") }
  /// The chats that may have rows. Written before a chat's first row, so none is ever missed.
  public func outboxSessions() throws -> [String] {
    guard FileManager.default.fileExists(atPath: outboxIndex.path) else { return [] }
    return try JSONDecoder().decode(
      [String].self, from: readSealed(outboxIndex, authenticating: "outbox-index"))
  }
  private func index(_ sessionID: String, has: Bool) throws {
    var sessions = try outboxSessions()
    guard sessions.contains(sessionID) != has else { return }
    if has { sessions.append(sessionID) } else { sessions.removeAll { $0 == sessionID } }
    try writeSealed(
      JSONEncoder().encode(sessions), to: outboxIndex, authenticating: "outbox-index")
  }
  public func outbox(_ sessionID: String) throws -> [OutboxRow] {
    try load(sessionID).outbox ?? []
  }
  /// Saves a message to send and empties the composer it came from, in one write. An earlier
  /// refusal's notice has been read by now.
  public func send(_ row: OutboxRow, responseTo: String? = nil) throws {
    try index(row.sessionID, has: true)
    var record = try load(row.sessionID)
    if let responseTo, record.responses?[responseTo] != nil {
      throw ClientError("A response to this form is already queued or sent.")
    }
    var rows = (record.outbox ?? []).filter { $0.refusal == nil }
    guard !rows.contains(where: { $0.id == row.id }) else { return }
    rows.append(row)
    record.outbox = rows
    if let responseTo {
      record.responses = (record.responses ?? [:]).merging([responseTo: row.messageID]) { $1 }
    } else {
      record.draft = ""
      record.attachments = []
    }
    try save(record, sessionID: row.sessionID)
  }
  /// Replaces one row with `next`, or removes it. With `giveBack`, the same write puts its text
  /// and files at the front of the chat's draft, unless it was removed for good. Returns the row as it was; nil when it is gone.
  @discardableResult public func settleOutbox(
    _ messageID: String, sessionID: String, giveBack: Bool = false,
    as next: @Sendable (OutboxRow) -> OutboxRow? = { _ in nil }
  ) throws -> OutboxRow? {
    var record = try load(sessionID)
    guard let index = record.outbox?.firstIndex(where: { $0.id == messageID }),
      let row = record.outbox?[index]
    else { return nil }
    if let next = next(row) { record.outbox?[index] = next } else { record.outbox?.remove(at: index) }
    if giveBack, row.cancelling != .discard {
      // A form it answered can be answered again.
      record.responses = record.responses?.filter { $0.value != messageID }
      record.draft = [row.text, record.draft].filter { !$0.isEmpty }.joined(separator: "\n\n")
      let kept = (record.attachments ?? []).filter { !row.attachments.contains($0) }
      record.attachments = row.attachments + kept
    }
    try save(record, sessionID: sessionID)
    if record.outbox?.isEmpty == true { try self.index(sessionID, has: false) }
    return row
  }
  /// Marks a row as being cancelled; a message that has no row gets one that only cancels.
  public func cancelOutbox(_ row: OutboxRow) throws {
    try index(row.sessionID, has: true)
    var record = try load(row.sessionID)
    var rows = record.outbox ?? []
    if let index = rows.firstIndex(where: { $0.id == row.id }) {
      guard rows[index].refusal == nil else { return }
      rows[index].cancelling = row.cancelling
    } else {
      rows.append(row)
    }
    record.outbox = rows
    try save(record, sessionID: row.sessionID)
  }
  /// Messages an earlier version of the app left in a cloud chat go out under the ids they had.
  /// That version kept only a message's model options; the rest of what it runs with (agent,
  /// model, access, plan) was never stored with it and is `settings`, the chat's own now.
  /// True when there were any.
  @discardableResult public func adoptPending(
    _ sessionID: String, workspaceID: String, settings: JSONValue?
  ) throws -> Bool {
    var record = try load(sessionID)
    guard !record.pending.isEmpty else { return false }
    try index(sessionID, has: true)
    let rows = record.pending.compactMap { message -> OutboxRow? in
      // Its own model options over the chat's: reasoning is a setting of its own now, the
      // others are model options still.
      var settings = settings
      if case .object(var fields)? = settings, var options = message.modelOptions {
        if let reasoning = options.removeValue(forKey: "reasoning") {
          fields["reasoning"] = .string(reasoning)
        }
        var kept: [String: JSONValue] = [:]
        if case .object(let chat)? = fields["modelOptions"] { kept = chat }
        fields["modelOptions"] = .object(kept.merging(options.mapValues(JSONValue.string)) { $1 })
        settings = .object(fields)
      }
      return try? OutboxRow(
        workspaceID: workspaceID, sessionID: sessionID,
        text: message.input?["text"].string ?? message.text,
        attachments: message.input?["attachments"].array ?? [], settings: settings,
        followUp: message.followUp == true, messageID: message.messageID)
    }
    record.outbox = (record.outbox ?? []) + rows
    // One that could not be made into a request stays where it was, never dropped.
    record.pending.removeAll { message in rows.contains { $0.messageID == message.messageID } }
    try save(record, sessionID: sessionID)
    return !rows.isEmpty
  }
  /// On the account's own store: the workspaces that have had messages to send, each with the
  /// organization it is in. Written before a workspace's first row, so a launch finds them all.
  public func outboxWorkspaces() throws -> [String: JSONValue] {
    if case .object(let all)? = try load("outbox-workspaces").metadata { return all }
    return [:]
  }
  public func noteOutboxWorkspace(_ workspaceID: String, organizationID: String?) throws {
    var all = try outboxWorkspaces()
    let organization = organizationID.map(JSONValue.string) ?? .null
    guard all[workspaceID] != organization else { return }
    all[workspaceID] = organization
    try saveMetadata(.object(all), sessionID: "outbox-workspaces")
  }
}

/// Sends a cloud workspace's messages: each row's own bytes, again and again, until the server
/// answers with a receipt or a refusal: only its own answer takes a row away, never a read, so
/// the next message never goes before it. One lane per chat keeps their order. Nothing here belongs
/// to a view, a connection or the chat that happens to be open; only `stop` ends it.
public actor MessageOutbox {
  public enum Event: Sendable, Equatable {
    /// The chat's rows are not what they were.
    case changed(sessionID: String)
    /// A message is a draft again: taken back to be written again, or refused.
    case givenBack(sessionID: String, messageID: String, text: String, attachments: [JSONValue])
    /// The server has a message: its records say more.
    case receipt(sessionID: String)
    /// The chat kept its own settings instead of those a message named, which are these.
    case settingsKept(sessionID: String, sent: JSONValue)
  }
  /// One request; nil when there was no answer.
  public typealias Transport =
    @Sendable (_ method: String, _ path: String, _ body: Data?) async -> (status: Int, body: Data)?

  private let workspaceID: String
  private let store: ArchiveStore
  private let transport: Transport
  private let wait: @Sendable (Duration) async -> Void
  /// How long to wait after each unanswered attempt; the last repeats.
  private let backoff: [Duration]
  private let notify: @Sendable (Event) async -> Void
  private var lanes: [String: Task<Void, Never>] = [:]
  /// Chats whose rows changed since their lane last looked.
  private var kicked = Set<String>()
  /// Messages asked for at least once without an answer.
  private var unanswered = Set<String>()
  private var stopped = false

  public init(
    workspaceID: String, store: ArchiveStore, transport: @escaping Transport,
    backoff: [Duration] = [.milliseconds(500), .seconds(1), .seconds(2), .seconds(4), .seconds(5)],
    wait: @escaping @Sendable (Duration) async -> Void = { try? await Task.sleep(for: $0) },
    notify: @escaping @Sendable (Event) async -> Void = { _ in }
  ) {
    self.workspaceID = workspaceID
    self.store = store
    self.transport = transport
    self.wait = wait
    self.backoff = backoff
    self.notify = notify
  }

  /// Saves the row, then sends it. Throws only when it could not be saved: nothing was sent.
  public func send(_ row: OutboxRow, responseTo: String? = nil) async throws {
    try await store.send(row, responseTo: responseTo)
    ZuseTrace.log("outbox", "message=\(row.messageID) saved")
    kick(row.sessionID)
  }
  /// Picks up every chat with rows: at launch, and whenever the app is in front again.
  public func start() async {
    guard !stopped else { return }
    for sessionID in (try? await store.outboxSessions()) ?? [] { kick(sessionID) }
  }
  /// Ends every lane, as signing out or the app's own end does. What is saved stays saved.
  /// Once the lanes it returns have finished, nothing more can go out.
  @discardableResult public func stop() -> [Task<Void, Never>] {
    stopped = true
    let ending = Array(lanes.values)
    lanes = [:]
    for lane in ending { lane.cancel() }
    return ending
  }
  /// Takes a message back: the server is asked to cancel it, so that a copy still on its way
  /// never runs. Once the server says `cancelled` it is gone, or with `toEdit` a draft again.
  /// Which of the two is saved first, like a send. `attachments` are the files of a message
  /// this device no longer has a row for.
  public func cancel(
    _ messageID: String, sessionID: String, text: String, attachments: [JSONValue] = [],
    toEdit: Bool = false
  ) async throws {
    try await store.cancelOutbox(
      OutboxRow(
        cancelling: messageID, to: toEdit ? .edit : .discard, workspaceID: workspaceID,
        sessionID: sessionID, text: text, attachments: attachments))
    ZuseTrace.log("outbox", "message=\(messageID) cancelling")
    await notify(.changed(sessionID: sessionID))
    kick(sessionID)
  }
  /// Puts away a refusal's notice.
  public func dismiss(_ messageID: String, sessionID: String) async throws {
    try await store.settleOutbox(messageID, sessionID: sessionID)
    await notify(.changed(sessionID: sessionID))
  }
  /// The chat's rows, and which of them have gone unanswered so far.
  public func rows(_ sessionID: String) async -> (rows: [OutboxRow], unanswered: Set<String>) {
    ((try? await store.outbox(sessionID)) ?? [], unanswered)
  }

  private func kick(_ sessionID: String) {
    kicked.insert(sessionID)
    guard !stopped, lanes[sessionID] == nil else { return }
    lanes[sessionID] = Task { await run(sessionID) }
  }
  private func run(_ sessionID: String) async {
    var misses = 0
    while !stopped, !Task.isCancelled {
      kicked.remove(sessionID)
      guard let rows = try? await store.outbox(sessionID) else {
        await wait(backoff.last ?? .seconds(5))
        continue
      }
      guard let row = rows.first(where: { $0.refusal == nil }) else {
        // A row saved while this looked is not missed.
        if kicked.contains(sessionID) { continue }
        break
      }
      // Stopped while the rows were read: nothing more goes out.
      guard !stopped, !Task.isCancelled else { break }
      if await attempt(row) {
        misses = 0
      } else {
        await wait(backoff[min(misses, backoff.count - 1)])
        misses += 1
      }
    }
    if !stopped { lanes[sessionID] = nil }
  }
  /// True once the server answered for the row, or for the settings it waits for.
  private func attempt(_ row: OutboxRow) async -> Bool {
    if row.pick != nil, row.cancelling == nil { return await readSettings(for: row) }
    ZuseTrace.log(
      "outbox",
      "\(row.cancelling != nil ? "cancel_sent" : "submit_sent") message_id=\(row.messageID)"
        + " ref=\(CloudMessages.reference(of: row.messageID))")
    let reply =
      row.cancelling != nil
      ? await transport(
        "POST",
        CloudMessages.actPath(
          workspaceID: workspaceID, sessionID: row.sessionID, messageID: row.messageID),
        CloudMessages.act(.cancel))
      : await transport(
        "POST", CloudMessages.path(workspaceID: workspaceID, sessionID: row.sessionID),
        Data(row.body.utf8))
    // Stopped while it was out: whatever came back is the next launch's to find out.
    guard !stopped, !Task.isCancelled else { return true }
    switch CloudMessages.answer(reply, messageID: row.messageID) {
    case .receipt(let receipt):
      ZuseTrace.log("outbox", "message=\(row.messageID) receipt state=\(receipt.state.rawValue)")
      if receipt.cancelled || row.cancelling != nil {
        return await settle(row, cancelled: receipt.cancelled)
      }
      // Taken; a row the person took back while this was out stays, to ask for the cancel.
      let taken = await change(row) { $0.cancelling == nil ? nil : $0 }
      if taken, receipt.settingsKept != nil,
        let body = try? JSONDecoder().decode(JSONValue.self, from: Data(row.body.utf8))
      {
        await notify(.settingsKept(sessionID: row.sessionID, sent: body["settings"]))
      }
      if taken { await notify(.receipt(sessionID: row.sessionID)) }
      return taken
    case .refusal(let refusal) where row.cancelling != nil:
      ZuseTrace.log("outbox", "message=\(row.messageID) cancel refused code=\(refusal.code)")
      // A message that was only ever a cancel has nothing else to ask.
      return await change(row) {
        guard !$0.body.isEmpty else { return nil }
        var row = $0
        row.cancelling = nil
        return row
      }
    case .refusal(let refusal): return await refused(row, refusal)
    case .none: return await noAnswer(row, status: reply?.status)
    }
  }
  /// Finishes the request of a row that waits for its chat's settings, and saves it before it goes
  /// out. Without them the row waits like any that has no answer.
  private func readSettings(for row: OutboxRow) async -> Bool {
    ZuseTrace.log("outbox", "settings_read message_id=\(row.messageID)")
    let reply = await transport(
      "GET",
      CloudMessages.path(workspaceID: workspaceID, sessionID: row.sessionID)
        + "?ids=" + CloudMessages.segment(row.messageID), nil)
    guard !stopped, !Task.isCancelled else { return true }
    if let saved = CloudMessages.savedSettings(reply), let named = try? row.naming(saved) {
      return await change(row) {
        // Taken back meanwhile, it stays so.
        var next = named
        next.cancelling = $0.cancelling
        return next
      }
    }
    if case .refusal(let refusal) = CloudMessages.answer(reply, messageID: row.messageID) {
      return await refused(row, refusal)
    }
    return await noAnswer(row, status: reply?.status)
  }
  private func refused(_ row: OutboxRow, _ refusal: CloudMessages.Refusal) async -> Bool {
    ZuseTrace.log("outbox", "message=\(row.messageID) refused code=\(refusal.code)")
    return await change(row, giveBack: true) {
      var row = $0
      row.refusal = refusal
      return row
    }
  }
  private func noAnswer(_ row: OutboxRow, status: Int?) async -> Bool {
    ZuseTrace.log("outbox", "message=\(row.messageID) no answer code=http-\(status ?? 0)")
    if unanswered.insert(row.messageID).inserted {
      await notify(.changed(sessionID: row.sessionID))
    }
    return false
  }
  /// The server has answered for the row: it leaves, as a draft when the answer was `cancelled`
  /// and the person did not remove it for good.
  @discardableResult private func settle(_ row: OutboxRow, cancelled: Bool) async -> Bool {
    guard await change(row, giveBack: cancelled, as: { _ in nil }) else { return false }
    if !cancelled { await notify(.receipt(sessionID: row.sessionID)) }
    return true
  }
  /// False when the change could not be saved: the row is as it was, and is tried again.
  private func change(
    _ row: OutboxRow, giveBack: Bool = false, as next: @Sendable (OutboxRow) -> OutboxRow?
  ) async -> Bool {
    do {
      let was = try await store.settleOutbox(
        row.messageID, sessionID: row.sessionID, giveBack: giveBack, as: next)
      unanswered.remove(row.messageID)
      guard let was else { return true }
      if giveBack, was.cancelling != .discard {
        await notify(
          .givenBack(
            sessionID: row.sessionID, messageID: row.messageID, text: row.text,
            attachments: row.attachments))
      }
      await notify(.changed(sessionID: row.sessionID))
      return true
    } catch {
      ZuseTrace.log("outbox", "message=\(row.messageID) not saved code=store: \(error)")
      return false
    }
  }
}
