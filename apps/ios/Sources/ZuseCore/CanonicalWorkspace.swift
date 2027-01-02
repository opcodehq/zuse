import Foundation

/// Canonical Rust workspace projections for the native Apple client.
public struct CanonicalWorkspace: Sendable {
  public static let projectless = "__projectless__"
  let rpc: RPCClient
  public init(_ rpc: RPCClient) { self.rpc = rpc }

  public func projects() async throws -> [ProjectRow] {
    Self.projects(try await rpc.spaces.rows())
  }
  /// The projects in a `WatchSpaces` list, then the one for chats without a project.
  public static func projects(_ spaces: [JSONValue]) -> [ProjectRow] {
    spaces.compactMap { space in
      guard let id = space["id"].string else { return nil }
      return project(space: space, id: id)
    } + [ProjectRow(id: projectless, name: "Chats without a project")]
  }

  /// A `WatchSpaces` space as a project: its rename (when not blank) or folder name, and the
  /// repository identity and origin remote its computer stamped on it.
  static func project(space: JSONValue, id: String) -> ProjectRow {
    let path = space["path"].string ?? ""
    let rename = space["name"].string?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    let folder = URL(fileURLWithPath: path).lastPathComponent
    return ProjectRow(
      id: id, name: !rename.isEmpty ? rename : folder.isEmpty ? path : folder,
      repositoryId: space["repositoryId"].string,
      remoteRepository: space["remoteRepository"].string, path: space["path"].string)
  }

  public func sessions(projectID: String) async throws -> [SessionRow] {
    try await chatsWithArchived().active.filter { $0.projectId == projectID }
  }
  /// The branch a chat belongs to, as the host recorded it.
  public func branch(chatID: String) async throws -> String? {
    try await rpc.chats.row(chatID)?["branch"].string
  }
  /// Every top-level chat, split into active and archived chats.
  public func chatsWithArchived() async throws -> (active: [SessionRow], archived: [SessionRow]) {
    Self.partition(try await rpc.chats.rows())
  }
  /// Splits a WatchChats snapshot into active and archived top-level chats, keeping their order.
  /// A chat's further sessions are part of it, unless `listingSessions`.
  public static func partition(_ chats: [JSONValue], listingSessions: Bool = false) -> (
    active: [SessionRow], archived: [SessionRow]
  ) {
    let known = Set(chats.compactMap { $0["id"].string })
    var active: [SessionRow] = []
    var archived: [SessionRow] = []
    for chat in chats {
      guard chat["parentChatId"].string == nil, let row = session(chat) else { continue }
      if !listingSessions, let thread = row.threadId, known.contains(thread) { continue }
      if chat["archived"].bool { archived.append(row) } else { active.append(row) }
    }
    return (active, archived)
  }
  /// The open sessions added to chats, oldest first. `WatchChats` sends `createdAt` as ISO 8601
  /// text in UTC, so it sorts as it is.
  public static func addedSessions(_ chats: [JSONValue]) -> [SessionRow] {
    chats.filter {
      $0["threadId"].string != nil && $0["parentChatId"].string == nil && !$0["archived"].bool
    }
    .sorted { ($0["createdAt"].string ?? "") < ($1["createdAt"].string ?? "") }
    .compactMap(session)
  }
  /// A `WatchChats` row as a chat.
  public static func session(_ chat: JSONValue) -> SessionRow? {
    guard let id = chat["id"].string else { return nil }
    let config = chat["config"]
    return SessionRow(
      id: id, projectId: chat["spaceId"].string ?? projectless,
      title: chat["title"].string ?? "New chat", providerId: config["harness"].string ?? "",
      model: config["model"].string ?? "", worktreeId: nil, threadId: chat["threadId"].string)
  }
  public func setArchived(chatID: String, archived: Bool) async throws {
    _ = try await rpc.call(
      "Mutate",
      [
        "op": .string("setChatArchived"), "chatId": .string(chatID), "archived": .bool(archived),
      ])
    await rpc.chats.wait { rows in
      rows.first { $0["id"].string == chatID }.map { $0["archived"].bool == archived } ?? true
    }
  }
  public func session(id: String) async throws -> SessionRow {
    guard let session = try await rpc.chats.row(id).flatMap(Self.session) else {
      throw ClientError("This chat no longer exists.", code: "SessionNotFoundError")
    }
    return session
  }
  public func sources(projectID: String) async throws -> ([GitBranch], [JSONValue]) {
    guard projectID != Self.projectless else { return ([], []) }
    let spaces = try await rpc.spaces.rows()
    guard let space = spaces.first(where: { $0["id"].string == projectID }) else {
      throw ClientError("Project no longer exists")
    }
    let refs = try await rpc.call("ListRefs", ["repoPath": space["path"]]).array
    let branches = try refs.map { ref in
      try JSONValue.object([
        "name": ref["name"], "current": ref["current"], "kind": .string("local"),
      ]).decode(GitBranch.self)
    }
    let worktrees: [JSONValue] = refs.compactMap { ref in
      guard let path = ref["worktreePath"].string else { return nil }
      return .object(["id": .string(path), "path": .string(path), "branch": ref["name"]])
    }
    return (branches, worktrees)
  }

  public func branchCheckout(projectID: String, branch: String, requestID: String) async throws
    -> JSONValue
  {
    let spaces = try await rpc.spaces.rows()
    guard let space = spaces.first(where: { $0["id"].string == projectID }) else {
      throw ClientError("Project no longer exists")
    }
    let result = try await rpc.call(
      "ResolveCreationSource",
      [
        "repoPath": space["path"], "spaceId": .string(projectID), "requestId": .string(requestID),
        "source": .object(["kind": .string("branch"), "reference": .string(branch)]),
      ])
    let tree = result["outcome"]["worktree"]
    guard let path = tree["path"].string else {
      throw ClientError("The host did not return a checkout path")
    }
    return .object(["id": .string(path), "path": .string(path), "branch": tree["branch"]])
  }

  public func create(_ creation: ChatCreation) async throws -> SessionRow {
    if let existing = try await rpc.chats.row(creation.chatID) {
      guard (existing["spaceId"].string ?? Self.projectless) == creation.projectID else {
        throw ClientError("The saved creation belongs to a different project")
      }
      return SessionRow(
        id: creation.chatID, projectId: creation.projectID,
        title: existing["title"].string ?? "New chat",
        providerId: existing["config"]["harness"].string ?? creation.providerID,
        model: existing["config"]["model"].string ?? creation.model, worktreeId: nil)
    }
    let spaces = try await rpc.spaces.rows()
    let space = spaces.first { $0["id"].string == creation.projectID }
    guard space != nil || creation.projectID == Self.projectless else {
      throw ClientError("Project no longer exists")
    }
    let host = try await rpc.call("EngineInfo")["deviceId"]
    var cwd = space?["path"] ?? .null
    var branch: JSONValue = .null
    if let existing = creation.worktreeID {
      let (_, trees) = try await sources(projectID: creation.projectID)
      guard let tree = trees.first(where: { $0["id"].string == existing }) else {
        throw ClientError("This worktree is no longer available")
      }
      cwd = tree["path"]
      branch = tree["branch"]
    } else if creation.freshWorktree {
      guard let space else { throw ClientError("Choose a project for an isolated checkout") }
      // A retry of this creation reuses the checkout its first attempt made, so a chat that
      // failed to register after the checkout was made never leaves another one behind.
      let tree: JSONValue
      if let made = await Self.freshCheckouts.checkout(for: creation.operationID) {
        tree = made
      } else {
        // `branch` is the base to start from, not the new branch's name: the host mints its
        // own branch. `HEAD` starts from the latest remote default branch.
        let result = try await rpc.call(
          "CreateWorktree",
          [
            "repoPath": space["path"], "spaceId": .string(creation.projectID),
            "branch": .string("HEAD"),
          ])
        tree = Self.checkout(fromCreateWorktree: result)
        guard tree["path"].string != nil else {
          throw ClientError("The host did not return a checkout path")
        }
        await Self.freshCheckouts.remember(tree, for: creation.operationID)
      }
      cwd = tree["path"]
      branch = tree["branch"]
    }
    // The engine has a field of its own for the reasoning level.
    var options = creation.modelOptions ?? [:]
    let reasoning = options.removeValue(forKey: "reasoning")
    _ = try await rpc.call(
      "Mutate",
      [
        "op": .string("createChat"), "chatId": .string(creation.chatID),
        "spaceId": space?["id"] ?? .null, "deviceId": host, "cwd": cwd, "branch": branch,
        "config": .object([
          "harness": .string(creation.providerID), "model": .string(creation.model),
          "reasoning": reasoning.map(JSONValue.string) ?? .null,
          "modelOptions": .object(options.mapValues(JSONValue.string)),
          "sandbox": .string(AccessLevel.sandbox(creation.runtimeMode)),
          "plan": .bool(creation.permissionMode == "plan"),
        ]),
      ])
    await rpc.chats.wait { rows in rows.contains { $0["id"].string == creation.chatID } }
    guard let session = try await rpc.chats.row(creation.chatID).flatMap(Self.session) else {
      throw ClientError("The created chat is not visible yet. Refresh before retrying.")
    }
    return session
  }

  /// The checkout in a `CreateWorktree` reply. The engine flattens it into the reply
  /// (`CreateWorktreeOutcome`); a nested `worktree` is accepted too.
  static func checkout(fromCreateWorktree reply: JSONValue) -> JSONValue {
    reply["path"].string != nil ? reply : reply["worktree"]
  }
  /// Checkouts made for chat creations, by operation, while this app runs.
  static let freshCheckouts = FreshCheckouts()
  actor FreshCheckouts {
    private var made: [String: JSONValue] = [:]
    func checkout(for operation: String) -> JSONValue? { made[operation] }
    func remember(_ checkout: JSONValue, for operation: String) { made[operation] = checkout }
  }

  /// Adds a session to a chat: a fresh conversation in the same checkout, with the chat's agent.
  public func createSession(chatID: String) async throws -> SessionRow {
    guard let chat = try await rpc.chats.row(chatID) else {
      throw ClientError("This chat is no longer available.")
    }
    let id = UUID().uuidString.lowercased()
    let created = try await rpc.call(
      "CreateThreadSession",
      [
        "chatId": .string(id), "threadId": .string(chatID), "targetDeviceId": chat["deviceId"],
      ])
    // Its first message needs the row the host resolved for it.
    await rpc.chats.wait { rows in rows.contains { $0["id"].string == id } }
    guard let session = Self.session(created), session.id == id else {
      throw ClientError("The computer didn’t confirm the new session.")
    }
    return session
  }

  public func diff(chatID: String, scope: String) async throws -> JSONValue {
    guard ["staged", "unstaged", "branch"].contains(scope) else {
      throw ClientError("Unknown diff scope")
    }
    guard let chat = try await rpc.chats.row(chatID), let cwd = chat["cwd"].string
    else { throw ClientError("This chat has no checkout.") }
    return try await rpc.call(
      "GetCheckoutDiff", ["chatId": .string(chatID), "cwd": .string(cwd), "mode": .string(scope)])
  }

  public func catalog(harnessTimeout: Duration = .seconds(8)) async throws -> JSONValue {
    let harnesses = try await rpc.call("ListHarnesses").array.filter {
      let id = $0["id"].string
      let enabled = $0["enabled"]
      return $0["installed"] != .bool(false)
        && enabled != .bool(false)
        && $0["signedIn"] != .bool(false)
        && (id != "mock" || enabled == .bool(true))
    }
    // One agent that can't list its models (signed out, missing a key, or slow) mustn't hide the rest.
    var failure: Error?
    let rpc = self.rpc
    let providers = await withTaskGroup(of: (String, Result<JSONValue, Error>).self) { group in
      for harness in harnesses {
        guard let id = harness["id"].string else { continue }
        group.addTask {
          do {
            let models = try await Self.listModels(rpc, harness: id, timeout: harnessTimeout)
            // A model without levels of its own has its agent's.
            let levels = harness["reasoningLevels"]
            let rows = models.array.map { model in
              model["reasoningLevels"].array.isEmpty && !levels.array.isEmpty
                ? model.setting("reasoningLevels", to: levels) : model
            }
            return (
              id, .success(.object(["displayName": harness["name"], "models": .array(rows)]))
            )
          } catch {
            return (id, .failure(error))
          }
        }
      }
      var values: [String: JSONValue] = [:]
      for await (id, result) in group {
        switch result {
        case .success(let provider): values[id] = provider
        case .failure(let error): failure = failure ?? error
        }
      }
      return values
    }
    if providers.isEmpty, let failure { throw failure }
    return .object(["providers": .object(providers)])
  }

  private static func listModels(
    _ rpc: RPCClient, harness id: String, timeout: Duration
  ) async throws -> JSONValue {
    try await withThrowingTaskGroup(of: JSONValue.self) { group in
      group.addTask { try await rpc.call("ListModels", ["harness": .string(id)]) }
      group.addTask {
        try await Task.sleep(for: timeout)
        throw ClientError("Timed out loading models for \(id).", code: "timeout")
      }
      guard let first = try await group.next() else { throw CancellationError() }
      group.cancelAll()
      return first
    }
  }

  /// A chat's config on another model, and another agent when that has it. A level the new model
  /// doesn't have among its `levels` is dropped.
  public static func config(
    _ config: JSONValue, harness: String, model: String, levels: [String]? = nil
  ) -> JSONValue {
    var moved = config.setting("model", to: .string(model))
    if let levels, let level = config["reasoning"].string, !levels.contains(level) {
      moved = moved.setting("reasoning", to: .null)
    }
    guard config["harness"].string != harness else { return moved }
    // The last agent's settings mean nothing to this one.
    return moved.setting("harness", to: .string(harness))
      .setting("reasoning", to: .null).setting("modelOptions", to: .object([:]))
  }
  /// Changes the model, and with it the agent, that a chat's next message runs on. The computer
  /// gives a new agent the conversation so far.
  public func setModel(
    chatID: String, harness: String, model: String, levels: [String]? = nil
  ) async throws -> SessionRow {
    guard let chat = try await rpc.chats.row(chatID), case .object = chat["config"]
    else { throw ClientError("This chat no longer exists.") }
    let config = Self.config(chat["config"], harness: harness, model: model, levels: levels)
    guard let session = Self.session(chat.setting("config", to: config)) else {
      throw ClientError("This chat no longer exists.")
    }
    _ = try await rpc.call(
      "Mutate",
      [
        "op": .string("setChatConfig"), "chatId": .string(chatID),
        "expectedConfig": .object(["deviceId": chat["deviceId"], "config": chat["config"]]),
        "config": config,
      ])
    await configured(chatID, as: config)
    return session
  }

  private func row(_ id: String, addedTo chatID: String?) async throws -> JSONValue? {
    if let row = try await rpc.chats.row(id) { return row }
    guard let chatID else { return nil }
    return try await rpc.chats.row(chatID)
  }
  /// The chat's live config (model, sandbox, plan…) from the host's chat list.
  public func chatConfig(chatID: String, addedTo parent: String? = nil) async throws -> JSONValue {
    guard let chat = try await row(chatID, addedTo: parent) else {
      throw ClientError("This chat no longer exists.")
    }
    return chat["config"]
  }

  /// Changes the access level of a computer's chat. A cloud chat's is picked with
  /// `CloudChatChoices`.
  public func setAccess(chatID: String, level: String) async throws {
    try await set("sandbox", to: .string(AccessLevel.sandbox(level)), chatID: chatID)
  }
  /// Changes the reasoning level of a computer's chat. A cloud chat's is picked with
  /// `CloudChatChoices`.
  public func setReasoning(chatID: String, level: String) async throws {
    try await set("reasoning", to: .string(level), chatID: chatID)
  }
  /// Changes the account a computer's chat runs on, from its next message. A cloud chat's is
  /// picked with `CloudChatChoices`.
  public func setAccount(chatID: String, account: String) async throws {
    try await configure(chatID) { $0.settingAccount(to: account) }
  }
  private func set(_ field: String, to value: JSONValue, chatID: String) async throws {
    try await configure(chatID) { $0.setting(field, to: value) }
  }
  private func configure(_ chatID: String, _ change: (JSONValue) -> JSONValue) async throws {
    guard let chat = try await rpc.chats.row(chatID), case .object = chat["config"]
    else { throw ClientError("This chat no longer exists.") }
    let config = change(chat["config"])
    _ = try await rpc.call(
      "Mutate",
      [
        "op": .string("setChatConfig"), "chatId": .string(chatID),
        "expectedConfig": .object(["deviceId": chat["deviceId"], "config": chat["config"]]),
        "config": config,
      ])
    await configured(chatID, as: config)
  }

  /// Waits for the list to carry a config just written, so the next change builds on it.
  private func configured(_ chatID: String, as config: JSONValue) async {
    await rpc.chats.wait(within: .seconds(3)) { rows in
      rows.first { $0["id"].string == chatID }.map {
        $0["config"]["model"] == config["model"] && $0["config"]["sandbox"] == config["sandbox"]
          && $0["config"]["harness"] == config["harness"]
          && $0["config"]["reasoning"] == config["reasoning"]
          && $0["config"].account == config.account
      } ?? true
    }
  }

  public func addProject(path: String) async throws -> ProjectRow {
    let identity = try await rpc.call("EngineInfo")
    let id = UUID().uuidString
    _ = try await rpc.call(
      "Mutate",
      [
        "op": .string("createSpace"), "spaceId": .string(id), "deviceId": identity["deviceId"],
        "path": .string(path),
      ])
    await rpc.spaces.wait { rows in rows.contains { $0["id"].string == id } }
    return ProjectRow(id: id, name: URL(fileURLWithPath: path).lastPathComponent)
  }

  public func send(_ message: PendingMessage) async throws {
    try await queue(chatID: message.sessionID, command: runCommand(message))
  }
  /// Queues one session command on the chat's host.
  public func queue(chatID: String, command: JSONValue) async throws {
    _ = try await rpc.call("QueueCommand", ["chatId": .string(chatID), "command": command])
  }
  /// The run a message starts, from the chat's resolved agent and folder.
  public func runCommand(_ message: PendingMessage) async throws -> JSONValue {
    guard let chat = try await row(message.sessionID, addedTo: nil),
      let cwd = chat["cwd"].string, chat["config"]["harness"].string != nil
    else { throw ClientError("The host has not resolved this chat's agent and folder.") }
    let input = message.input ?? .null
    let paths = try message.files()
    let text = input["text"].string ?? message.text
    let prompt =
      paths.isEmpty
      ? text
      : (text.isEmpty ? "Please review the attached files." : text)
        + MessageQueue.attachmentNote
        + paths.map { "- " + $0 }.joined(separator: "\n")
    let config = chat["config"]
    let options: JSONValue =
      if case .object = config["modelOptions"] { config["modelOptions"] } else { .object([:]) }
    let sandbox = AccessLevel.sandbox(config["sandbox"].string ?? AccessLevel.ask)
    return .object([
      "kind": .string("run"), "messageId": .string(message.messageID),
      "request": .object([
        "prompt": .string(prompt), "attachments": .array(paths.map(JSONValue.string)),
        "harness": config["harness"],
        "cwd": .string(cwd), "model": config["model"], "reasoning": config["reasoning"],
        "modelOptions": options,
        "sandbox": .string(sandbox),
        "plan": .bool(config["plan"].bool),
        // Full access runs with automatic approval; the cloud server rejects the pair
        // (danger-full-access, autoApprove: false) as an invalid permission policy.
        "autoApprove": .bool(sandbox == AccessLevel.full),
        // The computer resumes what belongs to the agent itself.
        "resume": .null,
      ]),
    ])
  }

  public func answer(
    chatID: String, requestID: String, questions: [JSONValue], answers: [JSONValue]
  ) async throws {
    try await queue(
      chatID: chatID,
      command: Self.answerCommand(requestID: requestID, questions: questions, answers: answers))
  }
  /// Answers to an agent's question, as the command that delivers them. Every question has one:
  /// what was typed, or else the chosen option; to a choose-all question, the ticked options and
  /// what was typed.
  public static func answerCommand(
    requestID: String, questions: [JSONValue], answers: [JSONValue]
  ) throws -> JSONValue {
    let answered = Set(answers.compactMap { $0["questionIndex"].int })
    guard !questions.isEmpty, answered.count == questions.count else {
      throw ClientError("Answer every question first.")
    }
    let encoded = try answers.map { answer -> JSONValue in
      guard let index = answer["questionIndex"].int, questions.indices.contains(index),
        let id = questions[index]["id"].string
      else { throw ClientError("The question changed. Refresh before answering.") }
      let options = questions[index]["options"].array
      let typed = (answer["other"].string ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
      if !typed.isEmpty, !questions[index]["multiSelect"].bool {
        return .object(["questionId": .string(id), "labels": .array([.string(typed)])])
      }
      var labels = try answer["selected"].array.map { selected -> JSONValue in
        guard let index = selected.int, options.indices.contains(index) else {
          throw ClientError("The answer option changed.")
        }
        return options[index]
      }
      if !typed.isEmpty { labels.append(.string(typed)) }
      guard !labels.isEmpty else { throw ClientError("Answer every question first.") }
      return .object(["questionId": .string(id), "labels": .array(labels)])
    }
    return .object([
      "kind": .string("respondInput"), "requestId": .string(requestID),
      "answers": .array(encoded),
    ])
  }

  public static let interruptCommand: JSONValue = .object(["kind": .string("interrupt")])
  public func stop(chatID: String) async throws {
    try await queue(chatID: chatID, command: Self.interruptCommand)
  }

  /// Other computers/environments that this computer is connected to. Returns empty on older
  /// engines that do not implement `ListConnectedComputers`.
  public func connectedComputers() async -> [ConnectedComputer] {
    do {
      let reply = try await rpc.call("ListConnectedComputers")
      return try reply["computers"].decode([ConnectedComputer].self)
    } catch {
      return []
    }
  }
}

/// Another computer/environment that a connected primary device knows how to reach.
public struct ConnectedComputer: Codable, Equatable, Identifiable, Sendable {
  public struct Route: Codable, Equatable, Sendable {
    public let kind: String
    public let link: String?
    public let environmentId: String?
    public let label: String?
    public init(
      kind: String, link: String? = nil, environmentId: String? = nil, label: String? = nil
    ) {
      self.kind = kind
      self.link = link
      self.environmentId = environmentId
      self.label = label
    }
  }
  public let id: String
  public let label: String
  public let deviceId: String?
  public let routes: [Route]
  public init(id: String, label: String, deviceId: String? = nil, routes: [Route]) {
    self.id = id
    self.label = label
    self.deviceId = deviceId
    self.routes = routes
  }
  /// Its name, else where it is reached.
  public var displayName: String {
    ComputerName.known(label)
      ?? routes.lazy.compactMap { ComputerName.known($0.label) }.first
      ?? reachablePairingLink.flatMap { try? InvitationLink($0).host }
      ?? ComputerName.placeholder
  }
  /// First paired invitation link reachable from another device (non-loopback).
  public var reachablePairingLink: String? {
    routes.first { route in
      guard route.kind == "paired", let link = route.link,
        let parsed = try? InvitationLink(link)
      else { return false }
      return !parsed.isLoopback
    }?.link
  }
  /// First account-linked environment id, if any.
  public var accountEnvironmentID: String? {
    routes.first { $0.kind == "account" && !($0.environmentId ?? "").isEmpty }?.environmentId
  }
}
