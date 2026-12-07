import Foundation
import Testing

@testable import ZuseCore

private func progress(_ json: String?) throws -> CloudStartupProgress {
  let row = try json.map { try JSONDecoder().decode(JSONValue.self, from: Data($0.utf8)) }
  return CloudStartupProgress(workspace: row, repository: "acme/web", agent: "Codex")
}

@Test func cloudStartupWalksThroughMachineAndAgent() throws {
  let cases: [(String?, [String], [CloudStartupProgress.StepState])] = [
    (nil, ["Waiting for a machine", "Start Codex"], [.active, .pending]),
    (
      #"{"state":"provisioning","startupPhase":"booting"}"#,
      ["Starting machine", "Start Codex"], [.active, .pending]
    ),
    (
      #"{"state":"provisioning","startupPhase":"authenticating-runtime","runtimeIngressReady":true}"#,
      ["Machine ready", "Starting Codex"], [.done, .active]
    ),
    (
      #"{"state":"provisioning","startupPhase":"resuming","runtimeIngressReady":true}"#,
      ["Waking machine", "Start Codex"], [.active, .pending]
    ),
  ]
  for (json, titles, states) in cases {
    let value = try progress(json)
    #expect(value.steps.map(\.title) == titles)
    #expect(value.steps.map(\.state) == states)
    #expect(value.failure == nil && !value.finished && !value.settled)
  }
  let running = try progress(#"{"state":"ready","startupPhase":"running"}"#)
  #expect(running.finished && running.settled)
}

@Test func cloudStartupDoesNotWaitForTheCode() throws {
  let getting =
    #""state":"provisioning","startupPhase":"syncing-repository","preparation":{"repository":{"state":"running"}}"#
  let starting = try progress("{\(getting)}")
  #expect(starting.steps.map(\.title) == ["Machine ready", "Starting Codex"])
  #expect(!starting.finished)
  // The agent has the message, and the code is still on its way.
  for key in ["agentReadyAt", "messageAcceptedAt", "firstTurnStartedAt"] {
    let up = try progress("{\(getting),\"startupTimings\":{\"\(key)\":1}}")
    #expect(up.finished && !up.settled)
  }
}

@Test func cloudStartupWithoutPhasesFollowsTheState() throws {
  #expect(try progress(#"{"state":"queued"}"#).steps[0].title == "Waiting for a machine")
  #expect(try progress(#"{"state":"provisioning"}"#).steps[0].title == "Starting machine")
  #expect(try progress(#"{"state":"setup"}"#).steps[1].state == .active)
  #expect(try progress(#"{"state":"ready"}"#).finished)
}

@Test func cloudStartupFailuresSayWhichStepStopped() throws {
  let machine = try progress(#"{"state":"failed","startupPhase":"failed"}"#)
  #expect(machine.steps.map(\.state) == [.failed, .pending])
  #expect(machine.failure != nil && !machine.finished)
  // Even after the agent started answering.
  let code = try progress(
    #"{"state":"provisioning","startupPhase":"syncing-repository","startupTimings":{"agentReadyAt":1},"preparation":{"repository":{"state":"failed","errorCode":"repository_network_unavailable"}}}"#
  )
  #expect(code.steps.map(\.title) == ["Machine ready", "Couldn’t get acme/web", "Codex ready"])
  #expect(code.steps.map(\.state) == [.done, .failed, .done])
  #expect(code.failure == "The machine couldn’t reach GitHub. Your message is saved.")
  #expect(!code.finished && !code.settled)
  let agent = try progress(
    #"{"state":"setup","startupPhase":"starting-agent","preparation":{"repository":{"state":"completed"},"credentials":{"state":"failed"}}}"#
  )
  #expect(agent.steps.map(\.state) == [.done, .failed])
}

@Test func cloudStartupOffersOnlyTheRetryTheServerDoes() throws {
  let rejected = try progress(
    #"{"state":"provisioning","startupPhase":"allocating","allocationRecovery":{"state":"rejected","operationId":"op","retryAvailable":true}}"#
  )
  #expect(rejected.steps.map(\.state) == [.failed, .pending])
  #expect(rejected.retry == .start(operation: "op"))
  #expect(
    try progress(
      #"{"state":"provisioning","startupPhase":"allocating","allocationRecovery":{"state":"rejected","operationId":"op","retryAvailable":false}}"#
    ).retry == nil)
  let setup =
    #""state":"setup","startupPhase":"syncing-repository","runtimeRepairAvailable":true,"runtimeRepairCanEdit":true,"preparation":{"repository":{"state":"failed"}}"#
  #expect(try progress("{\(setup)}").retry == .setup)
  // Running again: last time's failure is old news.
  let again = try progress(
    "{\(setup),\"runtimeRepair\":{\"operationId\":\"r\",\"state\":\"starting\"}}")
  #expect(again.failure == nil && again.retry == nil)
  let unpaid = try progress(#"{"state":"queued","statusCode":"cloud_subscription_required"}"#)
  #expect(unpaid.failure != nil && unpaid.retry == nil)
  #expect(try progress(#"{"state":"failed","startupPhase":"failed"}"#).retry == nil)
}

@Test func startingShowsUnderYourMessage() throws {
  let user = ChatMessage(
    id: "u", sessionId: "s", role: "user",
    content: .object(["_tag": .string("text"), "text": .string("Hi")]),
    createdAt: "2026-12-07T10:00:00Z")
  let items = ChatTimeline.project([], sending: [user], starting: .line("Waking up…"))
  #expect(items.last == .starting(.line("Waking up…")))
  #expect(ChatTimeline.project([], sending: [], starting: .line("Waking up…")).isEmpty)
}
