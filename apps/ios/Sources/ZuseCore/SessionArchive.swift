import Foundation

#if canImport(CryptoKit)
  import CryptoKit
#else
  import Crypto
#endif

public struct PendingMessage: Codable, Identifiable, Sendable, Equatable {
  public enum Delivery: String, Codable, Sendable { case queued, uncertain }
  public let id: String
  public let messageID: String
  public let sessionID: String
  public let text: String
  public let input: JSONValue?
  public let modelOptions: [String: String]?
  public let createdAt: Date
  public var delivery: Delivery
  /// Sent while the agent was working: it waits for the turn to end.
  public var followUp: Bool?
  /// What was asked of a cloud that keeps message records, fixed by the first attempt: every
  /// attempt is the same request, whatever the chat's settings or the server are by then.
  public var request: JSONValue?
  /// Why the message was refused. A refused message was certainly not sent.
  public var rejected: String?

  public init(
    sessionID: String, text: String, input: JSONValue? = nil, modelOptions: [String: String]? = nil,
    messageID: String? = nil, followUp: Bool = false
  ) {
    id = UUID().uuidString
    self.messageID = messageID ?? UUID().uuidString
    self.followUp = followUp ? true : nil
    self.sessionID = sessionID
    self.text = text
    self.input = input
    self.modelOptions = modelOptions
    createdAt = Date()
    delivery = .queued
  }
  /// A message's input when it carries uploaded files.
  public static func input(text: String, attachments: [JSONValue]) -> JSONValue {
    .object([
      "text": .string(text), "attachments": .array(attachments), "fileRefs": .array([]),
      "skillRefs": .array([]), "annotations": .array([]),
    ])
  }
  /// Where its files are on the chat's computer.
  public func files() throws -> [String] {
    try (input?["attachments"].array ?? []).map { ref in
      guard let path = ref["path"].string ?? ref["id"].string, path.hasPrefix("/") else {
        throw ClientError("Upload this attachment to the connected host again.")
      }
      return path
    }
  }
  /// This message for a cloud that keeps message records. `settings` is what the chat shows; nil
  /// runs it on the chat's own.
  public func cloudRequest(settings: JSONValue?) throws -> JSONValue {
    let files = try files()
    let written = input?["text"].string ?? text
    return CloudMessages.request(
      sessionID: sessionID, messageID: messageID,
      input: CloudMessages.input(
        text: written.isEmpty && !files.isEmpty ? "Please review the attached files." : written,
        files: files, settings: settings),
      intent: followUp == true ? .queue : .run)
  }
  /// This message as its chat will show it, under the identity the host gives it, so the real one
  /// takes its place unnoticed. Nothing for one that is only attachments.
  public var preview: ChatMessage? {
    guard !text.isEmpty else { return nil }
    return ChatMessage(
      id: messageID + ":t0", sessionId: sessionID, role: "user",
      content: .object([
        "_tag": .string("text"), "id": .string("t0"), "text": .string(text),
        "_entryId": .string(messageID), "_sending": .bool(true),
      ]),
      createdAt: createdAt.formatted(.iso8601))
  }
  public var payload: [String: JSONValue] {
    var value: [String: JSONValue] = [
      "sessionId": .string(sessionID), "commandId": .string(id),
      "clientMessageId": .string(messageID),
    ]
    if let input { value["input"] = input } else { value["text"] = .string(text) }
    if let modelOptions, !modelOptions.isEmpty {
      value["modelOptions"] = .object(modelOptions.mapValues(JSONValue.string))
    }
    return value
  }
}

public struct SessionArchive: Codable, Sendable {
  public var attachments: [JSONValue]?
  public var metadata: JSONValue?
  public var responses: [String: String]?
  public var draft = ""
  public var messages: [ChatMessage] = []
  public var pending: [PendingMessage] = []
  public var savedAt = Date()
  public init() {}
}

/// Encrypted, atomic per-session files; callers provide an account-scoped key.
public actor ArchiveStore {
  private let directory: URL
  private let key: SymmetricKey
  private var retired = false
  private var records: [String: SessionArchive] = [:]
  private var recent: [String] = []
  public init(directory: URL, key: Data) throws {
    guard key.count == 32 else { throw ClientError("Invalid archive encryption key.") }
    self.directory = directory
    self.key = SymmetricKey(data: key)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
  }
  public static func storageID(_ identity: String) -> String {
    SHA256.hash(data: Data(identity.utf8)).map { String(format: "%02x", $0) }.joined()
  }
  private func file(_ sessionID: String) -> URL {
    directory.appendingPathComponent(Self.storageID(sessionID)).appendingPathExtension("sealed")
  }
  public func load(_ sessionID: String) throws -> SessionArchive {
    guard !retired else { throw ClientError("This account archive is closed.") }
    if let record = records[sessionID] {
      cache(record, sessionID: sessionID)
      return record
    }
    let url = file(sessionID)
    guard FileManager.default.fileExists(atPath: url.path) else { return SessionArchive() }
    let plaintext = try readSealed(url, authenticating: sessionID)
    var record = try JSONDecoder().decode(SessionArchive.self, from: plaintext)
    let history = file(sessionID).appendingPathExtension("history")
    if FileManager.default.fileExists(atPath: history.path) {
      let bytes = try readSealed(history, authenticating: sessionID + "|history")
      record.messages = try JSONDecoder().decode([ChatMessage].self, from: bytes)
    }
    cache(record, sessionID: sessionID)
    return record
  }
  private func save(_ record: SessionArchive, sessionID: String) throws {
    guard !retired else { throw ClientError("This account archive is closed.") }
    var record = record
    record.savedAt = Date()
    if !record.messages.isEmpty,
      !FileManager.default.fileExists(
        atPath: file(sessionID).appendingPathExtension("history").path)
    {
      try saveHistory(record.messages, sessionID: sessionID)
    }
    var metadata = record
    metadata.messages = []
    let plaintext = try JSONEncoder().encode(metadata)
    try writeSealed(plaintext, to: file(sessionID), authenticating: sessionID)
    cache(record, sessionID: sessionID)
  }
  private func cache(_ record: SessionArchive, sessionID: String) {
    records[sessionID] = record
    recent.removeAll { $0 == sessionID }
    recent.append(sessionID)
    while recent.count > 4 { records.removeValue(forKey: recent.removeFirst()) }
  }
  public func saveMetadata(_ metadata: JSONValue, sessionID: String) throws {
    try Task.checkCancellation()
    var record = try load(sessionID)
    record.metadata = metadata
    try save(record, sessionID: sessionID)
  }
  public func saveAttachments(_ attachments: [JSONValue], sessionID: String) throws {
    var record = try load(sessionID)
    record.attachments = attachments
    try save(record, sessionID: sessionID)
  }
  public func saveDraft(_ draft: String, sessionID: String) throws {
    try Task.checkCancellation()
    var record = try load(sessionID)
    record.draft = draft
    try save(record, sessionID: sessionID)
  }
  public func saveComposer(_ draft: String, attachments: [JSONValue], sessionID: String) throws {
    var record = try load(sessionID)
    record.draft = draft
    record.attachments = attachments
    try save(record, sessionID: sessionID)
  }
  public func saveMessages(_ messages: [ChatMessage], sessionID: String) throws {
    try Task.checkCancellation()
    var record = try load(sessionID)
    let observed = Set(messages.map(\.id))
    let pending = record.pending.filter { !observed.contains($0.messageID) }
    // Reopening a chat that hasn't changed writes nothing.
    guard record.messages != messages || record.pending != pending else { return }
    if record.messages != messages { try saveHistory(messages, sessionID: sessionID) }
    record.messages = messages
    record.pending = pending
    try save(record, sessionID: sessionID)
  }
  private func readSealed(_ url: URL, authenticating identity: String) throws -> Data {
    guard !retired else { throw ClientError("This account archive is closed.") }
    return try AES.GCM.open(
      AES.GCM.SealedBox(combined: Data(contentsOf: url)), using: key,
      authenticating: Data(identity.utf8))
  }
  private func writeSealed(_ plaintext: Data, to url: URL, authenticating identity: String) throws {
    guard !retired else { throw ClientError("This account archive is closed.") }
    guard
      let ciphertext = try AES.GCM.seal(plaintext, using: key, authenticating: Data(identity.utf8))
        .combined
    else {
      throw ClientError("Could not encrypt the session archive.")
    }
    #if os(iOS)
      try ciphertext.write(
        to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    #else
      try ciphertext.write(to: url, options: .atomic)
    #endif
  }
  private func saveHistory(_ messages: [ChatMessage], sessionID: String) throws {
    try writeSealed(
      JSONEncoder().encode(messages), to: file(sessionID).appendingPathExtension("history"),
      authenticating: sessionID + "|history")
  }
  public func enqueue(_ message: PendingMessage, responseTo: String? = nil) throws {
    var record = try load(message.sessionID)
    if let responseTo, record.responses?[responseTo] != nil {
      throw ClientError("A response to this form is already queued or sent.")
    }
    guard !record.pending.contains(where: { $0.id == message.id }) else { return }
    guard record.pending.count < 100 else {
      throw ClientError("The offline queue is full. Send or remove queued messages first.")
    }
    record.pending.append(message)
    if let responseTo {
      if record.responses == nil { record.responses = [:] }
      record.responses?[responseTo] = message.id
    } else {
      record.draft = ""
      record.attachments = []
    }
    try save(record, sessionID: message.sessionID)
  }
  public func markAttempted(_ commandID: String, sessionID: String) throws -> PendingMessage? {
    var record = try load(sessionID)
    guard let index = record.pending.firstIndex(where: { $0.id == commandID }) else {
      // A transcript checkpoint may have confirmed this message since the sender read its queue.
      return nil
    }
    record.pending[index].delivery = .uncertain
    record.pending[index].rejected = nil
    try save(record, sessionID: sessionID)
    return record.pending[index]
  }
  /// Marks an attempt to send `request`, or whatever the message's first attempt sent.
  public func attempt(_ commandID: String, sessionID: String, request: JSONValue) throws
    -> PendingMessage?
  {
    guard var message = try markAttempted(commandID, sessionID: sessionID) else { return nil }
    guard message.request == nil else { return message }
    message.request = request
    var record = try load(sessionID)
    guard let index = record.pending.firstIndex(where: { $0.id == commandID }) else { return nil }
    record.pending[index] = message
    try save(record, sessionID: sessionID)
    return message
  }
  public func forgetRequest(_ commandID: String, sessionID: String) throws {
    var record = try load(sessionID)
    guard let index = record.pending.firstIndex(where: { $0.id == commandID }) else { return }
    record.pending[index].request = nil
    try save(record, sessionID: sessionID)
  }
  /// Nobody took the message, so another try may ask for something else.
  public func reject(_ commandID: String, sessionID: String, reason: String) throws {
    var record = try load(sessionID)
    guard let index = record.pending.firstIndex(where: { $0.id == commandID }) else { return }
    record.pending[index].request = nil
    record.pending[index].delivery = .queued
    record.pending[index].rejected = reason
    try save(record, sessionID: sessionID)
  }
  /// This device was offline: the message goes by itself once it isn't.
  public func requeue(_ commandID: String, sessionID: String) throws {
    var record = try load(sessionID)
    guard let index = record.pending.firstIndex(where: { $0.id == commandID }) else { return }
    record.pending[index].delivery = .queued
    try save(record, sessionID: sessionID)
  }
  public func remove(_ commandID: String, sessionID: String) throws {
    var record = try load(sessionID)
    record.pending.removeAll { $0.id == commandID }
    try save(record, sessionID: sessionID)
  }
  private func interactionFile(method: String, itemID: String, sessionID: String) -> URL {
    file(sessionID).appendingPathExtension(
      "response-" + Self.storageID(InteractionResponse.key(method: method, itemID: itemID)))
  }
  public func interactionResponse(method: String, itemID: String, sessionID: String) throws
    -> InteractionResponse?
  {
    guard !retired else { throw ClientError("This account archive is closed.") }
    let url = interactionFile(method: method, itemID: itemID, sessionID: sessionID)
    guard FileManager.default.fileExists(atPath: url.path) else { return nil }
    return try JSONDecoder().decode(
      InteractionResponse.self,
      from: readSealed(
        url,
        authenticating: sessionID + "|response|"
          + InteractionResponse.key(method: method, itemID: itemID)))
  }
  private func saveInteractionResponse(_ response: InteractionResponse) throws {
    try writeSealed(
      JSONEncoder().encode(response),
      to: interactionFile(
        method: response.method, itemID: response.itemID, sessionID: response.sessionID),
      authenticating: response.sessionID + "|response|" + response.key)
  }
  public func prepareInteractionResponse(
    method: String, itemID: String, sessionID: String,
    fields: [String: JSONValue]
  ) throws -> InteractionResponse {
    guard ["session.answerQuestion", "session.plan.respond"].contains(method) else {
      throw ClientError("Unsupported interaction response.")
    }
    if let existing = try interactionResponse(method: method, itemID: itemID, sessionID: sessionID)
    {
      guard existing.fields == fields else {
        throw ClientError(
          "A response was already submitted. Retry its original decision after reconnecting.",
          code: "response-unconfirmed")
      }
      return existing
    }
    let response = InteractionResponse(
      method: method, itemID: itemID, sessionID: sessionID, fields: fields)
    try saveInteractionResponse(response)
    return response
  }
  public func confirmInteractionResponse(_ response: InteractionResponse) throws {
    guard
      var stored = try interactionResponse(
        method: response.method, itemID: response.itemID, sessionID: response.sessionID),
      stored.commandID == response.commandID
    else { throw ClientError("The saved interaction response changed.") }
    stored.confirmed = true
    try saveInteractionResponse(stored)
  }
  public func releaseMemory() {
    records = [:]
    recent = []
  }
  public func erase() throws {
    retired = true
    records = [:]
    recent = []
    if FileManager.default.fileExists(atPath: directory.path) {
      try FileManager.default.removeItem(at: directory)
    }
  }
}
