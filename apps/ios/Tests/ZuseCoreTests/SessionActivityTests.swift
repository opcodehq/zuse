import Testing

@testable import ZuseCore

@Test func composerWaitsForRestoredSessionAndResetsEveryBusyOperation() throws {
  var activity = SessionActivity()
  #expect(activity.begin(.enqueue) == nil)
  #expect(activity.begin(.upload) == nil)
  activity.restored(generation: activity.generation)
  let previous = try SessionActivity.Operation.allForTesting.map { operation in
    let lease = activity.begin(operation)
    return try #require(lease)
  }
  #expect(activity.begin(.send) == nil)
  activity.restart()
  #expect(!activity.isReady)
  for operation in SessionActivity.Operation.allForTesting {
    #expect(!activity.isActive(operation))
  }
  activity.restored(generation: activity.generation)
  let upload = activity.begin(.upload)
  let currentUpload = try #require(upload)
  for lease in previous { activity.end(lease) }
  #expect(activity.isActive(.upload))
  activity.end(currentUpload)
  #expect(!activity.isActive(.upload))
}

@Test func obsoleteRestorationCannotUnlockOrFailTheSelectedChat() {
  var activity = SessionActivity()
  let previous = activity.generation
  activity.restart()
  activity.restored(generation: previous)
  #expect(!activity.isReady)
  activity.failedRestoration("Old chat failed", generation: previous)
  #expect(activity.restorationError == nil)
  activity.failedRestoration("Cache could not be read", generation: activity.generation)
  #expect(activity.restorationError == "Cache could not be read")
  #expect(activity.begin(.enqueue) == nil)
  activity.restored(generation: activity.generation)
  #expect(activity.isReady)
  #expect(activity.restorationError == nil)
}

@Test func duplicateCompletionCannotEndANewerOperation() throws {
  var activity = SessionActivity()
  activity.restored(generation: activity.generation)
  let firstAttempt = activity.begin(.send)
  let first = try #require(firstAttempt)
  activity.end(first)
  let secondAttempt = activity.begin(.send)
  let second = try #require(secondAttempt)
  activity.end(first)
  #expect(activity.isActive(.send))
  activity.end(second)
  #expect(!activity.isActive(.send))
}

extension SessionActivity.Operation {
  fileprivate static let allForTesting: [Self] = [
    .send, .enqueue, .upload, .attachmentImport, .page,
  ]
}

@Suite struct RetryBackoffTests {
  @Test func firstRetryIsImmediateAndFlappingRetainsBackoff() {
    var retry = RetryBackoff()
    #expect(retry.nextDelay(jitter: 1) == 0)
    #expect(retry.nextDelay(healthyForSeconds: 0.1, jitter: 1) == 1)
    #expect(retry.nextDelay(healthyForSeconds: 0.1, jitter: 1) == 2)
    for _ in 0..<40 { #expect(retry.nextDelay(jitter: 1.25) <= 30) }
    #expect(retry.nextDelay(healthyForSeconds: 30, jitter: 1) == 0)
    #expect(retry.nextDelay(jitter: 0.75) == 0.75)
  }
}

@Suite struct ConnectionAttemptTests {
  @Test func connectAttemptsAreAlwaysBoundedAndResolveToARetryableState() {
    // Every connect has a finite deadline, so the UI can never sit on "Connecting…" forever.
    #expect(ConnectionAttempt.timeout(cloud: false) == .seconds(15))
    // Cloud gets longer, because reaching a workspace can include waking its runtime.
    #expect(ConnectionAttempt.timeout(cloud: true) > ConnectionAttempt.timeout(cloud: false))
    // A timed-out attempt resolves to the retryable state, not back to "Connecting…".
    #expect(ConnectionAttempt.retryableState == "Offline · reconnecting")
    #expect(ConnectionAttempt.retryableState != "Connecting…")
  }
}

@Test func connectionRetriesStayWithinTheirCap() {
  var retry = RetryBackoff(maximum: 8)
  _ = retry.nextDelay(jitter: 1)
  for _ in 0..<20 { #expect(retry.nextDelay(jitter: 1.25) <= 8) }
}

@Test func oldAttachmentImportCannotReleaseTheCurrentDraftReservation() throws {
  var activity = SessionActivity()
  activity.restored(generation: activity.generation)
  let previousAttempt = activity.begin(.attachmentImport)
  let previous = try #require(previousAttempt)
  #expect(activity.begin(.attachmentImport) == nil)
  let uploadAttempt = activity.begin(.upload)
  let upload = try #require(uploadAttempt)
  activity.end(upload)
  #expect(activity.isActive(.attachmentImport))
  activity.restart()
  activity.restored(generation: activity.generation)
  let currentAttempt = activity.begin(.attachmentImport)
  let current = try #require(currentAttempt)
  activity.end(previous)
  #expect(activity.isActive(.attachmentImport))
  activity.end(current)
  #expect(!activity.isActive(.attachmentImport))
}
