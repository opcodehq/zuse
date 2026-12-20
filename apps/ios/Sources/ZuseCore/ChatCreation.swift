import Foundation

public struct GitBranch: Codable, Identifiable, Sendable {
  public let name: String
  public let current: Bool
  public let remote: String?
  public let kind: String
  public var id: String { kind + ":" + (remote ?? "") + ":" + name }
  public var worktreeSource: JSONValue {
    .object([
      "_tag": .string("branch"), "branch": .string(name),
      "remote": remote.map(JSONValue.string) ?? .null,
    ])
  }
}

/// One payload builder for every native new-chat entry point.
public struct ChatCreation: Codable, Sendable, Equatable {
  public let operationID: String
  public let chatID: String
  public let sessionID: String
  public var projectID: String
  public var providerID: String
  public var model: String
  public var runtimeMode: String
  public var permissionMode: String
  public var freshWorktree: Bool
  public var worktreeID: String?
  public var initialPrompt: String?
  public var modelOptions: [String: String]?
  /// Files already uploaded to the computer, for the first message.
  public var attachments: [JSONValue]?

  public init(
    projectID: String, providerID: String, model: String,
    runtimeMode: String = "approval-required", permissionMode: String = "default",
    freshWorktree: Bool = false, worktreeID: String? = nil, initialPrompt: String? = nil,
    modelOptions: [String: String]? = nil, attachments: [JSONValue]? = nil
  ) {
    operationID = UUID().uuidString
    chatID = UUID().uuidString
    sessionID = UUID().uuidString
    self.projectID = projectID
    self.providerID = providerID
    self.model = model
    self.runtimeMode = runtimeMode
    self.permissionMode = permissionMode
    self.freshWorktree = freshWorktree
    self.worktreeID = worktreeID
    self.initialPrompt = initialPrompt
    self.modelOptions = modelOptions
    self.attachments = attachments
  }
  /// The first message, or nil for a chat that starts empty.
  public func initialMessage(sessionID: String) -> PendingMessage? {
    let text = (initialPrompt ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
    let files = attachments ?? []
    guard !text.isEmpty || !files.isEmpty else { return nil }
    return PendingMessage(
      sessionID: sessionID, text: text,
      input: files.isEmpty ? nil : PendingMessage.input(text: text, attachments: files))
  }
  public var payload: [String: JSONValue] {
    let policy: JSONValue
    if let worktreeID {
      policy = .object(["_tag": .string("existing"), "worktreeId": .string(worktreeID)])
    } else {
      policy = .object(["_tag": .string(freshWorktree ? "fresh" : "main")])
    }
    var value: [String: JSONValue] = [
      "operationId": .string(operationID), "chatId": .string(chatID),
      "initialSessionId": .string(sessionID), "projectId": .string(projectID),
      "providerId": .string(providerID), "model": .string(model),
      "runtimeMode": .string(runtimeMode), "permissionMode": .string(permissionMode),
      "workspacePolicy": policy,
    ]
    if let initialPrompt, !initialPrompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
      value["initialPrompt"] = .string(initialPrompt)
    }
    if let modelOptions, !modelOptions.isEmpty {
      value["modelOptions"] = .object(modelOptions.mapValues(JSONValue.string))
    }
    return value
  }
}

/// The engine's sandbox levels (`SandboxLevel`), labelled as on desktop.
public enum AccessLevel {
  /// What new chats start with until another level is picked.
  public static let standard = full
  public static let ask = "workspace-write"
  public static let automatic = "auto"
  public static let full = "danger-full-access"

  /// "Approve for me" needs an agent with its own automatic approver.
  public static func choices(for harness: String) -> [String] {
    ["claude-code", "codex", "antigravity"].contains(harness)
      ? [ask, automatic, full] : [ask, full]
  }

  /// The picked level for an agent, asking first when the agent doesn't have that level.
  public static func resolved(_ picked: String?, for harness: String) -> String {
    let level = picked ?? standard
    return choices(for: harness).contains(level) ? level : ask
  }

  public static func label(_ level: String) -> String {
    switch level {
    case automatic: "Approve for me"
    case full: "Full access"
    default: "Ask for approval"
    }
  }

  /// One short line for a menu.
  public static func detail(_ level: String) -> String {
    switch level {
    case automatic: "Asks only when needed"
    case full: "Runs without asking"
    default: "Asks before it acts"
    }
  }

  public static func icon(_ level: String) -> String {
    switch level {
    case automatic: "checkmark.seal"
    case full: "bolt"
    default: "hand.raised"
    }
  }

  /// The cloud create request's `runtimeMode` (kebab-case) for an engine sandbox level.
  public static func cloudRuntimeMode(_ level: String) -> String {
    switch sandbox(level) {
    case automatic: "auto"
    case full: "full-access"
    default: "approval-required"
    }
  }

  /// Maps a saved choice, including modes from older app versions, to an engine level.
  public static func sandbox(_ mode: String) -> String {
    switch mode {
    case ask, automatic, full: mode
    case "full-access": full
    default: ask
    }
  }
}
