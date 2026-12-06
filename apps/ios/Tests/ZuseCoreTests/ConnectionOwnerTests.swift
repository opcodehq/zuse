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

  @Test func repeatedFailuresWaitLongerUpToTheLimitAndAHealthySpellStartsOver() {
    var owner = ConnectionOwner()
    var waits: [Double] = []
    for _ in 0..<6 {
      owner.opening(within: .seconds(15), now: at(0))
      owner.failed(now: at(0), jitter: 1)
      let delay = at(0).duration(to: owner.wakeAt!).components.seconds
      waits.append(Double(delay))
    }
    #expect(waits == [0, 1, 2, 4, 8, 8])
    owner.eager = false
    owner.opening(within: .seconds(15), now: at(0))
    owner.failed(now: at(0), jitter: 1)
    #expect(owner.wakeAt == at(30))
    owner.opening(within: .seconds(15), now: at(0))
    owner.opened(repairsItself: true, now: at(0))
    owner.failed(now: at(60), jitter: 1)
    #expect(owner.wakeAt == at(60))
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

  @Test func comingBackReplacesAnOrdinaryConnectionThatDoesNotAnswerQuickly() {
    var owner = open(repairsItself: false)
    owner.leftForeground()
    #expect(owner.wakeAt == nil)
    #expect(owner.cameToForeground(now: at(60)) == .check(.seconds(2)))
    #expect(owner.silent(now: at(62)) == .dial)
    var answering = open(repairsItself: false)
    _ = answering.cameToForeground(now: at(60))
    answering.answered(now: at(60))
    #expect(answering.silent(now: at(80)) == nil)
  }

  @Test func anOrdinaryConnectionIsCheckedWhenTheNetworkChanges() {
    var owner = open(repairsItself: false)
    #expect(owner.networkChanged(available: false, now: at(5)) == nil)
    #expect(owner.networkChanged(available: true, now: at(6)) == .check(.seconds(2)))
    #expect(owner.silent(now: at(8)) == .dial)
  }

  @Test func oneEndingReportedTwiceCountsOnce() {
    var owner = open(repairsItself: true)
    owner.failed(now: at(2), jitter: 1)
    owner.failed(now: at(2), jitter: 1)
    #expect(owner.wakeAt == at(2))
  }

  @Test func anAttemptInFlightIsLeftToFinish() {
    var owner = ConnectionOwner()
    owner.opening(within: .seconds(15), now: at(0))
    owner.leftForeground()
    #expect(owner.cameToForeground(now: at(2)) == nil)
    #expect(owner.networkChanged(available: true, now: at(2)) == nil)
    #expect(owner.silent(now: at(2)) == nil)
    #expect(owner.phase == .opening)
  }

  @Test func waitingStopsWithoutANetworkAndResumesAtOnceWithOne() {
    var owner = open(repairsItself: true)
    #expect(owner.networkChanged(available: false, now: at(5)) == nil)
    owner.failed(now: at(6))
    #expect(owner.wakeAt == nil)
    #expect(owner.networkChanged(available: true, now: at(9)) == .dial)
    owner.opening(within: .seconds(15), now: at(9))
    owner.failed(now: at(10))
    owner.leftForeground()
    #expect(owner.due(now: at(60)) == nil)
    #expect(owner.cameToForeground(now: at(60)) == .dial)
  }

  @Test func whatNeedsTheUserIsNotRetriedOnATimer() {
    var owner = ConnectionOwner()
    owner.opening(within: .seconds(15), now: at(0))
    owner.failed(needsUser: true, now: at(1))
    #expect(owner.wakeAt == nil)
    #expect(owner.networkChanged(available: true, now: at(2)) == nil)
    #expect(owner.cameToForeground(now: at(3)) == .dial)
  }

  @Test func closingStopsEverything() {
    var owner = open(repairsItself: false)
    owner.failed(now: at(2))
    owner.closed()
    #expect(owner.phase == .idle)
    #expect(owner.due(now: at(60)) == nil)
    #expect(owner.cameToForeground(now: at(61)) == nil)
    #expect(owner.networkChanged(available: true, now: at(62)) == nil)
  }
}
