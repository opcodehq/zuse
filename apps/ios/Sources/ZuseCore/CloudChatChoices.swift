import Foundation

/// The model, reasoning and permissions picked in cloud chats. A cloud computer refuses a change
/// to a chat's settings; each message carries its own instead. A pick waits here for the next
/// message and shows as the chat's until the chat's saved setting changes, here or on another
/// device.
public struct CloudChatChoices: Codable, Equatable, Sendable {
  public enum Field: String, Codable, CaseIterable, Sendable {
    case model, sandbox, harness
  }
  private struct Pick: Codable, Equatable {
    /// The chat's saved setting when the pick was made; nil while that wasn't known yet.
    let over: String?
    let value: String
  }
  private var picks: [String: [String: Pick]] = [:]
  /// Reasoning picks, kept apart: a level only means something for the model it was picked for, so
  /// each stands until the chat's saved agent, model or level changes.
  private var levels: [String: Pick]?
  /// Account picks, each for the agent it signs in: with another agent's model it waits.
  private var accounts: [String: AccountPick]?
  private struct AccountPick: Codable, Equatable {
    /// The chat's account when this was picked; nil while that wasn't known. The server says it, a
    /// computer's own list may not.
    let over: String?
    let value: String
    let agent: String
  }
  public init() {}

  /// What the next message uses, given the chat's saved setting.
  public func value(_ field: Field, chat: String, saved: String) -> String {
    guard let pick = picks[chat]?[field.rawValue], pick.over ?? saved == saved else {
      return saved
    }
    return pick.value
  }
  public mutating func pick(_ field: Field, _ value: String, chat: String, saved: String?) {
    picks[chat, default: [:]][field.rawValue] =
      value == saved ? nil : Pick(over: saved, value: value)
    if picks[chat]?.isEmpty == true { picks[chat] = nil }
  }
  /// The agent and model the next message uses. They go together: when the chat's saved ones
  /// change elsewhere, neither pick stands.
  public func agent(chat: String, harness: String, model: String) -> (
    harness: String, model: String
  ) {
    let picked = (
      harness: picks[chat]?[Field.harness.rawValue], model: picks[chat]?[Field.model.rawValue]
    )
    if let over = picked.harness?.over, over != harness { return (harness, model) }
    if let over = picked.model?.over, over != model { return (harness, model) }
    return (picked.harness?.value ?? harness, picked.model?.value ?? model)
  }
  private static func reasoningKey(_ config: JSONValue) -> String {
    ["harness", "model", "reasoning"].map { config[$0].string ?? "" }.joined(separator: "\n")
  }
  /// Picks the level the next message uses, or takes the pick back with nil. `config` is the
  /// chat's saved one, when it is known.
  public mutating func pick(reasoning level: String?, chat: String, config: JSONValue?) {
    var levels = levels ?? [:]
    levels[chat] = level.map { Pick(over: config.map(Self.reasoningKey), value: $0) }
    self.levels = levels.isEmpty ? nil : levels
  }
  /// The level picked in a chat.
  public func reasoning(chat: String) -> String? { levels?[chat]?.value }
  /// Picks the account the next message runs on. `config` is the chat's saved one, when it is
  /// known, and `agent` the one the account signs in.
  public mutating func pick(account: String, of agent: String, chat: String, config: JSONValue?) {
    var accounts = accounts ?? [:]
    accounts[chat] =
      config.map { $0.account == account && Self.payer($0) == agent } == true
      ? nil : AccountPick(over: config?.account, value: account, agent: agent)
    self.accounts = accounts.isEmpty ? nil : accounts
  }
  /// The account picked in a chat.
  public func account(chat: String) -> String? { accounts?[chat]?.value }
  private static func payer(_ config: JSONValue) -> String? {
    AgentLogin.payer(agent: config["harness"].string ?? "", model: config["model"].string ?? "")
  }
  /// `config` on another agent or model. The cloud refuses settings the model doesn't have; the
  /// account stays while the same agent's pays.
  private static func moved(_ config: JSONValue, harness: String?, model: String?) -> JSONValue {
    let next = config.setting("harness", to: harness.map(JSONValue.string) ?? .null)
      .setting("model", to: model.map(JSONValue.string) ?? .null)
      .setting("reasoning", to: .null).setting("modelOptions", to: .object([:]))
    guard let account = config.account, payer(next) == payer(config) else { return next }
    return next.settingAccount(to: account)
  }
  /// What is picked in a chat, for a message sent before the chat's saved config is known; nil
  /// when nothing is.
  public func picked(chat: String) -> JSONValue? {
    var chosen = (picks[chat] ?? [:]).mapValues { JSONValue.string($0.value) }
    if let level = levels?[chat] { chosen["reasoning"] = .string(level.value) }
    if let account = accounts?[chat] {
      chosen["account"] = .string(account.value)
      chosen["accountAgent"] = .string(account.agent)
    }
    return chosen.isEmpty ? nil : .object(chosen)
  }
  /// The chat's saved `config` with what was `picked` for one message, whatever the chat runs
  /// with by now.
  public static func with(_ picked: JSONValue, over config: JSONValue) -> JSONValue {
    var next = config
    if picked["sandbox"].string != nil { next = next.setting("sandbox", to: picked["sandbox"]) }
    let harness = picked["harness"].string ?? config["harness"].string
    let model = picked["model"].string ?? config["model"].string
    if harness != config["harness"].string || model != config["model"].string {
      next = moved(next, harness: harness, model: model)
    }
    if let account = picked["account"].string, picked["accountAgent"].string == payer(next) {
      next = next.settingAccount(to: account)
    }
    if picked["reasoning"].string != nil {
      next = next.setting("reasoning", to: picked["reasoning"])
    }
    return next
  }
  /// Takes back everything picked in a chat.
  public mutating func forget(chat: String) {
    picks[chat] = nil
    levels?[chat] = nil
    accounts?[chat] = nil
  }
  /// The chat kept its own settings when a message named `sent`: what was picked for that message
  /// goes, so the chat shows what it runs with. False when another agent or model was picked since.
  public mutating func drop(_ sent: JSONValue, chat: String) -> Bool {
    let agent = [Field.harness, .model].compactMap { field in
      picks[chat]?[field.rawValue].map { (field.rawValue, $0.value) }
    }
    guard !agent.isEmpty, agent.allSatisfy({ sent[$0.0].string == $0.1 }) else { return false }
    forget(chat: chat)
    return true
  }
  /// A session added to a chat starts with what is picked there.
  public mutating func inherit(from chat: String, to session: String) {
    if let chosen = picks[chat] { picks[session] = chosen }
    if let level = levels?[chat] { levels?[session] = level }
    if let account = accounts?[chat] { accounts?[session] = account }
  }
  /// A chat's saved config with its picks.
  public func applied(to config: JSONValue, chat: String) -> JSONValue {
    let saved = (
      harness: config["harness"].string ?? "", model: config["model"].string ?? "",
      sandbox: config["sandbox"].string ?? ""
    )
    let account = config.account
    var config = config
    let sandbox = value(.sandbox, chat: chat, saved: saved.sandbox)
    if sandbox != saved.sandbox { config = config.setting("sandbox", to: .string(sandbox)) }
    let key = Self.reasoningKey(config)
    let level = levels?[chat].flatMap { $0.over ?? key == key ? $0.value : nil }
    let agent = agent(chat: chat, harness: saved.harness, model: saved.model)
    if agent != (saved.harness, saved.model) {
      config = Self.moved(config, harness: agent.harness, model: agent.model)
    }
    if let picked = accounts?[chat], picked.over == nil || account == nil || picked.over == account,
      picked.agent == Self.payer(config)
    {
      config = config.settingAccount(to: picked.value)
    }
    return level.map { config.setting("reasoning", to: .string($0)) } ?? config
  }
  /// Forgets picks made over a setting the chat no longer has.
  public mutating func settle(chat: String, config: JSONValue) {
    guard case .object = config else { return }
    if let level = levels?[chat], level.over != Self.reasoningKey(config) {
      // Picked before the saved config was known, it stands over what that turns out to be.
      pick(reasoning: level.over == nil ? level.value : nil, chat: chat, config: config)
    }
    if let picked = accounts?[chat], let account = config.account, picked.over != account {
      if picked.over == nil {
        pick(account: picked.value, of: picked.agent, chat: chat, config: config)
      } else {
        accounts?[chat] = nil
      }
    }
    guard let before = picks[chat] else { return }
    var chosen = before
    for (key, pick) in before where pick.over == nil {
      let saved = config[key].string ?? ""
      chosen[key] = pick.value == saved ? nil : Pick(over: saved, value: pick.value)
    }
    var kept = chosen.filter { $0.value.over == (config[$0.key].string ?? "") }
    let agent = [Field.harness.rawValue, Field.model.rawValue]
    if agent.contains(where: { chosen[$0] != nil && kept[$0] == nil }) {
      for field in agent { kept[field] = nil }
    }
    if kept != before { picks[chat] = kept.isEmpty ? nil : kept }
  }
}
