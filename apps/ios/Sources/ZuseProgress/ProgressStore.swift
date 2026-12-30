import Foundation

/// The latest update, in a folder the app and its widgets both reach.
public struct ProgressStore: Sendable {
  private let file: URL

  public init(directory: URL) { file = directory.appendingPathComponent("progress.json") }

  #if os(iOS)
    public static let appGroup = "group.com.zuse.sh"
    /// Nil when this build has no app group.
    public static var shared: ProgressStore? {
      FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroup)
        .map(ProgressStore.init)
    }
  #endif

  public func load() -> ProgressUpdate? {
    guard let data = try? Data(contentsOf: file) else { return nil }
    return try? JSONDecoder().decode(ProgressUpdate.self, from: data)
  }
  /// Keeps `update` unless a later one is here already: pushes can overtake each other.
  @discardableResult public func keep(_ update: ProgressUpdate) throws -> Bool {
    if let kept = load(), kept.at > update.at { return false }
    try JSONEncoder().encode(update).write(to: file, options: .atomic)
    return true
  }
  public func erase() { try? FileManager.default.removeItem(at: file) }
}
