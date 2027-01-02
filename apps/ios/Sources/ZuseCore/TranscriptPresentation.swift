import Foundation

/// A file a message carries: an upload on a legacy host, a host path on a Rust host.
public struct TimelineAttachment: Identifiable, Equatable, Sendable {
  /// The attachment id (legacy) or host path (Rust), which `Attachments.read` accepts.
  public let id: String
  public let name: String
  public let mimeType: String
  public var isImage: Bool { mimeType.hasPrefix("image/") }
  /// The reference `AttachmentView` opens.
  public var reference: JSONValue {
    .object([
      "id": .string(id), "mimeType": .string(mimeType), "originalName": .string(name),
    ])
  }

  /// What an uploaded file was called: uploads are stored as `<8 hex>-name`.
  static func name(of path: String) -> String {
    let name = (path as NSString).lastPathComponent
    guard let dash = name.firstIndex(of: "-"), name.distance(from: name.startIndex, to: dash) == 8,
      name[..<dash].allSatisfy(\.isHexDigit)
    else { return name }
    return String(name[name.index(after: dash)...])
  }
  static func mimeType(for path: String) -> String {
    switch (path as NSString).pathExtension.lowercased() {
    case "png": "image/png"
    case "jpg", "jpeg": "image/jpeg"
    case "gif": "image/gif"
    case "heic": "image/heic"
    case "webp": "image/webp"
    case "pdf": "application/pdf"
    case "md", "txt", "log": "text/plain"
    case "json": "application/json"
    default: "application/octet-stream"
    }
  }

  /// Rust hosts list uploads after the prompt; the desktop hides that trailer the same way.
  static func split(_ text: String) -> (String, [TimelineAttachment]) {
    guard
      let start = text.range(
        of: "\n\nattached images (local files", options: [.caseInsensitive, .backwards])?
        .lowerBound
    else { return (text, []) }
    let trailer = text[start...].dropFirst(2)
    let lines = trailer.split(separator: "\n", omittingEmptySubsequences: true)
    guard let header = lines.first, header.trimmingCharacters(in: .whitespaces).hasSuffix("):")
    else { return (text, []) }
    var found: [TimelineAttachment] = []
    for line in lines.dropFirst() where !line.trimmingCharacters(in: .whitespaces).isEmpty {
      let trimmed = line.trimmingCharacters(in: .whitespaces)
      guard trimmed.hasPrefix("- ") else { return (text, []) }
      let path = String(trimmed.dropFirst(2)).trimmingCharacters(in: .whitespaces)
      guard !path.isEmpty else { return (text, []) }
      found.append(
        TimelineAttachment(id: path, name: name(of: path), mimeType: mimeType(for: path)))
    }
    guard !found.isEmpty else { return (text, []) }
    let body = text[..<start].trimmingCharacters(in: .whitespacesAndNewlines)
    let transport = [
      "See the attached image(s).", "See the attached file(s).",
      "Please review the attached files.",
    ]
    return (transport.contains(body) ? "" : body, found)
  }
}

/// Something you sent: text and the files that went with it.
public struct TimelineUser: Equatable, Sendable {
  public let id: String
  public let text: String
  public let attachments: [TimelineAttachment]
  public let messages: [ChatMessage]
  /// Who sent it, when that was an Intern, its thread or another chat.
  public var sender: String? = nil
  /// The sender's own chat.
  public var senderChatID: String? = nil
  /// Set when it came from GitHub or Slack.
  public var origin: MessageOrigin? = nil
  /// What it carries for the agent beside its words.
  public var badges: [MessageBadge] = []
  /// Set for an activity notice: the one line that shows instead of the message.
  public var report: String? = nil
  /// The names of its files while the server has it and the transcript doesn't.
  public var files: String { messages.first?.content["_files"].string ?? "" }
  public var sessionID: String { messages.first?.sessionId ?? "" }
  /// On its way; the host doesn't have it in the chat yet.
  public var sending: Bool { messages.first?.content["_sending"].bool ?? false }
  /// Why it never ran, and what can be done about it.
  public struct Ended: Equatable, Sendable {
    public let messageID: String
    /// The names of its files, when its bubble doesn't say them.
    public let files: String
    public let reason: String
    public let reference: String
    public let canRetry: Bool
    public let canDismiss: Bool
  }
  public var ended: Ended? {
    guard let content = messages.first?.content, case .object = content["_ended"] else {
      return nil
    }
    let ended = content["_ended"]
    return Ended(
      messageID: content["_entryId"].string ?? "", files: ended["files"].string ?? "",
      reason: ended["reason"].string ?? "", reference: ended["reference"].string ?? "",
      canRetry: ended["retry"].bool, canDismiss: ended["dismiss"].bool)
  }
  /// Said under it: it ran on the chat's own settings instead of those it named.
  public var note: String? {
    messages.contains { $0.content["_settingsKept"].bool } ? MessageCodes.settingsKept : nil
  }
}

/// One step of a turn's work, shown when its activity line is expanded.
public struct TimelineStep: Identifiable, Equatable, Sendable {
  public enum Kind: Equatable, Sendable { case thinking, narration, tool }
  public let kind: Kind
  public let message: ChatMessage
  /// A legacy host's separate output record.
  public let result: ChatMessage?
  /// The turn this step belongs to is still running.
  public let live: Bool
  public var id: String { message.id }
  private var content: JSONValue { message.content }

  /// Only what names this step is here; the rest is read when it is opened.
  public var summarized: Bool { content["_summarized"].bool }
  /// This step with everything its host has on it.
  public func detailed(_ part: JSONValue) -> TimelineStep {
    guard case .object(var content) = content else { return self }
    content.merge(CanonicalTranscript.toolContent(part)) { $1 }
    content["_summarized"] = nil
    var message = message
    message.content = .object(content)
    return TimelineStep(kind: kind, message: message, result: result, live: live)
  }

  /// Reasoning or narration text.
  public var text: String { content["text"].string ?? content["reasoning"].string ?? "" }
  public var redacted: Bool { content["redacted"].bool }
  public var tool: ToolStep { ToolPresentation.step(message, running: running) }
  public var running: Bool {
    guard kind == .tool else { return false }
    if subagent?.status == .running { return true }
    if result != nil { return false }
    // An interrupted turn leaves its tool unresolved; only a live turn is still running it.
    return live && (content["resolved"] == .bool(false) || content["resolved"] == .null)
  }
  public var failed: Bool {
    guard kind == .tool else { return false }
    return content["isError"].bool || result?.content["isError"].bool == true
      || subagent?.status == .failed
  }
  /// The invocation, shown above the output: a command, a path, a query.
  public var invocation: String {
    let input = content["input"]
    if let command = input["command"].string { return command }
    if input["kind"].string != nil {
      let tool = tool
      return tool.detail
    }
    return input["file_path"].string ?? input["path"].string ?? input["pattern"].string
      ?? input["url"].string ?? input["query"].string ?? input["description"].string
      ?? (input == .null ? "" : input.pretty)
  }
  /// Output the host sent inline: a Rust summary line, or a legacy result.
  public var output: JSONValue? {
    if let result { return result.content["output"] }
    return content["output"].string.map(JSONValue.string)
  }
  /// The full output lives with the host (`FetchToolBlob`).
  public var outputRef: String? { content["outputRef"].string }
  public var outputBytes: Int? { content["outputBytes"].int }
  public var diffRef: String? { content["diffRef"].string }
  public var diffStats: [TimelineDiffStat] {
    content["diffStats"].array.compactMap { stat in
      stat["path"].string.map {
        TimelineDiffStat(
          path: $0, additions: stat["additions"].int ?? 0, deletions: stat["deletions"].int ?? 0)
      }
    }
  }
  public var additions: Int { diffStats.reduce(0) { $0 + $1.additions } }
  public var deletions: Int { diffStats.reduce(0) { $0 + $1.deletions } }
  /// An edit's before and after, when the host sent them inline.
  public var diff: TimelineDiff? {
    let inline = content["diff"]
    if let new = inline["newText"].string {
      return TimelineDiff(
        path: inline["path"].string ?? tool.detail, old: inline["oldText"].string, new: new)
    }
    let input = content["input"]
    if let new = input["new_string"].string ?? input["newString"].string {
      return TimelineDiff(
        path: input["file_path"].string ?? input["path"].string ?? tool.detail,
        old: input["old_string"].string ?? input["oldString"].string, new: new)
    }
    if let new = input["content"].string, tool.category == .write {
      return TimelineDiff(path: tool.detail, old: nil, new: new)
    }
    return nil
  }
  public var todos: [TimelineTodo] {
    let input = content["input"]
    let items = input["items"].array.isEmpty ? input["todos"].array : input["items"].array
    return items.compactMap { item in
      (item["text"].string ?? item["content"].string).map {
        TimelineTodo(
          text: $0, done: item["done"].bool || item["status"].string == "completed",
          active: item["status"].string == "in_progress")
      }
    }
  }
  /// A legacy plan-mode proposal.
  public var plan: String? { content["input"]["plan"].string }
  /// The agent this step started, if it started one.
  public var subagent: TimelineSubagent? {
    let tool = ToolPresentation.step(message)
    guard tool.category == .agent else { return nil }
    let status: TimelineSubagent.Status =
      switch content["subagentStatus"].string {
      case "running": .running
      case "failed": .failed
      case "done": .done
      default:
        content["isError"].bool
          ? .failed
          // A workflow is launched at once and works on.
          : !(live && !workflowAgents.isEmpty)
            && (content["resolved"].bool || result != nil || !live) ? .done : .running
      }
    let tail = content["subagentTail"].string.map(ToolPresentation.oneLine)
    return TimelineSubagent(
      id: id, title: tool.detail.isEmpty ? tool.label : tool.detail, status: status,
      note: tail?.isEmpty == false ? tail : nil,
      provider: content["_agent"].string, reference: content["subagentRef"].string)
  }
  /// The agents a workflow has started so far. The host drops them once it is over.
  var workflowAgents: [JSONValue] {
    content["input"]["name"].string == ToolPresentation.workflow
      ? content["input"]["input"]["workflow_progress"]["agents"].array : []
  }
  /// The agents to list for this step: its own, or those its workflow started.
  var subagents: [TimelineSubagent] {
    guard let subagent else { return [] }
    let started = workflowAgents
    guard subagent.status == .running, !started.isEmpty else { return [subagent] }
    return started.map { agent in
      let status: TimelineSubagent.Status =
        switch agent["state"].string {
        case "done": .done
        case "failed": .failed
        case "queued": .queued
        default: .running
        }
      return TimelineSubagent(
        id: "\(id):\(agent["index"].int ?? 0)",
        title: ToolPresentation.oneLine(agent["label"].string ?? "Agent"), status: status,
        note: agent["error"].string ?? agent["phaseTitle"].string,
        provider: content["_agent"].string, reference: nil)
    }
  }
}

public struct TimelineDiffStat: Equatable, Sendable {
  public let path: String
  public let additions: Int
  public let deletions: Int
}

public struct TimelineDiff: Equatable, Sendable {
  public let path: String
  public let old: String?
  public let new: String
  /// The full diff the host keeps beside the transcript: one file or a list of them.
  public static func decode(_ text: String) -> [TimelineDiff] {
    guard let value = try? JSONDecoder().decode(JSONValue.self, from: Data(text.utf8)) else {
      return []
    }
    let items = value.array.isEmpty ? [value] : value.array
    return items.compactMap { item in
      item["newText"].string.map {
        TimelineDiff(path: item["path"].string ?? "", old: item["oldText"].string, new: $0)
      }
    }
  }
  /// Changed lines with a little context, for a compact preview.
  public func lines(context: Int = 2) -> [DiffLine] {
    TextDiff.lines(old: old ?? "", new: new, context: context)
  }
}

public struct TimelineTodo: Equatable, Sendable {
  public let text: String
  public let done: Bool
  public let active: Bool
}

/// An agent the chat's agent started to do part of its work.
public struct TimelineSubagent: Identifiable, Equatable, Sendable {
  public enum Status: Equatable, Sendable { case queued, running, done, failed }
  public let id: String
  /// What it was asked to do.
  public let title: String
  public let status: Status
  public let note: String?
  /// Whose it is ("claude-code", "codex"), where the chat says.
  public let provider: String?
  /// Its own conversation on the host, once it has one.
  public let reference: String?
}

/// Agents started together.
public struct TimelineAgents: Equatable, Sendable {
  public let id: String
  public let agents: [TimelineSubagent]
  /// The one workflow that started them all.
  public let workflow: String?
  init(id: String, steps: [TimelineStep]) {
    self.id = id
    agents = steps.flatMap(\.subagents)
    let only = steps.count == 1 ? steps.first : nil
    workflow = only.flatMap { $0.workflowAgents.isEmpty ? nil : $0.subagent?.title }
  }
  public func count(_ status: TimelineSubagent.Status) -> Int {
    agents.count { $0.status == status }
  }
  public var running: Bool { agents.contains { $0.status == .running || $0.status == .queued } }
  /// "3 agents working", "2 of 3 agents finished", "3 agents finished".
  public var title: String {
    let total = agents.count
    let noun = total == 1 ? "agent" : "agents"
    let finished = count(.done) + count(.failed)
    let state =
      running
      ? finished == 0 ? "\(total) \(noun) working" : "\(finished) of \(total) \(noun) finished"
      : "\(total) \(noun) finished"
    return workflow.map { "\($0) · \(state)" } ?? state
  }
}

/// One contiguous group of a turn's work, folded behind a single line.
public struct TimelineActivity: Equatable, Sendable {
  public let id: String
  public let steps: [TimelineStep]
  public let live: Bool
  /// Settled turn length, from the host.
  public let durationMs: Int?
  /// When the turn began, for "Working for 12s".
  public let startedAt: Date?
  /// The running turn has moved on to writing its reply.
  public var replying = false
  public var failedCount: Int { steps.filter(\.failed).count }
  public var toolCount: Int { steps.filter { $0.kind == .tool }.count }
  public var liveTitle: String {
    replying && !steps.contains(where: \.running) ? "Writing…" : ToolPresentation.liveTitle(steps)
  }
  /// The settled line: what was done ("Read 2 files · edited calc.py · ran 2 commands"), without
  /// failures, which the view adds so they never truncate away. How long it took closes the turn.
  public var title: String {
    if live { return liveTitle }
    return ToolPresentation.summary(steps, limit: 3, failures: false, names: true)
  }
  /// The work finished so far; nil when it has only thought, or is still on its first step.
  public var finished: String? {
    let done = steps.filter { $0.kind == .tool && !$0.running }
    return done.isEmpty
      ? nil : ToolPresentation.summary(done, limit: 3, failures: false, names: true)
  }
}

/// What closes a settled turn: how long it took, the files it changed and the reply to copy.
public struct TimelineFooter: Equatable, Sendable {
  public let id: String
  /// The reply, for copy and share; empty when the turn only worked.
  public let text: String
  public let durationMs: Int?
  public let finishedAt: Date?
  /// Files the turn changed, merged per path in the order they were first touched.
  public let changes: [TimelineDiffStat]
  public var additions: Int { changes.reduce(0) { $0 + $1.additions } }
  public var deletions: Int { changes.reduce(0) { $0 + $1.deletions } }
  /// "Worked for 32s", when the host timed the turn.
  public var worked: String? {
    guard let durationMs, durationMs > 0 else { return nil }
    return "Worked for " + ToolPresentation.duration(milliseconds: durationMs)
  }

  /// Sums each settled edit's line counts per file. Hosts that send no stats still count an
  /// inline before-and-after.
  static func changes(_ steps: [TimelineStep]) -> [TimelineDiffStat] {
    var order: [String] = []
    var totals: [String: (added: Int, removed: Int)] = [:]
    func add(_ path: String, _ added: Int, _ removed: Int) {
      guard !path.isEmpty else { return }
      if totals[path] == nil { order.append(path) }
      let current = totals[path] ?? (0, 0)
      totals[path] = (current.added + added, current.removed + removed)
    }
    for step in steps where step.kind == .tool && !step.failed && !step.running {
      let stats = step.diffStats
      if !stats.isEmpty {
        for stat in stats { add(stat.path, stat.additions, stat.deletions) }
      } else if [.edit, .write].contains(step.tool.category), let diff = step.diff {
        let lines = diff.lines(context: 0)
        add(
          diff.path, lines.filter { $0.kind == .addition }.count,
          lines.filter { $0.kind == .deletion }.count)
      }
    }
    return order.compactMap { path in
      totals[path].map {
        TimelineDiffStat(path: path, additions: $0.added, deletions: $0.removed)
      }
    }
  }
}

/// The agent's answer, rendered as Markdown.
public struct TimelineReply: Equatable, Sendable {
  public let id: String
  public let text: String
  public let streaming: Bool
  public let messages: [ChatMessage]
}

/// A one-line event between messages.
public struct TimelineNotice: Equatable, Sendable {
  public enum Kind: Equatable, Sendable { case error, stopped, modelSwitch, fork, info }
  public let id: String
  public let kind: Kind
  public let title: String
  public let detail: String?
  public let message: ChatMessage
}

/// What the transcript shows, in order. Both host vocabularies (the Rust engine's canonical parts
/// and the legacy TypeScript records) normalize here, so the views have one model to draw.
public enum TimelineItem: Identifiable, Equatable, Sendable {
  case user(TimelineUser)
  case reply(TimelineReply)
  case activity(TimelineActivity)
  /// Agents this one started, each with its own conversation.
  case agents(TimelineAgents)
  case notice(TimelineNotice)
  /// Something the agent drew, shown with the phone's own controls.
  case visual(TimelineVisual)
  /// Images the agent produced.
  case images(id: String, attachments: [TimelineAttachment], sessionID: String)
  /// Anything with its own renderer (generated UI, usage limits, questions, model switches).
  case detail(ChatMessage)
  /// The agent hasn't produced anything for the running turn yet.
  case waiting(id: String, since: Date?)
  /// What the chat's computer is doing before it can answer your last message.
  case starting(ChatStarting)
  /// The end of a settled turn: its timing, the files it changed and actions on the reply.
  case footer(TimelineFooter)

  public var id: String {
    switch self {
    case .user(let value): value.id
    case .reply(let value): value.id
    case .activity(let value): value.id
    case .agents(let value): value.id
    case .notice(let value): value.id
    case .visual(let value): value.id
    case .images(let id, _, _): id
    case .detail(let message): message.id
    case .waiting(let id, _): id
    case .starting: "starting"
    case .footer(let value): value.id
    }
  }
}

/// A visual in a reply: `visualID` is what its computer knows it by, and `script` where its files are.
public struct TimelineVisual: Equatable, Sendable {
  public let id: String
  public let title: String
  public let chatID: String
  public let visualID: String
  public let script: String
}

public enum ChatTimeline {
  private enum Part {
    case user(ChatMessage)
    case text(ChatMessage)
    case thinking(ChatMessage)
    case tool(ChatMessage, result: ChatMessage?)
    case orphanResult(ChatMessage)
    case notice(TimelineNotice)
    case image(ChatMessage)
    case visual(ChatMessage, TimelineVisual)
    case detail(ChatMessage)
    var message: ChatMessage {
      switch self {
      case .user(let m), .text(let m), .thinking(let m), .tool(let m, _), .orphanResult(let m),
        .image(let m), .visual(let m, _), .detail(let m):
        m
      case .notice(let notice): notice.message
      }
    }
    var isActivity: Bool {
      switch self {
      case .thinking, .tool, .orphanResult: true
      default: false
      }
    }
  }

  /// Where to start showing so that about `size` characters come before `end`. The start moves
  /// back to the beginning of its turn: a turn cut in half would render half a reply (and tools
  /// without their results), and its rows would change identity once the rest of it is shown.
  /// Only a very long turn is cut.
  public static func pageStart(_ messages: [ChatMessage], before end: Int, size: Int) -> Int {
    var start = min(end, messages.count)
    var shown = 0
    while start > 0 {
      let atTurn =
        start < messages.count && startsTurn(messages[start]) && !startsTurn(messages[start - 1])
      if start < end, shown >= size * 3 || (shown >= size && atTurn) { break }
      start -= 1
      shown += weight(messages[start])
    }
    return start
  }
  /// Roughly the space a message takes, in characters. Tools and reasoning fold into a line.
  private static func weight(_ message: ChatMessage) -> Int {
    switch message.kind {
    case "text", "user", "user_rich", "assistant": 100 + message.text.utf8.count
    case "image": 400
    default: 20
    }
  }

  /// Whether a message on the owner's side was written by the app, so it draws nothing.
  static func isUnwritten(_ message: ChatMessage) -> Bool {
    SentMessage.isIntroduction(message.content["_entryId"].string ?? message.id)
      || Lead.isNotice(message.content["_source"])
  }

  static func startsTurn(_ message: ChatMessage) -> Bool {
    switch message.kind {
    case "user", "user_rich": true
    case "text", "image": message.role == "user"
    default: false
    }
  }

  /// `extra`, oldest first, each before the first turn that began after it was sent; `after` are
  /// those no turn follows.
  static func placing(_ extra: [ChatMessage], in messages: [ChatMessage]) -> (
    messages: [ChatMessage], after: [ChatMessage]
  ) {
    var placed: [ChatMessage] = []
    var left = extra[...]
    for message in messages {
      if startsTurn(message), let began = date(message) {
        while let next = left.first, let sent = date(next), sent < began {
          placed.append(next)
          left.removeFirst()
        }
      }
      placed.append(message)
    }
    return (placed, Array(left))
  }
  /// `messages`, with those in `kept` marked as having run on the chat's own settings.
  public static func marking(_ messages: [ChatMessage], settingsKept kept: Set<String>)
    -> [ChatMessage]
  {
    guard !kept.isEmpty else { return messages }
    return messages.map { message in
      guard message.role == "user", kept.contains(message.content["_entryId"].string ?? message.id),
        case .object(var content) = message.content
      else { return message }
      content["_settingsKept"] = .bool(true)
      var marked = message
      marked.content = .object(content)
      return marked
    }
  }
  /// Turns a transcript into display items, interleaving Markdown prose and contiguous groups
  /// of reasoning and tools in their original order.
  /// `running` says the host reports a turn in progress. `sending` has your messages the host
  /// hasn't shown yet; they follow without ending the turn it is still working on.
  public static func project(
    _ messages: [ChatMessage], running: Bool = false, sending: [ChatMessage],
    starting: ChatStarting? = nil
  ) -> [TimelineItem] {
    var items = project(messages, running: running)
    // At work before anything was written down, as a new Intern is until its hello.
    if running && items.isEmpty && sending.isEmpty { items = [.waiting(id: "waiting", since: nil)] }
    if !sending.isEmpty { items += project(sending) }
    if let starting {
      // Getting the code can still fail once the agent has started to answer.
      if case .steps(let progress, _) = starting, progress.failure != nil, !items.isEmpty {
        items.append(.starting(starting))
      } else if case .user(let last) = items.last, last.ended == nil {
        items.append(.starting(starting))
      }
    }
    return items
  }
  public static func project(_ messages: [ChatMessage], running: Bool = false) -> [TimelineItem] {
    let parts = normalize(messages)
    var items: [TimelineItem] = []
    var turn: [Part] = []
    var turnKey: String?
    var userStart: Date?
    var index = 0
    func flush(last: Bool) {
      let live =
        last
        && (running
          || turn.contains { $0.message.content["_entryStatus"].string == "streaming" })
      items += layout(turn, key: turnKey, live: live, userStart: userStart)
      turn = []
    }
    while index < parts.count {
      if case .user(let first) = parts[index] {
        if turnKey != nil || !turn.isEmpty { flush(last: false) }
        // A Rust entry's text and images are separate parts of one message.
        var group = [first]
        let entry = first.content["_entryId"].string
        while entry != nil, index + 1 < parts.count, case .user(let next) = parts[index + 1],
          next.content["_entryId"].string == entry
        {
          group.append(next)
          index += 1
        }
        if let user = user(group) { items.append(.user(user)) }
        turnKey = first.id
        userStart = date(first)
      } else {
        if turnKey == nil { turnKey = parts[index].message.id }
        turn.append(parts[index])
      }
      index += 1
    }
    if turnKey != nil { flush(last: true) }
    return items
  }

  private static func layout(_ parts: [Part], key: String?, live: Bool, userStart: Date?)
    -> [TimelineItem]
  {
    guard let key else { return [] }
    let start = parts.compactMap { date($0.message) }.min() ?? userStart
    if parts.isEmpty {
      return live ? [.waiting(id: key + ":waiting", since: start)] : []
    }
    let lastWork = parts.lastIndex { $0.isActivity }
    let lastText = parts.lastIndex {
      if case .text(let message) = $0 {
        return !message.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
      }
      return false
    }
    var steps: [TimelineStep] = []
    var group: [TimelineStep] = []
    /// Agents started before `group`.
    var agents: [TimelineStep] = []
    var prose: [ChatMessage] = []
    var replies: [ChatMessage] = []
    var extras: [TimelineItem] = []
    var items: [TimelineItem] = []
    var activityCount = 0
    let duration = durationMs(parts)
    /// `followed` by something else the agent showed, it is written.
    func flushProse(followed: Bool = false) {
      guard let first = prose.first else { return }
      let streaming =
        live && !followed && (lastText ?? -1) > (lastWork ?? -1)
        && prose.last?.id == lastText.map { parts[$0].message.id }
      items.append(
        .reply(
          TimelineReply(
            id: first.id + ":reply", text: prose.map(\.text).joined(separator: "\n\n"),
            streaming: streaming, messages: prose)))
      prose = []
    }
    func flushActivity(current: Bool, followed: Bool = false) {
      guard let first = group.first else { return }
      let groupLive = live && ((current && !followed) || group.contains(where: \.running))
      steps += group
      items.append(
        .activity(
          TimelineActivity(
            id: activityCount == 0 ? key + ":activity" : first.id + ":activity",
            steps: group, live: groupLive, durationMs: current ? duration : nil,
            startedAt: start, replying: live && current && (lastText ?? -1) > (lastWork ?? -1))))
      activityCount += 1
      group = []
    }
    func flushAgents() {
      guard let first = agents.first else { return }
      items.append(.agents(TimelineAgents(id: first.id + ":agents", steps: agents)))
      agents = []
    }
    /// What the agent showed stands where it came, between the words and work around it.
    func place(_ item: TimelineItem, at offset: Int) {
      flushProse(followed: true)
      flushAgents()
      flushActivity(current: offset > (lastWork ?? -1), followed: true)
      items.append(item)
    }
    for (offset, part) in parts.enumerated() {
      if part.isActivity { flushProse() }
      switch part {
      case .thinking(let message):
        let text = message.content["text"].string ?? ""
        if !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
          || message.content["redacted"].bool
        {
          group.append(TimelineStep(kind: .thinking, message: message, result: nil, live: live))
        }
      case .tool(let message, let result):
        let step = TimelineStep(kind: .tool, message: message, result: result, live: live)
        if step.subagent != nil {
          // Agents started one after another share a place, whatever was thought in between.
          if agents.isEmpty || group.contains(where: { $0.kind == .tool }) {
            flushAgents()
            flushActivity(current: false)
          }
          agents.append(step)
        } else {
          group.append(step)
        }
      case .orphanResult(let message):
        group.append(TimelineStep(kind: .tool, message: message, result: nil, live: false))
      case .text(let message):
        if message.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { continue }
        flushAgents()
        flushActivity(current: offset > (lastWork ?? -1))
        prose.append(message)
        // Copy/share retains the actual answer after the final piece of work.
        if offset > (lastWork ?? -1) { replies.append(message) }
      case .notice(let notice): extras.append(.notice(notice))
      case .image(let message):
        guard let attachment = attachment(message) else { continue }
        // Pictures one after another share a row.
        if prose.isEmpty, group.isEmpty, agents.isEmpty,
          case .images(let id, let before, let session) = items.last
        {
          items[items.count - 1] = .images(
            id: id, attachments: before + [attachment], sessionID: session)
        } else {
          place(
            .images(
              id: message.id + ":images", attachments: [attachment], sessionID: message.sessionId),
            at: offset)
        }
      case .visual(_, let visual): place(.visual(visual), at: offset)
      case .detail(let message):
        if ["ui_spec", "uiBlock"].contains(message.kind) {
          place(.detail(message), at: offset)
        } else {
          extras.append(.detail(message))
        }
      case .user: break
      }
    }
    flushAgents()
    flushActivity(current: true)
    flushProse()
    // Its agents are done, or it has shown something, and it hasn't said what's next.
    if live {
      let waits =
        switch items.last {
        case .agents(let last): !last.running
        case .visual, .images, .detail: true
        default: false
        }
      if waits { items.append(.waiting(id: key + ":waiting", since: start)) }
    }
    let replyText = replies.map(\.text).joined(separator: "\n\n")
    items += extras
    if live && items.isEmpty { return [.waiting(id: key + ":waiting", since: start)] }
    // A settled turn closes with how long it took, what it changed and actions on the reply.
    let changes = TimelineFooter.changes(steps)
    if !live, !replies.isEmpty || duration != nil || !changes.isEmpty {
      let last = parts.compactMap { date($0.message) }.max()
      let finished = last.map { last in
        duration.map { last.addingTimeInterval(Double($0) / 1000) } ?? last
      }
      items.append(
        .footer(
          TimelineFooter(
            id: key + ":footer", text: replyText, durationMs: duration, finishedAt: finished,
            changes: changes)))
    }
    return items
  }

  /// What an agent is doing now, in a few words, from the latest of its conversation.
  public static func doing(_ messages: [ChatMessage]) -> String {
    switch project(messages, running: true).last {
    case .activity(let activity): activity.liveTitle
    case .agents(let agents): agents.title
    case .reply: "Writing…"
    default: "Thinking…"
    }
  }

  /// Sum of the turn's timed entries; the desktop shows the same total.
  private static func durationMs(_ parts: [Part]) -> Int? {
    var seen = Set<String>()
    var total = 0
    for part in parts {
      let content = part.message.content
      guard let entry = content["_entryId"].string, seen.insert(entry).inserted,
        let ms = content["_durationMs"].int, ms > 0
      else { continue }
      total += ms
    }
    return total > 0 ? total : nil
  }

  private static func date(_ message: ChatMessage) -> Date? {
    if let ms = message.content["_createdAt"].int {
      return Date(timeIntervalSince1970: Double(ms) / 1000)
    }
    return try? Date(message.createdAt, strategy: .iso8601)
  }

  private static func attachment(_ message: ChatMessage) -> TimelineAttachment? {
    let content = message.content
    guard let path = content["path"].string else { return nil }
    return TimelineAttachment(
      id: path, name: content["name"].string ?? (path as NSString).lastPathComponent,
      mimeType: content["mimeType"].string ?? TimelineAttachment.mimeType(for: path))
  }

  /// The note Claude Code adds after every image the model reads. Older
  /// subagent transcripts saved it as a user message; it is the CLI talking to
  /// the model, so it draws nothing. Mirrors
  /// `zuse_protocol::presentation::image_note`.
  static func isImageNote(_ text: String) -> Bool {
    let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !text.contains("\n"), text.hasSuffix("]") else { return false }
    if text.hasPrefix("[Image source: ") { return true }
    guard text.hasPrefix("[Image: ") else { return false }
    let body = text.dropFirst("[Image: ".count)
    return body.hasPrefix("source: ")
      || (body.hasPrefix("original ") && body.contains(", displayed at ")
        && body.hasSuffix(" to map to original image.]"))
  }

  private static func user(_ group: [ChatMessage]) -> TimelineUser? {
    var texts: [String] = []
    var attachments: [TimelineAttachment] = []
    for message in group {
      let content = message.content
      switch message.kind {
      case "image":
        if let attachment = attachment(message) { attachments.append(attachment) }
      case "user_rich":
        texts.append(message.text)
        attachments += content["attachments"].array.compactMap { reference in
          reference["id"].string.map {
            TimelineAttachment(
              id: $0, name: reference["originalName"].string ?? "Attachment",
              mimeType: reference["mimeType"].string ?? "application/octet-stream")
          }
        }
      default:
        let (text, files) = TimelineAttachment.split(message.text)
        texts.append(text)
        attachments += files
      }
    }
    if isUnwritten(group[0]) { return nil }
    let written = texts.filter { !$0.isEmpty }.joined(separator: "\n\n")
    let origin = MessageOrigin(group[0].content["_source"])
    let (words, badges) = MessageBadge.split(origin?.text ?? written)
    let task = SentMessage.withoutDelegation(words)
    let sent = SentMessage(task)
    let text = sent?.text ?? task
    guard !text.isEmpty || !attachments.isEmpty || !badges.isEmpty || sent?.report != nil else {
      return nil
    }
    if attachments.isEmpty, isImageNote(text) { return nil }
    var seen = Set<String>()
    return TimelineUser(
      id: group[0].id, text: text,
      attachments: attachments.filter { seen.insert($0.id).inserted }, messages: group,
      sender: sent?.label, senderChatID: sent?.chatID, origin: origin, badges: badges,
      report: sent?.report)
  }

  /// Maps both vocabularies onto one set of parts and pairs legacy tool output with its call.
  private static func normalize(_ messages: [ChatMessage]) -> [Part] {
    func key(_ message: ChatMessage) -> String? {
      guard let item = message.content["itemId"].string else { return nil }
      return (message.content["parentItemId"].string ?? "") + ":" + item
    }
    var outputs: [String: (Int, ChatMessage)] = [:]
    for (index, message) in messages.enumerated() where message.kind == "tool_result" {
      if let key = key(message) { outputs[key] = (index, message) }
    }
    var paired: [String: ChatMessage] = [:]
    var consumed = Set<String>()
    for (index, message) in messages.enumerated() where message.kind == "tool_use" {
      if let key = key(message), let (outputIndex, output) = outputs[key], outputIndex > index,
        consumed.insert(output.id).inserted
      {
        paired[message.id] = output
      }
    }
    return messages.compactMap { message -> Part? in
      if consumed.contains(message.id) { return nil }
      let content = message.content
      switch message.kind {
      case "user", "user_rich": return .user(message)
      case "text":
        return message.role == "user" ? .user(message) : .text(message)
      case "assistant": return .text(message)
      case "thinking", "reasoning": return .thinking(message)
      case "tool_use": return .tool(message, result: paired[message.id])
      case "tool_result": return .orphanResult(message)
      case "image":
        return message.role == "user" ? .user(message) : .image(message)
      case "error":
        return .notice(
          TimelineNotice(
            id: message.id, kind: .error,
            title: content["message"].string ?? content["text"].string
              ?? "The agent ran into an error.", detail: nil, message: message))
      case "interrupted":
        return .notice(
          TimelineNotice(
            id: message.id, kind: .stopped, title: "Stopped", detail: nil, message: message))
      case "fork":
        return .notice(
          TimelineNotice(
            id: message.id, kind: .fork, title: "Forked from",
            detail: content["sourceTitle"].string, message: message))
      case "agentContext":
        let from = AgentLabel.label(content["previousAgent"])
        let to = AgentLabel.label(content["agent"])
        guard from != to else { return nil }
        return .notice(
          TimelineNotice(
            id: message.id, kind: .modelSwitch, title: "Switched from \(from) to \(to)",
            detail: "Context handed off", message: message))
      case "model_switch":
        return .notice(
          TimelineNotice(
            id: message.id, kind: .modelSwitch,
            title: "Switched to \(content["toModel"].string ?? "another model")",
            detail: content["context"].string == "preserved"
              ? "Context preserved" : "Context handed off", message: message))
      case "visual":
        if let id = content["id"].string {
          return .visual(
            message,
            TimelineVisual(
              id: message.id, title: content["title"].string ?? "Visual",
              chatID: message.sessionId, visualID: id, script: content["path"].string ?? ""))
        }
        return .notice(
          TimelineNotice(
            id: message.id, kind: .info, title: content["title"].string ?? "Visual",
            detail: "Open this chat on your computer to see the visual.", message: message))
      case "usage", "context_usage", "messageSource": return nil
      default: return .detail(message)
      }
    }
  }
}

/// Names an agent the way the desktop does: "Sonnet 4.5", "GPT-5 Codex", "Claude Code".
public enum AgentLabel {
  public static func label(_ agent: JSONValue) -> String {
    let harness = agent["harness"].string ?? "agent"
    guard let full = agent["model"].string, !full.isEmpty else {
      return harness.split(separator: "-").map { $0.prefix(1).uppercased() + $0.dropFirst() }
        .joined(separator: " ")
    }
    let model = full.split(separator: "/").last.map(String.init) ?? full
    if model.hasPrefix("claude-") {
      let parts = model.dropFirst(7).split(separator: "-")
      guard let family = parts.first else { return model }
      let version = parts.dropFirst().prefix { $0.count <= 2 && $0.allSatisfy(\.isNumber) }
        .joined(separator: ".")
      let title = family.prefix(1).uppercased() + family.dropFirst()
      return version.isEmpty ? title : "\(title) \(version)"
    }
    if model.hasPrefix("gpt-") {
      let parts = model.dropFirst(4).split(separator: "-")
      let suffix = parts.dropFirst().map { $0.prefix(1).uppercased() + $0.dropFirst() }
        .joined(separator: " ")
      return "GPT-\(parts.first ?? "")" + (suffix.isEmpty ? "" : " \(suffix)")
    }
    return model
  }
}

/// A line diff between two texts, trimmed to the changes and a little context.
public enum TextDiff {
  public static func lines(old: String, new: String, context: Int = 2) -> [DiffLine] {
    // A final newline ends the last line rather than starting an empty one.
    func split(_ text: String) -> [String] {
      var lines = text.components(separatedBy: "\n")
      if lines.last == "" { lines.removeLast() }
      return lines
    }
    let before = split(old)
    let after = split(new)
    // Edits from agents are small; very large texts fall back to "all removed, all added".
    var rows: [(DiffLine.Kind, String)] = []
    if before.count * after.count > 4_000_000 {
      rows = before.map { (.deletion, $0) } + after.map { (.addition, $0) }
    } else {
      let difference = after.difference(from: before)
      var removed = Set<Int>()
      var inserted = Set<Int>()
      for change in difference {
        switch change {
        case .remove(let offset, _, _): removed.insert(offset)
        case .insert(let offset, _, _): inserted.insert(offset)
        }
      }
      var i = 0
      var j = 0
      while i < before.count || j < after.count {
        if i < before.count, removed.contains(i) {
          rows.append((.deletion, before[i]))
          i += 1
        } else if j < after.count, inserted.contains(j) {
          rows.append((.addition, after[j]))
          j += 1
        } else {
          if j < after.count { rows.append((.context, after[j])) }
          i += 1
          j += 1
        }
      }
    }
    let changed = rows.indices.filter { rows[$0].0 != .context }
    var keep = Set<Int>()
    for index in changed {
      for nearby in max(0, index - context)...min(rows.count - 1, index + context) {
        keep.insert(nearby)
      }
    }
    var result: [DiffLine] = []
    var previous: Int?
    for index in rows.indices where keep.contains(index) {
      if let previous, index > previous + 1 {
        result.append(
          DiffLine(id: result.count, text: "…", kind: .header, oldLine: nil, newLine: nil))
      }
      result.append(
        DiffLine(
          id: result.count, text: rows[index].1, kind: rows[index].0, oldLine: nil, newLine: nil))
      previous = index
    }
    return result
  }
}

/// The most recent live turn drives one mascot below the conversation. Its words are the web's
/// (`activityLabel` in turn-activity.ts): what it is doing, never a tool's name or its input.
public enum InternMotion: String, Sendable {
  case idle, thinking, replying, reading, searching, command, editing, delegating, building

  public static func current(in items: [TimelineItem]) -> (action: Self, label: String)? {
    for item in items.reversed() {
      switch item {
      case .waiting: return (.thinking, "Thinking")
      case .reply(let reply) where reply.streaming: return (.replying, "Writing")
      case .agents(let agents) where agents.running: return (.delegating, "Delegating")
      case .activity(let activity) where activity.live:
        switch activity.steps.last(where: { $0.kind == .tool && $0.running })?.tool.category {
        case .command: return (.command, "Running command")
        case .read: return (.reading, "Reading files")
        case .search: return (.searching, "Searching files")
        case .webSearch: return (.searching, "Searching the web")
        case .fetch: return (.searching, "Fetching page")
        case .edit: return (.editing, "Editing files")
        case .write: return (.editing, "Writing files")
        case .agent: return (.delegating, "Delegating")
        case .plan: return (.building, "Working")
        case .tool: return (.editing, "Working")
        case nil: return activity.replying ? (.replying, "Writing") : (.thinking, "Thinking")
        }
      case .user(let user) where user.sending: continue
      case .user, .footer, .starting: return nil
      default: continue
      }
    }
    return nil
  }
}
