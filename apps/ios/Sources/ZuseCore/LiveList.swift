import Foundation

/// Folds a host list watch: a full list first, then only the rows that changed. Hosts without
/// keyed updates send the full list every time, which also folds.
public struct KeyedRows: Sendable, Equatable {
  public private(set) var rows: [JSONValue] = []
  private let key: String
  public init(key: String) { self.key = key }

  /// Applies one frame, or leaves the rows untouched and throws when it doesn't fit them.
  public mutating func apply(_ frame: JSONValue) throws {
    if case .array(let all) = frame {
      rows = all
      return
    }
    if case .array(let all) = frame["reset"] {
      rows = all
      return
    }
    let removed = Set(frame["remove"].array.compactMap(\.string))
    var ids: [String] = []
    var byID: [String: JSONValue] = [:]
    for row in rows {
      guard let id = row[key].string, byID[id] == nil else { throw Self.mismatch }
      byID[id] = row
      if !removed.contains(id) { ids.append(id) }
    }
    for id in removed { byID[id] = nil }
    for row in frame["upsert"].array {
      guard let id = row[key].string else { throw Self.mismatch }
      if byID.updateValue(row, forKey: id) == nil { ids.append(id) }
    }
    if case .array(let order) = frame["order"] {
      let next = order.compactMap(\.string)
      guard next.count == ids.count, Set(next) == Set(ids) else { throw Self.mismatch }
      ids = next
    }
    guard frame["count"].int == ids.count else { throw Self.mismatch }
    rows = ids.compactMap { byID[$0] }
  }
  private static let mismatch = ClientError("The list changed unexpectedly.", code: "list-mismatch")
}

/// One of the host's lists (chats, projects, running work), held in memory and kept current over
/// a single subscription for as long as its connection lives. The first read opens it; every
/// later read is immediate.
public actor LiveList {
  private let method: String
  private let key: String
  private weak var rpc: RPCClient?
  private var folded: KeyedRows?
  private var watch: Task<Void, Never>?
  private var observers: [UUID: AsyncThrowingStream<[JSONValue], Error>.Continuation] = [:]

  init(_ method: String, key: String, rpc: RPCClient) {
    self.method = method
    self.key = key
    self.rpc = rpc
  }

  /// The rows now, waiting for the host's first answer if they haven't been read yet.
  public func rows() async throws -> [JSONValue] {
    if let folded { return folded.rows }
    for try await rows in updates() { return rows }
    throw CancellationError()
  }
  public func row(_ id: String) async throws -> JSONValue? {
    try await rows().first { $0[key].string == id }
  }
  /// The rows now and after every change. A slow reader skips to the newest.
  public func updates() -> AsyncThrowingStream<[JSONValue], Error> {
    let (stream, continuation) = AsyncThrowingStream<[JSONValue], Error>.makeStream(
      bufferingPolicy: .bufferingNewest(1))
    let id = UUID()
    observers[id] = continuation
    continuation.onTermination = { [weak self] _ in Task { await self?.forget(id) } }
    if let folded { continuation.yield(folded.rows) }
    if watch == nil { watch = Task { await self.follow() } }
    return stream
  }
  /// Waits until a change the caller just made shows up in the rows; false if it doesn't in time.
  @discardableResult public func wait(
    within limit: Duration = .seconds(5), until shows: @escaping @Sendable ([JSONValue]) -> Bool
  ) async -> Bool {
    let updates = updates()
    return await withTaskGroup(of: Bool.self) { group in
      group.addTask {
        do { for try await rows in updates where shows(rows) { return true } } catch {}
        return false
      }
      group.addTask {
        try? await Task.sleep(for: limit)
        return false
      }
      let shown = await group.next() ?? false
      group.cancelAll()
      return shown
    }
  }

  private func forget(_ id: UUID) { observers[id] = nil }
  private func follow() async {
    var failure: Error = ClientError("The connection is unavailable.")
    while let stream = await open(&failure) {
      // A frame that doesn't fit what is held starts over from a full list.
      var fitted = false
      do {
        var fold = KeyedRows(key: key)
        for try await frame in stream {
          try fold.apply(frame)
          fitted = true
          folded = fold
          for observer in observers.values { observer.yield(fold.rows) }
        }
        failure = ClientError("The list stopped updating.")
        break
      } catch let error as ClientError where error.code == "list-mismatch" && fitted {
        ZuseTrace.log("list", "\(method) lost its place; reading it again")
      } catch {
        failure = error
        break
      }
    }
    // The next read opens it again.
    folded = nil
    watch = nil
    let ended = observers
    observers = [:]
    for observer in ended.values { observer.finish(throwing: failure) }
  }
  private func open(_ failure: inout Error) async -> AsyncThrowingStream<JSONValue, Error>? {
    guard let rpc else { return nil }
    do { return try await rpc.stream(method, ["delta": .bool(true)]) } catch {
      failure = error
      return nil
    }
  }
}
