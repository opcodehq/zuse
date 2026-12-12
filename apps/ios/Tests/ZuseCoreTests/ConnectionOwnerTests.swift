import Testing

@testable import ZuseCore

@Suite struct ConnectionOwnerTests {
  private let start = ContinuousClock.now
  private func at(_ seconds: Double) -> ContinuousClock.Instant { start + .seconds(seconds) }

  private func open(repairsItself: Bool) -> ConnectionOwner {
    var owner = ConnectionOwner()
    owner.opening(within: .seconds(15), now: at(0))
    owner.opened(repairsItself: repairsItself, now: at(1))
    return owner
  }

  @Test func aSlowAttemptIsAbandonedOnceAndTriedAgain() {
    var owner = ConnectionOwner()
    owner.opening(within: .seconds(15), now: at(0))
    #expect(owner.due(now: at(14)) == nil)
    owner.progressed(now: at(14))
    #expect(owner.due(now: at(15)) == nil)
    #expect(owner.due(now: at(29)) == .abandon)
    #expect(owner.phase == .waiting)
    // The first retry follows at once.
    #expect(owner.due(now: at(29)) == .dial)
    #expect(owner.due(now: at(29)) == nil)
  }

  @Test func aConnectionThatRepairsItselfIsNeverSecondGuessed() {
    var owner = open(repairsItself: true)
    #expect(owner.wakeAt == nil)
    owner.leftForeground()
    #expect(owner.cameToForeground(now: at(600)) == nil)
    #expect(owner.networkChanged(available: false, now: at(601)) == nil)
    #expect(owner.networkChanged(available: true, now: at(602)) == nil)
    #expect(owner.phase == .open)
    // Only its giving up opens another.
    owner.failed(now: at(650))
    #expect(owner.due(now: at(650)) == .dial)
  }

  @Test func anOrdinaryConnectionIsCheckedAndReplacedAfterTwoMisses() {
    var owner = open(repairsItself: false)
    #expect(owner.due(now: at(11)) == .check(.seconds(5)))
    owner.answered(now: at(11))
    #expect(owner.due(now: at(21)) == .check(.seconds(5)))
    #expect(owner.silent(now: at(26)) == nil)
    #expect(owner.due(now: at(36)) == .check(.seconds(5)))
    #expect(owner.silent(now: at(41)) == .dial)
  }

}
