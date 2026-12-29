import Foundation

/// A chat's messages as its host keeps them, loaded newest first.
///
/// `watch` asks for the latest part of the chat (or, with `earlier`, for more of it) and `apply`
/// folds what the host streams back. A chat watched again after a pause keeps what it has and
/// gets only what changed, when the host confirms the two still match.
public struct CanonicalTranscript: Sendable {
  private var entries: [JSONValue] = []
  /// The current watch has delivered its first frame.
  private var initialized = false
  /// The current watch offered `entries` to build on.
  private var offeredResume = false
  private var earlierAnchor: String?
  /// The host has older messages than these.
  public private(set) var hasEarlier = false
  /// The host sent finished tool calls in short; `MessagePart` reads one in full.
  private var stepsSummarized = false
  public init() {}

  public var isEmpty: Bool { entries.isEmpty }
  /// The newest messages and bytes a chat opens with; more load as the reader scrolls back.
  static let openingRows = 32
  static let openingBytes = 64 * 1024

  /// Starts a new watch and returns its `WatchDocMessages` parameters. `resume` is the hint from
  /// `TranscriptResume` for what this transcript already holds.
  public mutating func watch(_ chatID: String, earlier: Bool = false, resume: JSONValue? = nil)
    -> [String: JSONValue]
  {
    initialized = false
    offeredResume = resume != nil
    let first = entries.first?["id"].string
    let anchor = earlier ? earlierAnchor ?? first : first
    return [
      "chatId": .string(chatID),
      // Hosts without paging send a short preview, then everything.
      "openingTail": .bool(true),
      "tailLimit": .number(Double(Self.openingRows)),
      "tailBytes": .number(Double(Self.openingBytes)),
      "tailAnchor": anchor.map(JSONValue.string) ?? .null,
      "resume": resume ?? .null,
      // The conversation first: what a finished tool call ran and printed loads when opened.
      "summarizeSteps": .bool(true),
    ]
  }
  /// The settled messages to hash into a resume hint, unless there is nothing or too much to be
  /// worth it. A reply still being written has moved on by the time the host compares, which
  /// would cost resending all of them.
  public var resumableEntries: [JSONValue]? {
    let settled = entries.last?["status"].string == "streaming" ? entries.dropLast() : entries[...]
    return settled.isEmpty || settled.count > 2048 ? nil : Array(settled)
  }

  public mutating func apply(_ update: JSONValue) throws {
    var next = entries
    if case .array(let reset) = update["reset"] {
      let ids = reset.compactMap { $0["id"].string }
      guard ids.count == reset.count, Set(ids).count == ids.count else {
        throw ClientError("Invalid transcript reset")
      }
      next = reset
    } else {
      guard initialized || (offeredResume && update["historyResumed"].bool) else {
        throw ClientError("Missing transcript reset")
      }
      let removed = Set(update["remove"].array.compactMap(\.string))
      next.removeAll { removed.contains($0["id"].string ?? "") }
      for upsert in update["upsert"].array {
        let entry = upsert["entry"]
        guard let id = entry["id"].string else {
          throw ClientError("Missing transcript entry identity")
        }
        next.removeAll { $0["id"].string == id }
        var position = 0
        if let anchor = upsert["after"].string {
          guard let index = next.firstIndex(where: { $0["id"].string == anchor }) else {
            throw ClientError("Missing transcript anchor")
          }
          position = index + 1
        }
        next.insert(entry, at: position)
      }
      for append in update["append"].array {
        guard let index = next.firstIndex(where: { $0["id"].string == append["entry"].string }),
          case .object(var entry) = next[index],
          case .array(var parts) = entry["parts"],
          let partIndex = parts.firstIndex(where: { $0["id"].string == append["part"].string }),
          case .object(var part) = parts[partIndex],
          ["text", "reasoning"].contains(part["kind"]?.string ?? ""),
          let previous = part["text"]?.string, let suffix = append["text"].string
        else { throw ClientError("Missing transcript append target") }
        let text = previous + suffix
        guard text.utf8.count == append["len"].int else {
          throw ClientError("Transcript append length mismatch")
        }
        part["text"] = .string(text)
        parts[partIndex] = .object(part)
        entry["parts"] = .array(parts)
        next[index] = .object(entry)
      }
      guard next.count == update["count"].int else {
        throw ClientError("Transcript count mismatch")
      }
    }
    entries = next
    if !initialized { stepsSummarized = update["stepsSummarized"].bool }
    // Sent with a watch's first frame and whenever it changes.
    if case .bool(let more) = update["historyHasMore"] {
      hasEarlier = more
      earlierAnchor = update["historyNextAnchor"].string
    } else if !initialized {
      hasEarlier = false
      earlierAnchor = nil
    }
    initialized = true
  }

  public var interactions: [JSONValue] {
    entries.flatMap { $0["parts"].array }.filter {
      $0["kind"].string == "input" && !$0["resolved"].bool
    }.map {
      .object(["_tag": .string("Question"), "id": $0["requestId"], "questions": $0["questions"]])
    }
  }

  /// One row per visible part. Each keeps its canonical `kind` as `_tag` (tools become
  /// `tool_use`) plus its entry's identity, status, start and duration under `_entry*` keys, so
  /// `ChatTimeline` can rebuild turns. Questions travel separately as `interactions`.
  public func messages(sessionID: String) -> [ChatMessage] {
    var agent: String?
    return entries.flatMap { entry in
      agent =
        entry["parts"].array.last { $0["kind"].string == "agentContext" }?["agent"]["harness"]
        .string
        ?? agent
      let stamp = entry["createdAt"].int.map {
        Date(timeIntervalSince1970: Double($0) / 1000).formatted(.iso8601)
      }
      let source =
        entry["role"].string == "user"
        ? entry["parts"].array.first { $0["kind"].string == "messageSource" }?["source"] : nil
      return entry["parts"].array.compactMap { part -> ChatMessage? in
        // An MCP server's own view needs the desktop or web app; its tool call shows the plain result.
        guard let kind = part["kind"].string,
          !["input", "messageSource", "mcpApp"].contains(kind),
          let entryID = entry["id"].string, let partID = part["id"].string,
          case .object(var content) = part
        else { return nil }
        // Dispatch metadata only matters when the agent changed.
        if kind == "agentContext", part["previousAgent"]["harness"].string == nil { return nil }
        content["_tag"] = .string(kind)
        content["_entryId"] = .string(entryID)
        content["_entryStatus"] = entry["status"]
        content["_durationMs"] = entry["durationMs"]
        content["_createdAt"] = entry["createdAt"]
        if let source { content["_source"] = source }
        if kind == "tool" {
          content.merge(Self.toolContent(part)) { $1 }
          content["_agent"] = agent.map(JSONValue.string)
          if stepsSummarized, Self.isSummary(part) {
            content["_summarized"] = .bool(true)
          }
        }
        return ChatMessage(
          id: "\(entryID):\(partID)", sessionId: sessionID,
          role: entry["role"].string ?? "assistant", content: .object(content),
          createdAt: stamp ?? "")
      }
    }
  }

  /// Nothing on this finished step but what names it. A host sends some in full all the same.
  private static func isSummary(_ part: JSONValue) -> Bool {
    let call = part["call"]
    return part["resolved"].bool && part["subagentStatus"].string != "running"
      && part["output"].string == nil && call["input"] == .null
      && !call["items"].array.contains { $0["text"].string?.isEmpty == false }
  }

  /// A tool part as the timeline reads it.
  static func toolContent(_ part: JSONValue) -> [String: JSONValue] {
    guard case .object(var content) = part else { return [:] }
    let call = part["call"]
    content["_tag"] = .string("tool_use")
    content["tool"] = .string(
      call["name"].string ?? call["tool"].string ?? call["kind"].string ?? "Tool")
    content["input"] = call
    let text = [
      call["command"].string, call["path"].string, call["pattern"].string, call["url"].string,
      call["query"].string, part["output"].string,
    ].compactMap { $0 }.joined(separator: "\n")
    content["text"] = .string(text.isEmpty ? call.pretty : text)
    return content
  }
}

/// One part of a message in full, from a host that sent it in short.
public enum MessagePart {
  public static func read(_ message: ChatMessage, rpc: RPCClient) async throws -> JSONValue {
    guard let entry = message.content["_entryId"].string, let part = message.content["id"].string
    else { throw ClientError("This step can’t be opened.") }
    let reply = try await rpc.call(
      "ReadMessagePart",
      [
        "chatId": .string(message.sessionId), "entryId": .string(entry), "partId": .string(part),
      ])
    guard reply["kind"].string == "tool", reply["id"].string == part else {
      throw ClientError("The host sent an unreadable step.")
    }
    return reply
  }
}
