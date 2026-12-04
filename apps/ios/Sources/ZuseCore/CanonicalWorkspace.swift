import Foundation

/// Canonical Rust workspace projections for the native Apple client.
public struct CanonicalWorkspace: Sendable {
  public static let projectless = "__projectless__"
  private let rpc: RPCClient
  public init(_ rpc: RPCClient) { self.rpc = rpc }

  public func projects() async throws -> [ProjectRow] {
    let spaces = try await rpc.snapshot("WatchSpaces").array
    return spaces.compactMap { space in
      guard let id = space["id"].string else { return nil }
      return Self.project(space: space, id: id)
    } + [ProjectRow(id: Self.projectless, name: "Chats without a project")]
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
      remoteRepository: space["remoteRepository"].string)
  }

  public func sessions(projectID: String) async throws -> [SessionRow] {
    let chats = try await rpc.snapshot("WatchChats").array
    return chats.compactMap { chat in
      guard !chat["archived"].bool, chat["parentChatId"].string == nil,
        (chat["spaceId"].string ?? Self.projectless) == projectID,
        let id = chat["id"].string
      else { return nil }
      let config = chat["config"]
      return SessionRow(
        id: id, projectId: projectID, title: chat["title"].string ?? "New chat",
        providerId: config["harness"].string ?? "", model: config["model"].string ?? "",
        worktreeId: nil)
    }
  }
  /// The branch a chat belongs to, as the host recorded it.
  public func branch(chatID: String) async throws -> String? {
    try await rpc.snapshot("WatchChats").array.first { $0["id"].string == chatID }?["branch"]
      .string
  }
  /// Every top-level chat from one snapshot, split into active and archived chats.
  public func chatsWithArchived() async throws -> (active: [SessionRow], archived: [SessionRow]) {
    Self.partition(try await rpc.snapshot("WatchChats").array)
  }
  /// Splits a WatchChats snapshot into active and archived top-level chats, keeping their order.
  public static func partition(_ chats: [JSONValue]) -> (
    active: [SessionRow], archived: [SessionRow]
  ) {
    var active: [SessionRow] = []
    var archived: [SessionRow] = []
    for chat in chats {
      guard chat["parentChatId"].string == nil, let id = chat["id"].string else { continue }
      let config = chat["config"]
      let row = SessionRow(
        id: id, projectId: chat["spaceId"].string ?? projectless,
        title: chat["title"].string ?? "New chat", providerId: config["harness"].string ?? "",
        model: config["model"].string ?? "", worktreeId: nil)
      if chat["archived"].bool { archived.append(row) } else { active.append(row) }
    }
    return (active, archived)
  }
  public func setArchived(chatID: String, archived: Bool) async throws {
    _ = try await rpc.call(
      "Mutate",
      [
        "op": .string("setChatArchived"), "chatId": .string(chatID), "archived": .bool(archived),
      ])
  }
  public func session(id: String) async throws -> SessionRow {
    let chats = try await rpc.snapshot("WatchChats").array
    guard let chat = chats.first(where: { $0["id"].string == id }) else {
      throw ClientError("This chat no longer exists.", code: "SessionNotFoundError")
    }
    return SessionRow(
      id: id, projectId: chat["spaceId"].string ?? Self.projectless,
      title: chat["title"].string ?? "New chat", providerId: chat["config"]["harness"].string ?? "",
      model: chat["config"]["model"].string ?? "", worktreeId: nil)
  }
  public func sources(projectID: String) async throws -> ([GitBranch], [JSONValue]) {
    guard projectID != Self.projectless else { return ([], []) }
    let spaces = try await rpc.snapshot("WatchSpaces").array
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
    let spaces = try await rpc.snapshot("WatchSpaces").array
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
    let existing = try await rpc.snapshot("WatchChats").array.first {
      $0["id"].string == creation.chatID
    }
    if let existing {
      guard (existing["spaceId"].string ?? Self.projectless) == creation.projectID else {
        throw ClientError("The saved creation belongs to a different project")
      }
      return SessionRow(
        id: creation.chatID, projectId: creation.projectID,
        title: existing["title"].string ?? "New chat",
        providerId: existing["config"]["harness"].string ?? creation.providerID,
        model: existing["config"]["model"].string ?? creation.model, worktreeId: nil)
    }
    let spaces = try await rpc.snapshot("WatchSpaces").array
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
      let result = try await rpc.call(
        "CreateWorktree",
        [
          "repoPath": space["path"], "spaceId": .string(creation.projectID),
          "branch": .string("mobile-" + creation.operationID),
        ])
      guard result["worktree"]["path"].string != nil else {
        throw ClientError("The host did not return a checkout path")
      }
      cwd = result["worktree"]["path"]
      branch = result["worktree"]["branch"]
    }
    _ = try await rpc.call(
      "Mutate",
      [
        "op": .string("createChat"), "chatId": .string(creation.chatID),
        "spaceId": space?["id"] ?? .null, "deviceId": host, "cwd": cwd, "branch": branch,
        "config": .object([
          "harness": .string(creation.providerID), "model": .string(creation.model),
          "reasoning": .null,
          "modelOptions": .object((creation.modelOptions ?? [:]).mapValues(JSONValue.string)),
          "sandbox": .string(AccessLevel.sandbox(creation.runtimeMode)),
          "plan": .bool(creation.permissionMode == "plan"),
        ]),
      ])
    let rows = try await sessions(projectID: creation.projectID)
    guard let session = rows.first(where: { $0.id == creation.chatID }) else {
      throw ClientError("The created chat is not visible yet. Refresh before retrying.")
    }
    return session
  }

  /// Starts a thread parented to `parentChatID` (desktop's "+ New tab"): a child chat in the
  /// same project, folder and branch, inheriting the parent's agent configuration.
  public func createSideThread(parentChatID: String) async throws -> SessionRow {
    let chats = try await rpc.snapshot("WatchChats").array
    guard let parent = chats.first(where: { $0["id"].string == parentChatID }) else {
      throw ClientError("This chat is no longer available.")
    }
    let chatID = UUID().uuidString
    let deviceID = try await rpc.call("EngineInfo")["deviceId"]
    _ = try await rpc.call(
      "Mutate", ChatSideThread.createChat(parent: parent, chatID: chatID, deviceID: deviceID))
    return ChatSideThread.row(parent: parent, chatID: chatID)
  }

  public func diff(chatID: String, scope: String) async throws -> JSONValue {
    guard ["staged", "unstaged", "branch"].contains(scope) else {
      throw ClientError("Unknown diff scope")
    }
    let chats = try await rpc.snapshot("WatchChats").array
    guard let chat = chats.first(where: { $0["id"].string == chatID }), let cwd = chat["cwd"].string
    else { throw ClientError("This chat has no checkout.") }
    return try await rpc.call(
      "GetCheckoutDiff", ["chatId": .string(chatID), "cwd": .string(cwd), "mode": .string(scope)])
  }

  public func catalog() async throws -> JSONValue {
    let harnesses = try await rpc.call("ListHarnesses").array.filter {
      $0["installed"] != .bool(false) && $0["enabled"] != .bool(false)
    }
    // One agent that can't list its models (signed out, missing a key) mustn't hide the rest.
    var failure: Error?
    let providers = await withTaskGroup(of: (String, Result<JSONValue, Error>).self) { group in
      for harness in harnesses {
        guard let id = harness["id"].string else { continue }
        group.addTask {
          do {
            let models = try await rpc.call("ListModels", ["harness": .string(id)])
            return (id, .success(.object(["displayName": harness["name"], "models": models])))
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

  public func setModel(chatID: String, model: String) async throws -> SessionRow {
    let chats = try await rpc.snapshot("WatchChats").array
    guard let chat = chats.first(where: { $0["id"].string == chatID }),
      case .object(var config) = chat["config"]
    else { throw ClientError("This chat no longer exists.") }
    config["model"] = .string(model)
    _ = try await rpc.call(
      "Mutate",
      [
        "op": .string("setChatConfig"), "chatId": .string(chatID),
        "expectedConfig": .object(["deviceId": chat["deviceId"], "config": chat["config"]]),
        "config": .object(config),
      ])
    return SessionRow(
      id: chatID, projectId: chat["spaceId"].string ?? Self.projectless,
      title: chat["title"].string ?? "New chat", providerId: config["harness"]?.string ?? "",
      model: model, worktreeId: nil)
  }

  /// The chat's live config (model, sandbox, plan…) from the host's `WatchChats` snapshot.
  public func chatConfig(chatID: String) async throws -> JSONValue {
    let chats = try await rpc.snapshot("WatchChats").array
    guard let chat = chats.first(where: { $0["id"].string == chatID }) else {
      throw ClientError("This chat no longer exists.")
    }
    return chat["config"]
  }

  /// Changes the chat's access level. The cloud runtime admits a new, valid mode from the next
  /// message on, so `send` carrying the updated `config["sandbox"]` is all that is needed.
  public func setAccess(chatID: String, level: String) async throws {
    let chats = try await rpc.snapshot("WatchChats").array
    guard let chat = chats.first(where: { $0["id"].string == chatID }),
      case .object(var config) = chat["config"]
    else { throw ClientError("This chat no longer exists.") }
    config["sandbox"] = .string(AccessLevel.sandbox(level))
    _ = try await rpc.call(
      "Mutate",
      [
        "op": .string("setChatConfig"), "chatId": .string(chatID),
        "expectedConfig": .object(["deviceId": chat["deviceId"], "config": chat["config"]]),
        "config": .object(config),
      ])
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
    let chats = try await rpc.snapshot("WatchChats").array
    guard let chat = chats.first(where: { $0["id"].string == message.sessionID }),
      let cwd = chat["cwd"].string, let harness = chat["config"]["harness"].string
    else { throw ClientError("The host has not resolved this chat's agent and folder.") }
    let input = message.input ?? .null
    let paths = try input["attachments"].array.map { ref -> String in
      guard let path = ref["path"].string ?? ref["id"].string, path.hasPrefix("/") else {
        throw ClientError("Upload this attachment to the connected host again.")
      }
      return path
    }
    let text = input["text"].string ?? message.text
    let prompt =
      paths.isEmpty
      ? text
      : (text.isEmpty ? "Please review the attached files." : text)
        + "\n\nAttached images (local files — open them to view):\n"
        + paths.map { "- " + $0 }.joined(separator: "\n")
    let config = chat["config"]
    let options: JSONValue =
      if case .object = config["modelOptions"] { config["modelOptions"] } else { .object([:]) }
    let sandbox = AccessLevel.sandbox(config["sandbox"].string ?? AccessLevel.ask)
    return .object([
      "kind": .string("run"), "messageId": .string(message.messageID),
      "request": .object([
        "prompt": .string(prompt), "attachments": .array(paths.map(JSONValue.string)),
        "harness": .string(harness),
        "cwd": .string(cwd), "model": config["model"], "reasoning": config["reasoning"],
        "modelOptions": options,
        "sandbox": .string(sandbox),
        "plan": .bool(config["plan"].bool),
        // Full access runs with automatic approval; the cloud server rejects the pair
        // (danger-full-access, autoApprove: false) as an invalid permission policy.
        "autoApprove": .bool(sandbox == AccessLevel.full),
        "resume": chat["harnessSessionId"],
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
  /// Answers to an agent's question, as the command that delivers them.
  public static func answerCommand(
    requestID: String, questions: [JSONValue], answers: [JSONValue]
  ) throws -> JSONValue {
    let encoded = try answers.map { answer -> JSONValue in
      guard let index = answer["questionIndex"].int, questions.indices.contains(index),
        let id = questions[index]["id"].string
      else { throw ClientError("The question changed. Refresh before answering.") }
      let options = questions[index]["options"].array
      var labels = try answer["selected"].array.map { selected -> JSONValue in
        guard let index = selected.int, options.indices.contains(index) else {
          throw ClientError("The answer option changed.")
        }
        return options[index]
      }
      if let other = answer["other"].string, !other.isEmpty { labels.append(.string(other)) }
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

}
