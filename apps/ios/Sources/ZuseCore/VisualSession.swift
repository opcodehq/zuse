import Foundation
import Observation

/// What a visual's computer does for it.
@MainActor public protocol VisualHost: AnyObject {
  /// The trees of a new run of the visual, until the reader stops.
  func open(chatID: String, visualID: String) async throws -> AsyncThrowingStream<JSONValue, Error>
  func call(_ method: String, _ params: [String: JSONValue]) async throws -> JSONValue
}

/// A computer over its connection.
@MainActor public final class RPCVisualHost: VisualHost {
  let rpc: RPCClient
  private var device: JSONValue?
  init(_ rpc: RPCClient) { self.rpc = rpc }

  private func target() async throws -> JSONValue {
    if let device { return device }
    let info = try await rpc.call("EngineInfo")
    guard info["capabilities"].array.contains(.string("visual-sessions-v1")) else {
      throw ClientError(VisualSession.update)
    }
    device = info["deviceId"]
    return info["deviceId"]
  }
  public func open(chatID: String, visualID: String) async throws
    -> AsyncThrowingStream<JSONValue, Error>
  {
    try await rpc.stream(
      "OpenVisual",
      [
        "chatId": .string(chatID), "visualId": .string(visualID), "targetDeviceId": try await target(),
      ])
  }
  public func call(_ method: String, _ params: [String: JSONValue]) async throws -> JSONValue {
    var params = params
    params["targetDeviceId"] = try await target()
    return try await rpc.call(method, params)
  }
}

/// One agent visual in a chat. Its script runs on the computer, which allows only a few at a time:
/// one that just shows something is let go once its tree is here, and runs again when a control in
/// it is used.
@MainActor @Observable public final class VisualSession {
  public nonisolated static let update = "Update Zuse on your computer to see this visual here."
  nonisolated static let updatePhone = "Update this app to see this visual."

  public private(set) var tree: VisualNode?
  /// Counts the trees drawn, across runs.
  public private(set) var drawn = 0
  public private(set) var error: String?
  /// A control was used and its tree hasn't come.
  public private(set) var busy = false
  /// Where a slider was dragged to, ahead of the computer.
  public private(set) var slider: (path: String, value: Double)?
  public private(set) var canvases: [String: [VisualDrawing]] = [:]

  @MainActor private final class Run {
    var lease: String?
    var revision = 0
    var job: Task<Void, Never>?
    let started = Date()
    private var waiting: [CheckedContinuation<Void, Error>] = []
    private var outcome: Result<Void, Error>?
    /// Waits for the first tree, or for why there is none.
    func first() async throws {
      if let outcome { return try outcome.get() }
      try await withCheckedThrowingContinuation { waiting.append($0) }
    }
    func settle(_ result: Result<Void, Error>) {
      guard outcome == nil else { return }
      outcome = result
      waiting.forEach { $0.resume(with: result) }
      waiting = []
    }
  }

  private let chatID: String
  private let visualID: String
  @ObservationIgnored private var host: VisualHost?
  @ObservationIgnored private var run: Run?
  @ObservationIgnored private var queued: (node: VisualNode, argument: VisualArgument)?
  /// Someone used it, so its state on the computer is worth keeping.
  @ObservationIgnored private var used = false
  @ObservationIgnored private(set) var shown = false
  var running: Bool { run != nil }

  public init(chatID: String, visualID: String) {
    self.chatID = chatID
    self.visualID = visualID
  }

  /// Shows the visual through `host`, or what is already here while there is none.
  public func show(_ host: VisualHost?) async {
    shown = true
    if self.host !== host {
      self.host = host
      // The computer ended the run with the connection.
      stop()
      error = nil
    }
    guard host != nil, error == nil, tree?.draws ?? true else { return }
    await attempt { try await open() }
  }

  public func hide() {
    shown = false
    if !used { stop() }
  }

  public func retry() async {
    stop()
    error = nil
    if host != nil { await attempt { try await open() } }
  }

  /// Ends the run on the computer. What it last showed stays.
  public func stop() {
    let last = run
    run = nil
    used = false
    queued = nil
    busy = false
    slider = nil
    last?.job?.cancel()
    // Whoever waits for it finds that it has gone.
    last?.settle(.success(()))
  }

  /// Uses the control `node` on screen. Dragging a slider sends only where it is by then.
  public func use(_ node: VisualNode, _ argument: VisualArgument) {
    guard host != nil, error == nil, node.handler(argument) != nil else { return }
    if case .slider(let control) = node.kind, case .number(let value) = argument {
      slider = (node.path, value)
      if busy {
        queued = (node, argument)
        return
      }
      if control.value == value {
        slider = nil
        return
      }
    }
    guard !busy else { return }
    busy = true
    Task {
      await attempt {
        used = true
        try await open()
        let now = tree?.at(node.path).flatMap { $0.kind.sameControl(as: node.kind) ? $0 : nil }
        guard let run, let handler = now?.handler(argument) else {
          busy = false
          slider = nil
          return
        }
        // The next tree frees the controls. An answer that is lost is never asked for again: the
        // visual may have changed already.
        var params = params(run, handler)
        params["argument"] = argument.json
        _ = try await host?.call("ControlVisual", params)
      }
    }
  }

  /// Draws a canvas at `width` points across. False once it can't be drawn.
  public func draw(_ node: VisualNode, width: Double, pointer: (CGPoint, down: Bool)?) async -> Bool
  {
    guard case .canvas(let canvas) = node.kind else { return false }
    guard let run, run.lease != nil, let host else { return true }
    let revision = run.revision
    var params = params(run, canvas.draw)
    params["width"] = .number(min(max(width, 1), 2048))
    params["height"] = .number(canvas.height)
    params["time"] = .number(min(max(Date().timeIntervalSince(run.started), 0), 86_400))
    params["pointer"] =
      pointer.map {
        .object(["x": .number($0.0.x), "y": .number($0.0.y), "down": .bool($0.down)])
      } ?? .null
    do {
      let reply = try await host.call("DrawVisual", params)
      if self.run === run, run.revision == revision {
        canvases[node.path] = reply["commands"].array.compactMap(VisualDrawing.init)
      }
      return true
    } catch {
      // A tree that came meanwhile is drawn next; anything else would fail again.
      return self.run !== run || run.revision != revision
    }
  }

  private func params(_ run: Run, _ handler: Int) -> [String: JSONValue] {
    [
      "lease": .string(run.lease ?? ""), "revision": .number(Double(run.revision)),
      "handler": .number(Double(handler)),
    ]
  }

  private func attempt(_ work: () async throws -> Void) async {
    do { try await work() } catch is CancellationError {} catch { fail(error) }
  }

  /// Starts a run unless there is one, and waits for its first tree.
  private func open() async throws {
    guard let host else { return }
    let run = self.run ?? start(host)
    try await run.first()
    if !used, tree?.draws != true, self.run === run { stop() }
  }

  private func start(_ host: VisualHost) -> Run {
    let run = Run()
    self.run = run
    run.job = Task { [chatID, visualID] in
      do {
        for try await frame in try await host.open(chatID: chatID, visualID: visualID) {
          guard self.run === run else { return }
          try receive(run, frame)
          run.settle(.success(()))
        }
        try Task.checkCancellation()
        throw ClientError("This visual stopped on your computer.")
      } catch {
        guard self.run === run else { return }
        if run.lease == nil {
          self.run = nil
          run.settle(.failure(error))
        } else {
          fail(error)
        }
      }
    }
    return run
  }

  private func receive(_ run: Run, _ frame: JSONValue) throws {
    if let error = frame["error"].string { throw ClientError(error) }
    let first = run.lease == nil
    guard frame["version"].int == 1, let lease = frame["lease"].string,
      let revision = frame["revision"].int, let tree = VisualNode(frame["tree"]),
      first || (lease == run.lease && revision == run.revision + 1)
    else { throw ClientError(Self.updatePhone) }
    run.lease = lease
    run.revision = revision
    self.tree = tree
    drawn += 1
    error = nil
    canvases = canvases.filter { path, _ in
      if case .canvas = tree.at(path)?.kind { true } else { false }
    }
    // The first tree answers no control; the one that opened it is still to be sent.
    if first { return }
    busy = false
    slider = nil
    guard let (node, argument) = queued else { return }
    queued = nil
    if let now = tree.at(node.path), case .slider(let new) = now.kind,
      case .slider(let old) = node.kind, new.matches(old)
    {
      use(now, argument)
    }
  }

  private func fail(_ error: Error) {
    stop()
    self.error = error.localizedDescription
  }
}

extension VisualKind {
  /// Whether two trees have the same sort of control in a place.
  fileprivate func sameControl(as other: VisualKind) -> Bool {
    switch (self, other) {
    case (.button, .button), (.stack, .stack), (.tabs, .tabs), (.toggle, .toggle),
      (.slider, .slider), (.canvas, .canvas):
      true
    default: false
    }
  }
}

/// The visuals of the chats opened lately, so one scrolled back to is there at once.
@MainActor public final class VisualStore {
  public static let shared = VisualStore()
  private var sessions: [String: VisualSession] = [:]
  /// Least lately used first.
  private var order: [String] = []
  private var host: RPCVisualHost?
  public init() {}

  /// The one host of a connection, so a visual knows when it is still the same.
  public func host(for rpc: RPCClient?) -> VisualHost? {
    guard let rpc else { return nil }
    if let host, host.rpc === rpc { return host }
    let new = RPCVisualHost(rpc)
    host = new
    return new
  }

  public func session(chatID: String, visualID: String) -> VisualSession {
    let key = "\(chatID)|\(visualID)"
    let session = sessions[key] ?? VisualSession(chatID: chatID, visualID: visualID)
    sessions[key] = session
    order.removeAll { $0 == key }
    order.append(key)
    if order.count > 48,
      let old = order.first(where: { sessions[$0]?.shown == false && $0 != key })
    {
      sessions.removeValue(forKey: old)?.stop()
      order.removeAll { $0 == old }
    }
    return session
  }

  /// Lets go of what nobody looks at, but for the last one used. The computer runs few visuals at
  /// once, for every phone and window that looks at it.
  public func settle() {
    order.compactMap { sessions[$0] }.filter { !$0.shown && $0.running }.dropLast()
      .forEach { $0.stop() }
  }
}
