import Foundation

/// The model and permissions picked in cloud chats. A cloud computer refuses a change to a chat's
/// settings; each message carries its own instead. A pick waits here for the next message and
/// shows as the chat's until the chat's saved setting changes, here or on another device.
public struct CloudChatChoices: Codable, Equatable, Sendable {
  public enum Field: String, Codable, CaseIterable, Sendable {
    case model, sandbox, harness
  }
  private struct Pick: Codable, Equatable {
    /// The chat's saved setting when the pick was made.
    let over: String
    let value: String
  }
  private var picks: [String: [String: Pick]] = [:]
  public init() {}

  /// What the next message uses, given the chat's saved setting.
  public func value(_ field: Field, chat: String, saved: String) -> String {
    guard let pick = picks[chat]?[field.rawValue], pick.over == saved else { return saved }
    return pick.value
  }
  public mutating func pick(_ field: Field, _ value: String, chat: String, saved: String) {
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
    if let pick = picked.harness, pick.over != harness { return (harness, model) }
    if let pick = picked.model, pick.over != model { return (harness, model) }
    return (picked.harness?.value ?? harness, picked.model?.value ?? model)
  }
  /// A session added to a chat starts with what is picked there.
  public mutating func inherit(from chat: String, to session: String) {
    if let chosen = picks[chat] { picks[session] = chosen }
  }
  /// A chat's saved config with its picks.
  public func applied(to config: JSONValue, chat: String) -> JSONValue {
    let saved = (
      harness: config["harness"].string ?? "", model: config["model"].string ?? "",
      sandbox: config["sandbox"].string ?? ""
    )
    var config = config
    let sandbox = value(.sandbox, chat: chat, saved: saved.sandbox)
    if sandbox != saved.sandbox { config = config.setting("sandbox", to: .string(sandbox)) }
    let agent = agent(chat: chat, harness: saved.harness, model: saved.model)
    guard agent != (saved.harness, saved.model) else { return config }
    // The cloud refuses settings the model doesn't have.
    return config.setting("harness", to: .string(agent.harness))
      .setting("model", to: .string(agent.model))
      .setting("reasoning", to: .null).setting("modelOptions", to: .object([:]))
  }
  /// Forgets picks made over a setting the chat no longer has.
  public mutating func settle(chat: String, config: JSONValue) {
    guard case .object = config, let chosen = picks[chat] else { return }
    var kept = chosen.filter { $0.value.over == (config[$0.key].string ?? "") }
    let agent = [Field.harness.rawValue, Field.model.rawValue]
    if agent.contains(where: { chosen[$0] != nil && kept[$0] == nil }) {
      for field in agent { kept[field] = nil }
    }
    if kept.count != chosen.count { picks[chat] = kept.isEmpty ? nil : kept }
  }
}
