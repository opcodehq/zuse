import Foundation

#if canImport(FoundationNetworking)
  import FoundationNetworking
#endif

/// What the interface shows about a paired connection. Contains no secrets.
public struct PairedRouteStatus: Sendable, Equatable {
  public let state: String
  public let kind: RouteKind?
  public let label: String?
  public let rttMs: Int?
  public let resumable: Bool
  /// Every route known to this computer, best kind first.
  public let routes: [ComputerRoute]

  public init(
    state: String, kind: RouteKind?, label: String?, rttMs: Int?, resumable: Bool,
    routes: [ComputerRoute] = []
  ) {
    self.state = state
    self.kind = kind
    self.label = label
    self.rttMs = rttMs
    self.resumable = resumable
    self.routes = routes
  }
}

/// Lets the app tell live paired connections that the network may have changed.
public enum PairedNetwork {
  private static let lock = NSLock()
  nonisolated(unsafe) private static var listeners: [UUID: @Sendable () -> Void] = [:]
  /// Learned routes are kept here between launches. They hold no secrets.
  nonisolated(unsafe) private static var directory: String?

  public static func setRoutesDirectory(_ path: String) {
    lock.withLock { directory = path }
  }
  static var routesDirectory: String? { lock.withLock { directory } }
  public static func changed() {
    let current = lock.withLock { Array(listeners.values) }
    for listener in current { listener() }
  }
  static func observe(_ listener: @escaping @Sendable () -> Void) -> UUID {
    let token = UUID()
    lock.withLock { listeners[token] = listener }
    return token
  }
  static func remove(_ token: UUID) {
    lock.withLock { listeners[token] = nil }
  }
}

/// Owns the sockets of one paired connection. The Rust link decides which
/// routes to open, when to move and what to resend; this only performs that.
actor PairedTransport {
  private let bridge: NativePairing
  private let link: String
  /// The computer's identity, so all its pairings share one route memory.
  private let place: String?
  private let session: URLSession
  private let onRoute: (@Sendable (PairedRouteStatus) -> Void)?
  private var handle: JSONValue = .null
  private var sockets: [Int: URLSessionWebSocketTask] = [:]
  private var socketEndpoints: [Int: String] = [:]
  /// Dials waiting for the embedded Tailscale node to be usable.
  private var held: [Int: Task<Void, Never>] = [:]
  private var lastAttemptDetail: String?
  private var readers: [Int: Task<Void, Never>] = [:]
  private var writeTails: [Int: Task<Void, Error>] = [:]
  private var wake: Task<Void, Never>?
  private var observer: UUID?
  private var started = false
  private var connected = false
  private var closed = false
  private var starters: [CheckedContinuation<Void, Error>] = []
  private var deliveries: [Data] = []
  private var receiver: CheckedContinuation<Data, Error>?
  /// Why the link gave up, when it says.
  private var endedReason: String?

  init(
    link: String, place: String? = nil, session: URLSession,
    onRoute: (@Sendable (PairedRouteStatus) -> Void)? = nil
  ) throws {
    self.link = link
    self.place = place
    self.session = session
    self.onRoute = onRoute
    bridge = try NativePairing()
  }
  nonisolated var transport: RPCTransport {
    RPCTransport(
      start: {}, receive: { try await self.receive() }, send: { try await self.send($0) },
      close: { Task { await self.close() } })
  }

  private func request(_ op: String, fields: [String: JSONValue] = [:]) {
    guard !closed, handle != .null else { return }
    var value = fields
    value["op"] = .string(op)
    value["handle"] = handle
    do { apply(try bridge.request(value)) } catch { fail() }
  }
  private func ensureStarted() async throws {
    guard !closed else { throw ClientError("Paired connection closed.") }
    if connected { return }
    if !started {
      started = true
      var open: [String: JSONValue] = ["op": .string("linkOpen"), "link": .string(link)]
      if let store = PairedNetwork.routesDirectory {
        open["store"] = .string(store)
        if let place, !place.isEmpty { open["place"] = .string(place) }
      }
      ZuseTrace.log(
        "link", "open invitation=\(ZuseTrace.redact(link)) savedRoutes=\(open["store"] != nil)")
      do {
        let result = try bridge.request(open)
        handle = result["handle"]
        observer = PairedNetwork.observe { [weak self] in
          Task { await self?.networkChanged() }
        }
        apply(result)
      } catch {
        ZuseTrace.log("link", "linkOpen rejected by bridge: \(error)")
        fail()
        throw ClientError("Paired connection unavailable. Reconnect with a valid invitation.")
      }
    }
    if connected { return }
    try await withCheckedThrowingContinuation { starters.append($0) }
  }
  private func networkChanged() {
    ZuseTrace.log("link", "network changed → re-evaluating routes")
    request("linkNetworkChanged")
  }

  private func apply(_ result: JSONValue) {
    for entry in result["open"].array {
      if let id = entry["socket"].int, let url = entry["url"].string {
        ZuseTrace.log("link", "socket \(id) dial \(ZuseTrace.redact(url))")
        open(id, url)
      }
    }
    for entry in result["close"].array {
      if let id = entry.int {
        ZuseTrace.log("link", "socket \(id) closed by link")
        discard(id)
      }
    }
    for entry in result["write"].array {
      guard let id = entry["socket"].int else { continue }
      write(id, entry["records"].array.compactMap { $0.string.flatMap { Data(base64Encoded: $0) } })
    }
    for entry in result["deliver"].array {
      guard let data = entry.string.flatMap({ Data(base64Encoded: $0) }) else { continue }
      if let waiting = receiver {
        receiver = nil
        waiting.resume(returning: data)
      } else {
        deliveries.append(data)
      }
    }
    let status = result["status"]
    if let state = status["state"].string {
      onRoute?(
        PairedRouteStatus(
          state: state, kind: status["kind"].string.flatMap(RouteKind.init(rawValue:)),
          label: status["label"].string, rttMs: status["rttMs"].int,
          resumable: status["resumable"].bool,
          routes: status["routes"].array.compactMap {
            ComputerRoute(
              kind: $0["kind"].string.flatMap(RouteKind.init(rawValue:)),
              origin: $0["origin"].string, answers: $0["answers"].bool)
          }))
    }
    if result["connected"].bool, !connected {
      ZuseTrace.log(
        "link", "connected kind=\(status["kind"].string ?? "-") \(status["label"].string ?? "")")
    }
    if result["connected"].bool {
      connected = true
      let waiting = starters
      starters = []
      for starter in waiting { starter.resume() }
    }
    if let reason = result["ended"].string {
      ZuseTrace.log("link", "ended: \(reason)")
      endedReason = reason
      handle = .null
      fail()
      return
    }
    schedule(after: result["waitMs"].int ?? 1000)
  }
  private func schedule(after milliseconds: Int) {
    wake?.cancel()
    wake = Task { [weak self] in
      try? await Task.sleep(for: .milliseconds(milliseconds))
      guard !Task.isCancelled else { return }
      await self?.tick()
    }
  }
  private func tick() { request("linkTick") }

  private func open(_ id: Int, _ address: String) {
    guard let rawURL = URL(string: address) else {
      request("linkSocketClosed", fields: ["socket": .number(Double(id))])
      return
    }
    guard TailnetManager.shared.holds(rawURL) else {
      dial(id, rawURL)
      return
    }
    held[id] = Task { [weak self] in
      await TailnetManager.shared.ready(for: rawURL)
      await self?.release(id, rawURL)
    }
  }
  private func release(_ id: Int, _ url: URL) {
    // Gone if the link gave up on this socket meanwhile.
    guard !closed, held.removeValue(forKey: id) != nil else { return }
    // The wait must not use up the time the link allows for connecting.
    request("linkSocketDialing", fields: ["socket": .number(Double(id))])
    guard !closed else { return }
    dial(id, url)
  }
  private func dial(_ id: Int, _ rawURL: URL) {
    let endpoint = Self.formatEndpoint(rawURL)
    let (url, activeSession) = TailnetManager.shared.webSocketSession(
      for: rawURL, fallback: session)
    let socket = activeSession.webSocketTask(with: url)
    socket.maximumMessageSize = 65_535
    socket.resume()
    sockets[id] = socket
    socketEndpoints[id] = endpoint
    readers[id] = Task { [weak self] in
      do {
        while !Task.isCancelled {
          guard case .data(let record) = try await socket.receive(), record.count <= 65_535 else {
            throw ClientError("The paired host sent an invalid record.")
          }
          await self?.received(id, record)
        }
      } catch {
        let reason = Self.classifySocketError(error)
        ZuseTrace.log("link", "socket \(id) (\(endpoint)) failed: \(reason) — \(error.localizedDescription)")
        await self?.recordAttemptFailure(id, reason: reason)
        await self?.socketClosed(id)
      }
    }
    // URLSession queues writes until the upgrade completes.
    request("linkSocketOpened", fields: ["socket": .number(Double(id))])
  }
  private func received(_ id: Int, _ record: Data) {
    guard sockets[id] != nil else { return }
    request(
      "linkRecord",
      fields: ["socket": .number(Double(id)), "record": .string(record.base64EncodedString())])
  }
  private func socketClosed(_ id: Int) {
    guard sockets[id] != nil else { return }
    discard(id)
    request("linkSocketClosed", fields: ["socket": .number(Double(id))])
  }
  private func write(_ id: Int, _ records: [Data]) {
    guard let socket = sockets[id], !records.isEmpty else { return }
    let previous = writeTails[id]
    writeTails[id] = Task { [weak self] in
      try await previous?.value
      do {
        for record in records {
          try Task.checkCancellation()
          try await socket.send(.data(record))
        }
      } catch {
        await self?.socketClosed(id)
        throw error
      }
    }
  }
  private func recordAttemptFailure(_ id: Int, reason: String) {
    let endpoint = socketEndpoints[id]
    lastAttemptDetail = endpoint.map { "\($0) · \(reason)" } ?? reason
  }
  private static func formatEndpoint(_ url: URL) -> String {
    let host = url.host ?? url.absoluteString
    if let port = url.port { return "\(host):\(port)" }
    return host
  }
  private static func classifySocketError(_ error: Error) -> String {
    let ns = error as NSError
    if ns.domain == NSURLErrorDomain {
      switch ns.code {
      case NSURLErrorTimedOut: return "timed out"
      case NSURLErrorCannotConnectToHost: return "connection refused or blocked"
      case NSURLErrorNetworkConnectionLost: return "connection dropped"
      case NSURLErrorNotConnectedToInternet: return "phone is offline"
      case NSURLErrorCannotFindHost, NSURLErrorDNSLookupFailed: return "host not found"
      case NSURLErrorSecureConnectionFailed, NSURLErrorServerCertificateUntrusted:
        return "TLS handshake failed"
      default: break
      }
    }
    if ns.domain == NSPOSIXErrorDomain {
      switch ns.code {
      case Int(ECONNREFUSED): return "connection refused"
      case Int(ETIMEDOUT): return "timed out"
      case Int(EHOSTUNREACH), Int(ENETUNREACH): return "no route to host"
      case Int(EACCES), Int(EPERM): return "blocked by Local Network permission"
      default: break
      }
    }
    return error.localizedDescription
  }
  private func discard(_ id: Int) {
    held.removeValue(forKey: id)?.cancel()
    readers.removeValue(forKey: id)?.cancel()
    writeTails.removeValue(forKey: id)?.cancel()
    socketEndpoints.removeValue(forKey: id)
    sockets.removeValue(forKey: id)?.cancel(with: .goingAway, reason: nil)
  }

  private func send(_ data: Data) async throws {
    try await ensureStarted()
    guard !closed, handle != .null else { throw ClientError("Paired connection closed.") }
    do {
      let result = try bridge.request([
        "op": .string("linkSend"), "handle": handle,
        "payload": .string(data.base64EncodedString()),
      ])
      guard result["accepted"].bool else { throw ClientError("Paired connection closed.") }
      apply(result)
    } catch {
      fail()
      throw ClientError("Paired connection closed.")
    }
  }
  private func receive() async throws -> Data {
    do { try await ensureStarted() } catch let error as ClientError
      where error.code == ClientError.computerUnreachable
    {
      throw error
    } catch {
      throw ClientError("Paired connection unavailable. Reconnect with a valid invitation.")
    }
    if !deliveries.isEmpty { return deliveries.removeFirst() }
    guard !closed else { throw ClientError("Paired connection closed.") }
    return try await withCheckedThrowingContinuation { receiver = $0 }
  }

  private func fail() {
    guard !closed else { return }
    ZuseTrace.log("link", "closed (starters waiting: \(starters.count))")
    closed = true
    if let observer { PairedNetwork.remove(observer) }
    observer = nil
    wake?.cancel()
    for id in Array(sockets.keys) + Array(held.keys) { discard(id) }
    // No route answered: the computer is off, asleep or on another network, not a bad invitation.
    let unreachableMessage =
      lastAttemptDetail.map { "No answer on any saved route (tried \($0))." }
      ?? "No answer on any saved route."
    let error =
      endedReason == "unreachable"
      ? ClientError(unreachableMessage, code: ClientError.computerUnreachable)
      : ClientError("Paired connection closed.")
    let waiting = starters
    starters = []
    for starter in waiting { starter.resume(throwing: error) }
    receiver?.resume(throwing: error)
    receiver = nil
    if handle != .null {
      _ = try? bridge.request(["op": .string("linkClose"), "handle": handle])
      handle = .null
    }
  }
  func close() { fail() }
}
