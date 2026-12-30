import Foundation

/// The widgets this phone knows, in a folder the app and its widgets both reach. They are kept
/// as they came, so a newer version of the app can draw more of them. What changes the store says
/// whether it did.
public struct AgentWidgetStore: Sendable {
  private struct Kept: Codable, Equatable {
    /// The computer that has it, or `cloud`.
    let source: String
    let json: Data
    var widget: AgentWidget? { try? JSONDecoder().decode(AgentWidget.self, from: json) }
  }
  private struct Contents: Codable, Equatable {
    var kept: [Kept] = []
    /// The one the person last asked to add: a new Home Screen widget starts with it.
    var chosen: String?
  }
  /// Cloud chats have no computer to ask for their widgets: those a person adds are kept.
  public static let cloud = "cloud"

  private let file: URL
  public init(directory: URL) { file = directory.appendingPathComponent("agent-widgets.json") }

  #if os(iOS)
    /// Nil when this build has no app group.
    public static var shared: AgentWidgetStore? {
      FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: "group.com.zuse.sh")
        .map(AgentWidgetStore.init)
    }
  #endif

  /// The last saved first.
  public func all() -> [AgentWidget] {
    var newest: [String: AgentWidget] = [:]
    for widget in load().kept.compactMap(\.widget)
    where widget.updatedAt >= newest[widget.id]?.updatedAt ?? .min { newest[widget.id] = widget }
    return newest.values.sorted { ($0.updatedAt, $0.id) > ($1.updatedAt, $1.id) }
  }
  public func widget(_ id: String) -> AgentWidget? { all().first { $0.id == id } }
  /// What a new Home Screen widget shows until the person picks another.
  public func chosen() -> AgentWidget? {
    let widgets = all()
    let chosen = load().chosen
    return widgets.first { $0.id == chosen } ?? widgets.first
  }
  public func source(of id: String) -> String? {
    load().kept.first { $0.widget?.id == id }?.source
  }

  /// Everything a computer has now: what it deleted is gone here too.
  @discardableResult public func replace(_ source: String, with widgets: [Data]) throws -> Bool {
    try change { contents in
      contents.kept.removeAll { $0.source == source }
      contents.kept += widgets.map { Kept(source: source, json: $0) }
    }
  }
  /// Takes over a widget a chat shows, when it is newer than the one here.
  @discardableResult public func update(_ json: Data) throws -> Bool {
    guard let widget = Kept(source: "", json: json).widget else { return false }
    return try change { contents in
      for (index, kept) in contents.kept.enumerated() {
        guard let old = kept.widget, old.id == widget.id, old.updatedAt < widget.updatedAt
        else { continue }
        contents.kept[index] = Kept(source: kept.source, json: json)
      }
    }
  }
  /// The person wants this one on the Home Screen.
  @discardableResult public func choose(_ json: Data, from source: String) throws -> Bool {
    guard let widget = Kept(source: source, json: json).widget else { return false }
    let newer = try update(json)
    let added = try change { contents in
      contents.chosen = widget.id
      if !contents.kept.contains(where: { $0.widget?.id == widget.id }) {
        contents.kept.append(Kept(source: source, json: json))
      }
    }
    return newer || added
  }
  @discardableResult public func choose(_ id: String) throws -> Bool {
    try change { $0.chosen = id }
  }
  @discardableResult public func remove(_ id: String) throws -> Bool {
    try change { $0.kept.removeAll { $0.widget?.id == id } }
  }
  /// Computers were removed, or the account signed out.
  @discardableResult public func forget(from gone: (_ source: String) -> Bool) throws -> Bool {
    try change { $0.kept.removeAll { gone($0.source) } }
  }

  private func load() -> Contents {
    (try? Data(contentsOf: file)).flatMap { try? JSONDecoder().decode(Contents.self, from: $0) }
      ?? Contents()
  }
  /// Whether anything changed.
  private func change(_ body: (inout Contents) -> Void) throws -> Bool {
    let before = load()
    var contents = before
    body(&contents)
    guard contents != before else { return false }
    try JSONEncoder().encode(contents).write(to: file, options: .atomic)
    return true
  }
}

/// A link on a widget, which opens the app first. It names the widget, so nothing but the links
/// the phone has from an agent can be opened this way.
public enum AgentWidgetLink {
  public static func url(_ link: URL, on widget: AgentWidget) -> URL {
    var url = URLComponents()
    url.scheme = "zuse"
    url.host = "widget"
    url.path = "/" + widget.id
    url.queryItems = [URLQueryItem(name: "link", value: link.absoluteString)]
    return url.url!
  }
  public static func target(of url: URL, in store: AgentWidgetStore) -> URL? {
    guard url.scheme == "zuse", url.host() == "widget",
      let parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
      let link = parts.queryItems?.first(where: { $0.name == "link" })?.value
    else { return nil }
    return store.widget(String(parts.path.dropFirst()))?.links.first { $0.absoluteString == link }
  }
}
