import Foundation

/// One file of a `Share`.
public struct SharedFile: Codable, Equatable, Identifiable, Sendable {
  public let id: String
  public let name: String
  /// Its uniform type identifier.
  public let type: String
  /// Why it can't go into a message; nil while it can be tried.
  public var problem: String?
  /// Its size, once all of it is on this device.
  public internal(set) var bytes: Int?
  public var ready: Bool { bytes != nil }

  /// Whether it is here is for the disk to say, not the record.
  private enum CodingKeys: CodingKey { case id, name, type, problem }

  public init(name: String, type: String) {
    id = UUID().uuidString
    self.name = name
    self.type = type
  }
}

/// Text, links and files another app shared, kept until a message has all of it.
public struct Share: Codable, Equatable, Identifiable, Sendable {
  /// The `target` of a share that goes into a new chat.
  public static let newChat = "new"

  public let id: String
  public let createdAt: Date
  public var text: String
  public var files: [SharedFile]
  /// The chat it goes to, or `newChat`; nil until someone picks one.
  public var target: String?
  /// The share extension is still copying its files.
  public internal(set) var arriving = false

  private enum CodingKeys: CodingKey { case id, createdAt, text, files, target }
}

/// Shares on their way into a chat, each in a folder the app and its share extension both reach.
///
/// The extension writes down what was shared before it copies any file, so a share cut short keeps
/// everything that arrived and says what didn't. After that only the app changes the record: a file
/// is here once it is in the folder. Nothing leaves until the app says a message has it.
public struct ShareInbox: Sendable {
  public static let appGroup = "group.com.zuse.sh"
  /// Brings the app forward to ask which chat a share is for.
  public static let link = URL(string: "zuse://share")!
  public static let lost = "It didn’t get here. Share it again."
  /// An extension that hasn't said it is still copying for this long was ended by the system.
  static let patience: TimeInterval = 20

  private static let record = "share.json"
  private static let copying = "copying"
  private let directory: URL

  public init(directory: URL) { self.directory = directory }

  #if os(iOS)
    /// The inbox both sides see; nil when this build has no app group.
    public static var shared: ShareInbox? {
      FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroup)
        .map { ShareInbox(directory: $0.appendingPathComponent("Shares", isDirectory: true)) }
    }
  #endif

  // MARK: Arriving

  /// Writes down a share whose files are still to be copied. `finish` ends that.
  public func begin(text: String, files: [SharedFile], now: Date = Date()) throws -> Share {
    let share = Share(
      id: UUID().uuidString, createdAt: now, text: text, files: files, arriving: true)
    // Hidden until its record is in it.
    let draft = directory.appendingPathComponent("." + share.id, isDirectory: true)
    try FileManager.default.createDirectory(at: draft, withIntermediateDirectories: true)
    try Data().write(to: draft.appendingPathComponent(Self.copying))
    try save(share, in: draft)
    try FileManager.default.moveItem(at: draft, to: folder(share.id))
    return share
  }
  /// Copies a file into a share. It counts as here only when all of it is.
  public func add(_ source: URL, as file: SharedFile, to share: Share) throws {
    guard try source.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true else {
      throw CocoaError(.fileReadUnsupportedScheme)
    }
    let part = folder(share.id).appendingPathComponent(file.id + ".part")
    do {
      try FileManager.default.copyItem(at: source, to: part)
      try FileManager.default.moveItem(at: part, to: url(of: file, in: share))
    } catch {
      try? FileManager.default.removeItem(at: part)
      throw error
    }
  }
  /// Says the copying goes on. Needed more often than every `patience` seconds.
  public func keepArriving(_ share: Share, now: Date = Date()) {
    try? FileManager.default.setAttributes(
      [.modificationDate: now], ofItemAtPath: marker(share.id).path)
  }
  /// No more files are coming.
  public func finish(_ share: Share) {
    try? FileManager.default.removeItem(at: marker(share.id))
  }

  // MARK: Waiting

  /// Everything still waiting, oldest first.
  public func shares(now: Date = Date()) -> [Share] {
    let folders =
      (try? FileManager.default.contentsOfDirectory(
        at: directory, includingPropertiesForKeys: nil, options: .skipsHiddenFiles)) ?? []
    return folders.compactMap { folder in
      guard let share = load(folder.lastPathComponent, now: now) else {
        try? FileManager.default.removeItem(at: folder)
        return nil
      }
      return share
    }
    .sorted { $0.createdAt < $1.createdAt }
  }
  /// Changes a share's record. One with nothing left in it is done.
  public func update(_ id: String, _ edit: (inout Share) -> Void) throws {
    guard var share = load(id, now: Date()) else { return }
    let before = Set(share.files.map(\.id))
    edit(&share)
    guard !share.text.isEmpty || !share.files.isEmpty else { return remove(id) }
    try save(share, in: folder(id))
    for file in before.subtracting(share.files.map(\.id)) {
      try? FileManager.default.removeItem(at: folder(id).appendingPathComponent(file))
    }
  }
  public func remove(_ id: String) { try? FileManager.default.removeItem(at: folder(id)) }
  /// Where a file that is here is kept.
  public func url(of file: SharedFile, in share: Share) -> URL {
    folder(share.id).appendingPathComponent(file.id)
  }

  // MARK: Records

  private func folder(_ id: String) -> URL {
    directory.appendingPathComponent(id, isDirectory: true)
  }
  private func marker(_ id: String) -> URL { folder(id).appendingPathComponent(Self.copying) }
  private func save(_ share: Share, in folder: URL) throws {
    try JSONEncoder().encode(share)
      .write(to: folder.appendingPathComponent(Self.record), options: .atomic)
  }
  private func load(_ id: String, now: Date) -> Share? {
    guard let data = try? Data(contentsOf: folder(id).appendingPathComponent(Self.record)),
      var share = try? JSONDecoder().decode(Share.self, from: data)
    else { return nil }
    let seen = try? attributes(marker(id))[.modificationDate] as? Date
    let copying = seen.map { now.timeIntervalSince($0) < Self.patience } ?? false
    for index in share.files.indices {
      let size = try? attributes(url(of: share.files[index], in: share))[.size] as? NSNumber
      share.files[index].bytes = size?.intValue
      if size == nil {
        share.files[index].problem = copying ? nil : Self.lost
      } else if share.files[index].problem == Self.lost {
        // The system let the extension go on after all.
        share.files[index].problem = nil
      }
    }
    share.arriving = copying && share.files.contains { !$0.ready }
    return share
  }
  private func attributes(_ url: URL) throws -> [FileAttributeKey: Any] {
    try FileManager.default.attributesOfItem(atPath: url.path)
  }
}
