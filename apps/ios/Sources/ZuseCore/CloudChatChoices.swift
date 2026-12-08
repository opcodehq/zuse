import Foundation

/// The model and permissions picked in cloud chats. A cloud computer refuses a change to a chat's
/// settings; each message carries its own instead. A pick waits here for the next message and
/// shows as the chat's until the chat's saved setting changes, here or on another device.
public struct CloudChatChoices: Codable, Equatable, Sendable {
  public enum Field: String, Codable, CaseIterable, Sendable {
    case model, sandbox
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
  /// A session added to a chat starts with what is picked there.
  public mutating func inherit(from chat: String, to session: String) {
    if let chosen = picks[chat] { picks[session] = chosen }
  }
  /// A chat's saved config with its picks.
  public func applied(to config: JSONValue, chat: String) -> JSONValue {
    Field.allCases.reduce(config) { config, field in
      let saved = config[field.rawValue].string ?? ""
      let value = value(field, chat: chat, saved: saved)
      return value == saved ? config : config.setting(field.rawValue, to: .string(value))
    }
  }
  /// Forgets picks made over a setting the chat no longer has.
  public mutating func settle(chat: String, config: JSONValue) {
    guard case .object = config, let chosen = picks[chat] else { return }
    let kept = chosen.filter { $0.value.over == (config[$0.key].string ?? "") }
    if kept.count != chosen.count { picks[chat] = kept.isEmpty ? nil : kept }
  }
}
