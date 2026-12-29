import Foundation

/// A message an Intern, its thread or another chat sent opens with a header that names the sender.
/// It is for the agent; a person sees the sender's name and the words. The rules are
/// crates/protocol/src/presentation/intern_message.rs, and the cases both are held to
/// crates/protocol/fixtures/messages/sender-headers.json.
public struct SentMessage: Equatable, Sendable {
  public let name: String
  public let text: String
  /// An activity notice's one line, which is all that shows of it: "Audit titles finished".
  public let report: String?
  /// The chat it came from, which a tap on the sender opens.
  public let chatID: String?
  /// For a row of one line.
  public var line: String { report ?? "\(label): \(text)" }
  /// The name without the start of the chat's id, which another chat's name ends with.
  public var label: String {
    guard let chatID, name.hasSuffix(")"), let open = name.range(of: " (", options: .backwards)
    else { return name }
    let id = name[open.upperBound...].dropLast()
    return id.count >= 4 && chatID.hasPrefix(id) ? String(name[..<open.lowerBound]) : name
  }

  private static let prefixes = [
    "[Message from Zapper ", "[Message from Intern ", "[Message from Zot ",
  ]
  private static let contexts = ["Zapper", "Intern", "Zot"].map {
    "\n\n[\($0) execution context]\n"
  }
  private static let chat = "[Message from Zuse chat "
  private static let reply = ". Reply to it with the Zuse `send_message` tool, chat "
  private static let cloud = "[Message from cloud workspace "
  private static let delegated = "[Delegated by cloud workspace "

  /// Nil when the text opens with no header: it shows as it is.
  public init?(_ message: String) {
    guard message.hasPrefix("[Message from "), let end = message.range(of: "]\n\n") else {
      return nil
    }
    let header = message[..<end.lowerBound]
    let body = message[end.upperBound...]
    if header.hasPrefix(Self.chat) {
      let header = header.dropFirst(Self.chat.count)
      guard let reply = header.range(of: Self.reply, options: .backwards), header.hasSuffix(".")
      else { return nil }
      let chat = header[reply.upperBound...].dropLast()
      let label = header[..<reply.lowerBound]
      let suffix = " (\(chat))"
      name = String(label.hasSuffix(suffix) ? label.dropLast(suffix.count) : label)
      text = String(body)
      report = nil
      chatID = String(chat)
      guard !chat.isEmpty, !Self.blank(name) else { return nil }
      return
    }
    if header.hasPrefix(Self.cloud) {
      // It names the sending computer and chat by id only, so it reads as an Intern's.
      let ids = header.dropFirst(Self.cloud.count)
      guard ids.hasSuffix("."), let session = ids.dropLast().range(of: ", session "),
        session.lowerBound > ids.startIndex, session.upperBound < ids.dropLast().endIndex
      else { return nil }
      // An Intern's own header may follow, and says who it is.
      if Self.prefixes.contains(where: { body.hasPrefix($0) }), let named = SentMessage(String(body))
      {
        self = named
        return
      }
      name = "Intern"
      text = String(body)
      report = nil
      chatID = String(ids[session.upperBound...].dropLast())
      return
    }
    guard let prefix = Self.prefixes.first(where: { header.hasPrefix($0) }),
      let sender = try? JSONDecoder().decode(
        JSONValue.self, from: Data(header.dropFirst(prefix.count).utf8)),
      let name = sender["name"].string, !Self.blank(name),
      let id = ["zapperId", "internId", "zotId"].lazy.compactMap({ sender[$0].string }).first,
      !id.isEmpty, let chat = sender["chatId"].string, !chat.isEmpty
    else { return nil }
    let cut = Self.contexts.compactMap { body.range(of: $0)?.lowerBound }.min() ?? body.endIndex
    self.name = name
    text = String(body[..<cut])
    report = sender["activity"].bool ? Self.report(name, text) : nil
    chatID = chat
  }

  /// `text` without its header or what it carries, for a row of one line.
  public static func line(_ text: String) -> String {
    let (words, badges) = MessageBadge.split(text)
    let task = withoutDelegation(words)
    let line = SentMessage(task)?.line ?? task
    return line.allSatisfy(\.isWhitespace) && !badges.isEmpty
      ? badges.map(\.label).joined(separator: ", ") : line
  }

  /// A task without the line that tells its agent which computer handed it over.
  static func withoutDelegation(_ text: String) -> String {
    let start = text.drop(while: \.isWhitespace)
    guard start.hasPrefix(delegated) else { return text }
    guard let end = start.firstIndex(of: "]") else { return "" }
    return String(start[start.index(after: end)...].drop(while: \.isWhitespace))
  }

  /// Whether a message only asked a new Intern to speak first. Nobody wrote it, so it draws
  /// nothing.
  static func isIntroduction(_ messageID: String) -> Bool {
    messageID.hasPrefix("zapper-introduction-") || messageID.hasPrefix("intern-introduction-")
  }

  private static func blank(_ text: String) -> Bool { text.allSatisfy(\.isWhitespace) }

  private static func report(_ sender: String, _ body: String) -> String {
    let activity = " · Activity"
    var name = sender.hasSuffix(activity) ? sender.dropLast(activity.count) : sender[...]
    // What a thread was asked opens with who asked; a name cut inside that is all header.
    if name.drop(while: \.isWhitespace).hasPrefix(delegated) {
      name = name.firstIndex(of: "]").map { name[name.index(after: $0)...] } ?? ""
    }
    let words = name.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    let short = String(String.UnicodeScalarView(words.unicodeScalars.prefix(60)))
    return (short.isEmpty ? "A thread" : short) + " " + outcome(body)
  }

  private static func outcome(_ body: String) -> String {
    let lines = body.split(whereSeparator: \.isNewline)
    if let status = lines.first(where: { $0.hasPrefix("Status: ") }) {
      switch status.dropFirst("Status: ".count).prefix(while: { $0 != " " && $0 != "(" }) {
      case "completed": return "finished"
      case "waiting-input": return "needs you"
      case "failed", "outcome-unknown": return "failed"
      case "cancelled": return "stopped"
      default: return "sent an update"
      }
    }
    let entries = lines.filter { $0.hasPrefix("## ") }
    if entries.count > 1 { return "\(entries.count) updates" }
    guard let entry = entries.first, let kind = entry.range(of: " (", options: .backwards) else {
      return "sent an update"
    }
    switch entry[kind.upperBound...].prefix(while: { $0 != "," && $0 != ")" }) {
    case "settled": return "finished"
    case "needsInput": return "needs you"
    case "failed": return "failed"
    case "interrupted": return "stopped"
    default: return "sent an update"
    }
  }
}
