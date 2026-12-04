import Foundation

/// Work belongs to a restored session, and a late completion must not change another session.
public struct SessionActivity: Sendable {
  public enum Operation: Hashable, Sendable { case send, enqueue, upload, attachmentImport, page }
  public struct Lease: Sendable {
    public let generation: UUID
    fileprivate let operation: Operation
    fileprivate let id: UUID
  }
  public private(set) var generation = UUID()
  public private(set) var isReady = false
  public private(set) var restorationError: String?
  private var operations: [Operation: UUID] = [:]
  public init() {}

  public mutating func restart() {
    generation = UUID()
    isReady = false
    restorationError = nil
    operations = [:]
  }
  public mutating func restored(generation: UUID) {
    guard generation == self.generation else { return }
    isReady = true
    restorationError = nil
  }
  public mutating func failedRestoration(_ message: String, generation: UUID) {
    guard generation == self.generation else { return }
    isReady = false
    restorationError = message
  }
  public func isActive(_ operation: Operation) -> Bool { operations[operation] != nil }
  public mutating func begin(_ operation: Operation) -> Lease? {
    guard isReady, operations[operation] == nil else { return nil }
    let id = UUID()
    operations[operation] = id
    return Lease(generation: generation, operation: operation, id: id)
  }
  public mutating func end(_ lease: Lease) {
    guard lease.generation == generation, operations[lease.operation] == lease.id else { return }
    operations.removeValue(forKey: lease.operation)
  }
}

/// Bounds a single connect attempt so a stale route, an asleep computer or a quiet socket can
/// never leave the UI on "Connecting…" forever: the attempt is given up to a retryable state
/// at its deadline and then retried with `RetryBackoff`.
public enum ConnectionAttempt: Sendable {
  /// How long to wait for a fresh connect before resolving it to a retryable state. Cloud
  /// workspaces get longer, because reaching one can include waking its runtime.
  public static func timeout(cloud: Bool) -> Duration { .seconds(cloud ? 40 : 15) }
  /// The state a timed-out or failed connect resolves to; the computer item and the Chats banner
  /// read it as "offline, reconnecting" with a working Retry, never an endless "Connecting…".
  public static let retryableState = "Offline · reconnecting"
}

/// Immediate first recovery, with bounded jitter when a transport repeatedly flaps.
public struct RetryBackoff: Sendable {
  public private(set) var attempt = 0
  /// The longest wait between attempts, in seconds.
  public let maximum: Double
  public init(maximum: Double = 30) { self.maximum = maximum }
  public mutating func nextDelay(
    healthyForSeconds: Double = 0, jitter: Double = Double.random(in: 0.75...1.25)
  ) -> Double {
    precondition((0.75...1.25).contains(jitter))
    if healthyForSeconds >= 30 { attempt = 0 }
    let delay = attempt == 0 ? 0 : min(maximum, pow(2, Double(min(attempt - 1, 5))) * jitter)
    attempt = min(attempt + 1, 32)
    return delay
  }
}
