import Foundation

/// How far a run has come, in numbers (`zuse_protocol::phone_progress::Run`).
public struct ProgressRun: Codable, Hashable, Sendable {
  /// What the agent is at, for a run without a plan.
  public enum Doing: String, Codable, Sendable {
    case thinking, reading, editing, running, searching, browsing, working
    /// A newer computer may know more.
    public init(from decoder: Decoder) throws {
      self = Doing(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .working
    }
    var text: String {
      switch self {
      case .thinking: "Thinking"
      case .reading: "Reading files"
      case .editing: "Editing files"
      case .running: "Running a command"
      case .searching: "Searching"
      case .browsing: "Browsing the web"
      case .working: "Working"
      }
    }
  }

  /// Milliseconds since 1970.
  let began: Int64
  public let agent: String
  public let doing: Doing
  /// Steps of the agent's plan, and how many it ticked off. Both are 0 without a plan.
  public let steps: Int
  public let done: Int
  /// The place in the plan of the first step that has a name here.
  let first: Int
  public let added: Int
  public let removed: Int
  public let files: Int

  public init(
    began: Date, agent: String, doing: Doing = .working, steps: Int = 0, done: Int = 0,
    first: Int = 0, added: Int = 0, removed: Int = 0, files: Int = 0
  ) {
    self.began = began.milliseconds
    self.agent = agent
    self.doing = doing
    self.steps = steps
    self.done = min(done, steps)
    self.first = first
    self.added = added
    self.removed = removed
    self.files = files
  }
  public var start: Date { Date(milliseconds: began) }
}

/// A step of a plan, as a phone lists it.
public struct ProgressStep: Hashable, Sendable {
  public enum Place: Sendable { case done, now, ahead }
  public let name: String
  public let place: Place
}

/// A chat in words, opened with the phone's key.
public struct ProgressWords: Sendable {
  public let title: String
  public let steps: [ProgressStep]
  /// What is happening: the step the agent is at, or what it needs.
  public let line: String
  /// "4 of 7"; nil without a plan.
  public let count: String?

  public init(_ chat: ProgressChat, _ key: ProgressKey?) {
    func open(_ text: String?) -> String? {
      chat.sealed ? text.flatMap { key?.open($0, of: chat.id) } : text
    }
    title = open(chat.title) ?? "Chat"
    let run = chat.run
    let names = open(chat.steps)?.split(separator: "\n").map(String.init) ?? []
    steps = names.enumerated().map { index, name in
      let step = (run?.first ?? 0) + index
      let done = run?.done ?? 0
      return ProgressStep(
        name: name,
        place: step < done ? .done : step == done && chat.state.live ? .now : .ahead)
    }
    line =
      switch chat.state {
      case .waiting: "Needs your answer"
      case .failed: "Run failed"
      case .done: "Finished"
      case .working: steps.first { $0.place == .now }?.name ?? run?.doing.text ?? "Working"
      }
    count = run.flatMap { $0.steps > 0 ? "\($0.done) of \($0.steps)" : nil }
  }

  /// All of it, for VoiceOver.
  public var spoken: String {
    [title, count.map { "\($0) steps done" }, line].compactMap(\.self).joined(separator: ", ")
  }
}
