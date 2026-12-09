import Foundation

/// How far a new cloud chat has come: its machine, then its agent. The agent takes the first
/// message while the machine is still getting the code, so that is only mentioned if it fails.
/// Everything here is what the server last reported, never a guess from the time that has passed.
public struct CloudStartupProgress: Equatable, Sendable {
  public enum StepState: Equatable, Sendable { case done, active, pending, failed }
  public struct Step: Equatable, Sendable, Identifiable {
    public let id: String
    public let title: String
    public let state: StepState
  }
  public let steps: [Step]
  /// Why it stopped, in words for the person waiting.
  public let failure: String?
  /// How the server offers to start it again, if it does.
  public let retry: Retry?
  public enum Retry: Equatable, Sendable {
    /// The machine never came up: run its first start again.
    case start(operation: String)
    /// The machine is up but its setup failed: run that again.
    case setup
  }
  /// The agent can answer.
  public var finished: Bool { failure == nil && steps.allSatisfy { $0.state == .done } }
  /// Nothing is left to go wrong: the code is there too.
  public let settled: Bool

  /// `workspace` is the workspace as the API returns it; nil before it first answers.
  public init(workspace row: JSONValue?, repository: String? = nil, agent: String? = nil) {
    let preparation = row?["preparation"] ?? .null
    func stage(_ key: String) -> String? { preparation[key]["state"].string }
    let phase = row?["startupPhase"].string ?? Self.phase(state: row?["state"].string)
    let timings = row?["startupTimings"] ?? .null
    func reached(_ keys: String...) -> Bool { keys.contains { timings[$0] != .null } }
    var machine = StepState.active
    var machineTitle = "Starting machine"
    var agentUp = false
    switch phase {
    case "allocating": machineTitle = "Waiting for a machine"
    case "resuming", "paused", "sleeping": machineTitle = "Waking machine"
    case "syncing-repository", "starting-agent", "running": machine = .done
    case "failed": machine = reached("connectedAt", "repositoryReadyAt") ? .done : .active
    default: machine = row?["runtimeIngressReady"] == .bool(true) ? .done : .active
    }
    if machine == .done {
      agentUp =
        phase == "running"
        || (phase != "failed"
          && reached("agentReadyAt", "messageAcceptedAt", "firstTurnStartedAt"))
    }
    // While setup is being run again, what failed last time is still reported.
    let repair = row?["runtimeRepair"] ?? .null
    let repairing =
      repair["operationId"].string != nil && repair["state"].string != "ready"
      && repair["errorCode"].string == nil && repair["requiresAttention"] != .bool(true)
    let recovery = row?["allocationRecovery"] ?? .null
    let rejected = recovery["state"].string == "rejected"
    let unpaid = ["cloud_entitlement_required", "cloud_subscription_required"].contains(
      row?["statusCode"].string ?? "")
    let failedStage = ["repository", "environment", "credentials"].first { stage($0) == "failed" }
    let failed = row?["state"].string == "failed" || row?["startupPhase"].string == "failed"
    let stopped = !repairing && (failedStage != nil || rejected || unpaid || failed)
    let retry: Retry? =
      if !stopped || unpaid {
        nil
      } else if rejected, recovery["retryAvailable"] == .bool(true),
        let operation = recovery["operationId"].string
      {
        .start(operation: operation)
      } else if row?["runtimeRepairAvailable"] == .bool(true),
        row?["runtimeRepairCanEdit"] == .bool(true)
      {
        .setup
      } else {
        nil
      }
    self.retry = retry
    failure =
      !stopped
      ? nil
      : unpaid
        ? "Your plan doesn’t include cloud machines right now. Your message is saved."
        : Self.reason(failedStage, code: preparation, retry: retry != nil)

    settled = !stopped && phase == "running"
    let codeFailed = stopped && ["repository", "environment"].contains(failedStage)
    if stopped, rejected || unpaid { machine = .active }
    if stopped, !codeFailed, machine != .done { machine = .failed }
    let agentState: StepState =
      if machine != .done {
        .pending
      } else if stopped, !codeFailed {
        .failed
      } else if agentUp {
        .done
      } else {
        codeFailed ? .pending : .active
      }
    let agent = agent ?? "the agent"
    var steps = [
      Step(
        id: "machine",
        title: machine == .done
          ? "Machine ready" : machine == .failed ? "Machine didn’t start" : machineTitle,
        state: machine)
    ]
    if codeFailed {
      let code = repository ?? "your code"
      steps.append(
        Step(
          id: "code",
          title: failedStage == "repository" ? "Couldn’t get \(code)" : "Couldn’t set up \(code)",
          state: .failed))
    }
    let agentTitle =
      switch agentState {
      case .done: (agent == "the agent" ? "The agent" : agent) + " ready"
      case .failed: "Couldn’t start \(agent)"
      case .active: "Starting \(agent)"
      case .pending: "Start \(agent)"
      }
    steps.append(Step(id: "agent", title: agentTitle, state: agentState))
    self.steps = steps
  }

  /// A server that doesn't name the phase still says the state.
  private static func phase(state: String?) -> String {
    switch state {
    case nil, "queued": "allocating"
    case "setup": "syncing-repository"
    case "ready": "running"
    case "paused", "resuming": "resuming"
    default: "booting"
    }
  }
  private static func reason(_ stage: String?, code preparation: JSONValue, retry: Bool) -> String {
    switch stage {
    case "repository"
    where preparation["repository"]["errorCode"].string == "repository_network_unavailable":
      "The machine couldn’t reach GitHub. Your message is saved."
    case "repository": "Check that Zuse can still open this repository. Your message is saved."
    case "environment": "Your project’s setup commands failed. Your message is saved."
    case "credentials": "Your agent’s account needs to be reconnected. Your message is saved."
    default:
      retry
        ? "Your message is saved." : "Your message is saved. Open Zuse on your computer to fix it."
    }
  }
}

/// What a chat shows under your last message while it can't answer yet.
public enum ChatStarting: Equatable, Sendable {
  case line(String)
  case steps(CloudStartupProgress, since: Date)
}

extension CloudClient {
  /// The workspace as it is now.
  public func workspace(id: String) async throws -> JSONValue {
    let path = id.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
    let value = try await request("/v1/cloud/workspaces/\(path)")
    return value["workspace"]["workspaceId"].string == nil ? value : value["workspace"]
  }
  /// Starts a cloud chat that failed to start again. Its message isn't sent twice, and repeating
  /// the same `commandID` is harmless.
  public func retryStart(
    workspaceID: String, _ retry: CloudStartupProgress.Retry, commandID: String
  ) async throws {
    func escaped(_ value: String) -> String {
      value.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
    }
    let path = "/v1/cloud/workspaces/\(escaped(workspaceID))"
    switch retry {
    case .start(let operation):
      _ = try await request(
        path + "/allocations/\(escaped(operation))/retry", method: "POST",
        body: .object(["commandId": .string(commandID)]))
    case .setup:
      _ = try await request(
        path + "/runtime-repairs", method: "POST",
        body: .object(["idempotencyKey": .string(commandID)]))
    }
  }
}
