import Foundation

/// A widget an agent made for the Home Screen (`zuse_protocol::phone_widgets`): a described
/// layout, never code.
public struct AgentWidget: Decodable, Hashable, Identifiable, Sendable {
  public enum Tone: String, Decodable, Sendable { case neutral, good, warn, bad }
  public enum Style: String, Decodable, Sendable { case title, body, caption }
  public struct Entry: Hashable, Sendable {
    public let text: String
    public let detail: String?
    /// Draws a checkbox.
    public let done: Bool?
    public let link: URL?
    public let tone: Tone
  }
  public indirect enum Item: Hashable, Sendable {
    case text(String, Style, Tone)
    case number(value: String, label: String, Tone)
    /// `value` goes from 0 to 1; `text` says it in words.
    case gauge(label: String, value: Double, text: String, Tone)
    case list([Entry])
    /// Opens the chat without a link.
    case button(label: String, link: URL?)
    case row([Item])
  }

  public let id: String
  public let title: String
  public let items: [Item]
  /// The chat that last saved it.
  public let chatID: String
  /// Milliseconds since 1970.
  let updatedAt: Int64

  public var updated: Date { Date(timeIntervalSince1970: Double(updatedAt) / 1000) }

  /// Every link it can open.
  var links: [URL] {
    func links(_ item: Item) -> [URL] {
      switch item {
      case .button(_, let link): link.map { [$0] } ?? []
      case .list(let entries): entries.compactMap(\.link)
      case .row(let items): items.flatMap(links)
      case .text, .number, .gauge: []
      }
    }
    return items.flatMap(links)
  }

  /// The widget a chat shows as a card: a UI block that is one `PhoneWidget("…")`.
  public static func card(in spec: String) -> Data? {
    let spec = spec.trimmingCharacters(in: .whitespacesAndNewlines)
    let start = "root = PhoneWidget("
    guard spec.hasPrefix(start), spec.hasSuffix(")"),
      let json = try? JSONDecoder().decode(
        String.self, from: Data(spec.dropFirst(start.count).dropLast().utf8))
    else { return nil }
    return Data(json.utf8)
  }
}

// MARK: - Reading, without what this version doesn't know

private struct Lenient<Value: Decodable>: Decodable {
  let value: Value?
  init(from decoder: Decoder) { value = try? Value(from: decoder) }
}

extension KeyedDecodingContainer {
  fileprivate func known<Value: Decodable>(_ key: Key) throws -> [Value] {
    try decode([Lenient<Value>].self, forKey: key).compactMap(\.value)
  }
  fileprivate func tone(_ key: Key) -> AgentWidget.Tone {
    (try? decodeIfPresent(AgentWidget.Tone.self, forKey: key)) ?? .neutral
  }
  /// Only whole https addresses: they open in the browser.
  fileprivate func link(_ key: Key) -> URL? {
    guard let text = try? decodeIfPresent(String.self, forKey: key), let url = URL(string: text),
      url.scheme?.lowercased() == "https", url.host()?.isEmpty == false
    else { return nil }
    return url
  }
}

extension AgentWidget {
  private enum Keys: String, CodingKey { case id, title, items, chatId, updatedAt }
  public init(from decoder: Decoder) throws {
    let widget = try decoder.container(keyedBy: Keys.self)
    id = try widget.decode(String.self, forKey: .id)
    title = try widget.decode(String.self, forKey: .title)
    items = try widget.known(.items)
    chatID = try widget.decode(String.self, forKey: .chatId)
    updatedAt = try widget.decode(Int64.self, forKey: .updatedAt)
  }
}

extension AgentWidget.Entry: Decodable {
  private enum Keys: String, CodingKey { case text, detail, done, link, tone }
  public init(from decoder: Decoder) throws {
    let entry = try decoder.container(keyedBy: Keys.self)
    text = try entry.decode(String.self, forKey: .text)
    detail = try entry.decodeIfPresent(String.self, forKey: .detail)
    done = try entry.decodeIfPresent(Bool.self, forKey: .done)
    link = entry.link(.link)
    tone = entry.tone(.tone)
  }
}

extension AgentWidget.Item: Decodable {
  private enum Keys: String, CodingKey { case type, text, style, tone, value, label, link, items }
  private enum Kind: String, Decodable { case text, number, gauge, list, button, row }
  public init(from decoder: Decoder) throws {
    let item = try decoder.container(keyedBy: Keys.self)
    switch try item.decode(Kind.self, forKey: .type) {
    case .text:
      self = .text(
        try item.decode(String.self, forKey: .text),
        (try? item.decodeIfPresent(AgentWidget.Style.self, forKey: .style)) ?? .body,
        item.tone(.tone))
    case .number:
      self = .number(
        value: try item.decode(String.self, forKey: .value),
        label: try item.decode(String.self, forKey: .label), item.tone(.tone))
    case .gauge:
      let value = min(max(try item.decode(Double.self, forKey: .value), 0), 1)
      self = .gauge(
        label: try item.decode(String.self, forKey: .label), value: value,
        text: try item.decodeIfPresent(String.self, forKey: .text)
          ?? "\(Int((value * 100).rounded()))%",
        item.tone(.tone))
    case .list: self = .list(try item.known(.items))
    case .button:
      self = .button(label: try item.decode(String.self, forKey: .label), link: item.link(.link))
    case .row: self = .row(try item.known(.items))
    }
  }
}

extension AgentWidget {
  /// For the widget gallery and for trying things out.
  public static let sample = AgentWidget(
    id: "sample", title: "Open pull requests",
    items: [
      .row([
        .number(value: "4", label: "Open", .neutral), .number(value: "1", label: "Failed", .bad),
        .number(value: "2", label: "To review", .neutral),
      ]),
      .list([
        Entry(
          text: "Fix the login page", detail: "Checks failed", done: nil, link: nil, tone: .bad),
        Entry(
          text: "Add dark mode to the charts", detail: "Approved", done: nil, link: nil, tone: .good),
        Entry(
          text: "Update the setup guide", detail: "In review", done: nil, link: nil, tone: .neutral),
      ]),
    ], chatID: "sample", updatedAt: Int64(Date.now.timeIntervalSince1970 * 1000))
}
