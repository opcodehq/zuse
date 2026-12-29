import Foundation

/// A login an agent can run on: a Claude Code or Codex account saved on a computer, or an account
/// connected to the cloud. The rules are the desktop picker's (crates/ui/src/pickers/accounts.rs).
public struct AgentLogin: Identifiable, Equatable, Sendable {
  /// The model option naming a chat's account. Without it the chat runs on the active one.
  public static let option = "zuseAgentAccount"
  public let id: String
  /// The harness it signs in.
  public let agent: String
  /// Tells it apart from the agent's other accounts.
  public let name: String
  /// Runs the chats that name no account.
  public let active: Bool
  /// Connected to the cloud rather than saved on a computer.
  public let cloud: Bool
  public init(id: String, agent: String, name: String, active: Bool, cloud: Bool = false) {
    self.id = id
    self.agent = agent
    self.name = name
    self.active = active
    self.cloud = cloud
  }

  /// The accounts saved on the computer `rpc` reaches, or nil when it doesn't say.
  public static func load(_ rpc: RPCClient) async -> [AgentLogin]? {
    guard await rpc.canonical else { return [] }
    async let named = try? rpc.call("ListPickerLabels")
    guard let listed = try? await rpc.call("ListAgentAccounts", ["forceUsage": .bool(false)])
    else { return nil }
    return saved(listed, labels: await named ?? .null)
  }
  /// `listed` is an `AgentAccountsSnapshot`; `labels` are the names given to accounts in Settings.
  public static func saved(_ listed: JSONValue, labels: JSONValue) -> [AgentLogin] {
    let rows = listed["accounts"].array.filter {
      ["claude-code", "codex"].contains($0["harness"].string ?? "") && $0["switchable"].bool
        && $0["id"].string?.isEmpty == false
    }
    var logins: [AgentLogin] = []
    for agent in ["claude-code", "codex"] {
      let own = rows.filter { $0["harness"].string == agent }
      let short = own.map(handle)
      let names = Set(short).count == short.count ? short : own.map(identity)
      let shown = distinct(
        zip(own, names).map { row, name in
          text(labels["\(agent)/\(row["id"].string ?? "")"]) ?? name
        })
      logins += zip(own, shown).map { row, name in
        AgentLogin(
          id: row["id"].string ?? "", agent: agent, name: name, active: row["active"].bool)
      }
    }
    return logins
  }
  private static func text(_ value: JSONValue) -> String? {
    let text = value.string?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    return text.isEmpty ? nil : text
  }
  private static func handle(_ row: JSONValue) -> String {
    text(row["displayName"])
      ?? text(row["email"]).flatMap { $0.split(separator: "@").first.map(String.init) }
      ?? identity(row)
  }
  private static func identity(_ row: JSONValue) -> String {
    text(row["email"]) ?? text(row["displayName"]) ?? row["id"].string ?? ""
  }
  /// Numbers the names that repeat: "API key", "API key 2".
  static func distinct(_ names: [String]) -> [String] {
    var seen: [String: Int] = [:]
    return names.map { name in
      seen[name, default: 0] += 1
      return seen[name] == 1 ? name : "\(name) \(seen[name] ?? 0)"
    }
  }

  /// The agent whose account runs `model` in the cloud; nil when credits pay. Zuse's own agent also runs the
  /// models of a connected ChatGPT or SuperGrok plan.
  public static func payer(agent: String, model: String) -> String? {
    guard agent == "zuse" else { return agent }
    if model.hasPrefix("chatgpt/") { return "codex" }
    return model.hasPrefix("supergrok/") ? "grok" : nil
  }
  /// The accounts to choose between for a model. Nothing to choose with only one, unless that is
  /// not the one that was picked.
  public static func choices(
    in logins: [AgentLogin], agent: String, model: String, picked: String? = nil
  ) -> [AgentLogin] {
    let payer = payer(agent: agent, model: model)
    let own = logins.filter { $0.agent == ($0.cloud ? payer : agent) }
    let gone = picked != nil && !logins.contains { $0.id == picked }
    return own.count > 1 || gone ? own : []
  }
  /// The account of `choices` in use: the one picked, else the active one. Nil when the picked
  /// one is gone. One picked for another agent is no pick here.
  public static func current(
    _ picked: String?, of choices: [AgentLogin], in logins: [AgentLogin]
  ) -> AgentLogin? {
    if let login = choices.first(where: { $0.id == picked }) { return login }
    if let picked, !logins.contains(where: { $0.id == picked }) { return nil }
    return choices.first(where: \.active)
  }
  /// One or two letters that stand for it beside its agent's logo.
  public var initials: String {
    let words = name.split { !$0.isLetter && !$0.isNumber }
    return words.prefix(2).compactMap(\.first).map { $0.uppercased() }.joined()
  }
}

extension JSONValue {
  /// The account a chat's config names.
  public var account: String? { self["modelOptions"][AgentLogin.option].string }
  /// A chat's config with that account.
  public func settingAccount(to id: String) -> JSONValue {
    var options: [String: JSONValue] = [:]
    if case .object(let kept) = self["modelOptions"] { options = kept }
    options[AgentLogin.option] = .string(id)
    return setting("modelOptions", to: .object(options))
  }
}

extension CloudChatModels {
  /// The connected accounts that pay for this chat's models. The first of an agent's is its own
  /// when the chat names none.
  public var logins: [AgentLogin] {
    var rows: [(id: String, agent: String, name: String)] = []
    for offer in offers?.offers.filter(\.usable) ?? [] {
      guard offer.payer.kind == "connection", let id = offer.payer.connectionId, !id.isEmpty,
        !rows.contains(where: { $0.id == id })
      else { continue }
      let label = offer.payer.label?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
      rows.append(
        (
          id, offer.agent,
          label.isEmpty ? (offer.payer.owner == "workspace" ? "Workspace" : offer.name) : label
        ))
    }
    return AgentLogin.connected(rows)
  }
}

extension AgentLogin {
  static func connected(_ rows: [(id: String, agent: String, name: String)]) -> [AgentLogin] {
    var agents: [String] = []
    for row in rows where !agents.contains(row.agent) { agents.append(row.agent) }
    return agents.flatMap { agent in
      let own = rows.filter { $0.agent == agent }
      return zip(own, distinct(own.map(\.name))).enumerated().map { index, row in
        AgentLogin(id: row.0.id, agent: agent, name: row.1, active: index == 0, cloud: true)
      }
    }
  }
}

extension CloudLaunchOptions {
  /// The accounts a new cloud chat can start on.
  public var logins: [AgentLogin] {
    AgentLogin.connected(
      ["claude-code", "codex", "grok"].flatMap { harness in
        let listed = (context.agentConnections ?? []).filter {
          $0.agent == CloudAgent(harness: harness)?.rawValue && $0.state != "revoked"
        }
        return connections(forHarness: harness).map { row in
          let label = row.accountLabel?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
          let place = listed.firstIndex { $0.connectionId == row.connectionId } ?? 0
          let name =
            !label.isEmpty
            ? label : row.method == "api-key" ? "API key" : "Account \(place + 1)"
          return (
            row.connectionId, harness,
            row.connectionScope == "organization" ? "Workspace · \(name)" : name
          )
        }
      })
  }
}
