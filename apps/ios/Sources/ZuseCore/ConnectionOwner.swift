import Foundation

/// Decides when to open, check and replace one connection. It is the only thing that does: the
/// app reports what happens and carries out the step it gets back.
///
/// A connection that repairs itself (a paired computer's link, which checks its own sockets and
/// moves between Wi‑Fi and Tailscale) is left alone until it gives up; replacing it would throw
/// away the session it can still resume.
public struct ConnectionOwner: Sendable {
  public typealias Instant = ContinuousClock.Instant
  public enum Phase: Sendable, Equatable {
    case idle
    /// An attempt is in flight.
    case opening
    case open
    /// The last attempt failed or the connection ended; another attempt follows.
    case waiting
    /// Trying again won't help until the user does something.
    case needsUser
  }
  public enum Step: Sendable, Equatable {
    /// Open a connection in place of whatever there is.
    case dial
    /// Give up on the attempt in flight; it has taken too long.
    case abandon
    /// Ask the open connection to answer in time, then call `answered` or `silent`.
    case check(Duration)
  }

  public private(set) var phase = Phase.idle
  /// When to call `due` next, if nothing else happens first.
  public private(set) var wakeAt: Instant?
  private var limit = Duration.seconds(15)
  private var repairsItself = false
  private var openedAt: Instant?
  private var misses = 0
  /// The connection has to answer the next check or be replaced.
  private var lastChance = false
  private var foreground = true
  private var networkUp = true
  private var backoff: RetryBackoff

  /// How long an attempt may take. Reaching a cloud computer can include waking it.
  public static func limit(cloud: Bool) -> Duration { .seconds(cloud ? 40 : 15) }
  static let checkEvery = Duration.seconds(10)
  static let checkLimit = Duration.seconds(5)
  static let returnLimit = Duration.seconds(2)

  /// Retries wait at most `maximum` seconds, so a computer that comes back is found quickly.
  public init(maximum: Double = 8) { backoff = RetryBackoff(maximum: maximum) }

  // MARK: What happened

  /// An attempt started. It is abandoned if it isn't open within `limit`.
  public mutating func opening(within limit: Duration, now: Instant = .now) {
    phase = .opening
    self.limit = limit
    wakeAt = now + limit
  }
  /// The attempt in flight got somewhere (a sleeping cloud computer reported it is waking).
  public mutating func progressed(now: Instant = .now) {
    if phase == .opening { wakeAt = now + limit }
  }
  public mutating func opened(repairsItself: Bool, now: Instant = .now) {
    phase = .open
    self.repairsItself = repairsItself
    openedAt = now
    misses = 0
    lastChance = false
    scheduleCheck(now)
  }
  /// The attempt failed, or the open connection ended.
  public mutating func failed(
    needsUser: Bool = false, now: Instant = .now,
    jitter: Double = Double.random(in: 0.75...1.25)
  ) {
    guard phase != .idle else { return }
    // One ending is often reported twice, by the connection and by what was using it.
    if phase == .waiting, wakeAt != nil, !needsUser { return }
    let healthy = openedAt.map { Double($0.duration(to: now).components.seconds) } ?? 0
    openedAt = nil
    guard !needsUser else {
      phase = .needsUser
      wakeAt = nil
      return
    }
    phase = .waiting
    let delay = backoff.nextDelay(healthyForSeconds: healthy, jitter: jitter)
    wakeAt = foreground && networkUp ? now + .seconds(delay) : nil
  }
  /// The connection was closed on purpose.
  public mutating func closed() {
    self = ConnectionOwner(
      backoff: RetryBackoff(maximum: backoff.maximum), foreground: foreground, networkUp: networkUp)
  }
  public mutating func answered(now: Instant = .now) {
    guard phase == .open else { return }
    misses = 0
    lastChance = false
    scheduleCheck(now)
  }
  public mutating func silent(now: Instant = .now) -> Step? {
    guard phase == .open, foreground else { return nil }
    misses += 1
    if lastChance || misses >= 2 { return .dial }
    scheduleCheck(now)
    return nil
  }
  public mutating func leftForeground() {
    foreground = false
    // Nothing is checked or retried behind the user's back; an attempt may still finish.
    if phase != .opening { wakeAt = nil }
  }
  public mutating func cameToForeground(now: Instant = .now) -> Step? {
    foreground = true
    switch phase {
    case .idle, .opening: return nil
    case .open:
      return repairsItself ? nil : strictCheck()
    case .waiting, .needsUser: return networkUp ? .dial : nil
    }
  }
  public mutating func networkChanged(available: Bool, now: Instant = .now) -> Step? {
    networkUp = available
    guard available, foreground else {
      if !available, phase == .waiting { wakeAt = nil }
      return nil
    }
    switch phase {
    // Wi‑Fi joined or Tailscale came on: a new route may answer right away.
    case .waiting: return .dial
    case .open where !repairsItself:
      return strictCheck()
    default: return nil
    }
  }
  /// `wakeAt` has come.
  public mutating func due(now: Instant = .now) -> Step? {
    guard let at = wakeAt, now >= at else { return nil }
    wakeAt = nil
    switch phase {
    case .opening:
      failed(now: now)
      return .abandon
    case .waiting: return .dial
    case .open: return .check(Self.checkLimit)
    case .idle, .needsUser: return nil
    }
  }

  private init(backoff: RetryBackoff, foreground: Bool, networkUp: Bool) {
    self.backoff = backoff
    self.foreground = foreground
    self.networkUp = networkUp
  }
  private mutating func strictCheck() -> Step {
    lastChance = true
    wakeAt = nil
    return .check(Self.returnLimit)
  }
  private mutating func scheduleCheck(_ now: Instant) {
    wakeAt = repairsItself || !foreground ? nil : now + Self.checkEvery
  }
}
