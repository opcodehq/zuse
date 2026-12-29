import Foundation

/// Something a message carries for the agent, shown as a pill above the words instead of in them:
/// a pull request's brief, a quoted reply, comments on a diff. The formats are
/// crates/ui/src/context_items.rs and crates/ui/src/comments.rs.
public struct MessageBadge: Equatable, Sendable {
  public enum Kind: Sendable { case pullRequest, context, comments }
  public let kind: Kind
  public let label: String
  /// Markdown, for a closer look.
  public let body: String

  /// The words of a message, and what it carried beside them.
  public static func split(_ message: String) -> (text: String, badges: [MessageBadge]) {
    var rest = message[...]
    var badges: [MessageBadge] = []
    while let block = context(&rest) { badges.append(block) }
    let (text, comments) = comments(String(rest))
    return (text, badges + (comments.map { [$0] } ?? []))
  }

  // MARK: Context

  private static let open = "<context label=\""
  private static let opened = "\">\n"
  private static let close = "</context>"

  /// Takes one block off the front. One quoted further on is part of the message.
  private static func context(_ text: inout Substring) -> MessageBadge? {
    guard text.hasPrefix(open) else { return nil }
    let tagged = text.dropFirst(open.count)
    guard let end = tagged.range(of: opened) else { return nil }
    let label = tagged[..<end.lowerBound]
    guard !label.contains(where: { $0 == "\"" || $0 == "\n" }) else { return nil }
    var rest = text[end.upperBound...]
    var body = ""
    // The body's own closing tags were escaped, so the first on its own line ends the block.
    if rest.hasPrefix(close) {
      rest = rest.dropFirst(close.count)
    } else {
      guard let last = rest.range(of: "\n" + close) else { return nil }
      body = rest[..<last.lowerBound].replacingOccurrences(of: "<\\/context>", with: close)
      rest = rest[last.upperBound...]
    }
    if !rest.isEmpty {
      guard rest.hasPrefix("\n\n") else { return nil }
      rest = rest.dropFirst(2)
    }
    text = rest
    let name = label.replacingOccurrences(of: "&quot;", with: "\"")
      .replacingOccurrences(of: "&amp;", with: "&")
    return MessageBadge(
      kind: name.hasPrefix("PR #") ? .pullRequest : .context, label: name, body: lines(body))
  }

  /// Briefs are written line by line, which Markdown would run together.
  private static func lines(_ body: String) -> String {
    var fenced = false
    let lines = body.components(separatedBy: "\n")
    return lines.enumerated().map { index, line in
      let start = line.drop(while: \.isWhitespace)
      let fence = start.hasPrefix("```") || start.hasPrefix("~~~")
      if fence { fenced.toggle() }
      let continues =
        index + 1 < lines.count && !lines[index + 1].allSatisfy(\.isWhitespace)
      return !fenced && !fence && !start.isEmpty && continues ? line + "  " : line
    }.joined(separator: "\n")
  }

  // MARK: Comments

  private static let commentHeaders = [
    "\n\nComments on the diff (each cites the file and line it belongs to; L = line number in the original file, R = in the changed file):\n",
    "\n\nReview comments (each cites the workspace file and line it belongs to):\n",
  ]

  /// Comments end a message, one bullet each. Anything else after the header is the message's own.
  private static func comments(_ text: String) -> (String, MessageBadge?) {
    let headers = commentHeaders.compactMap { text.range(of: $0, options: .backwards) }
    guard let header = headers.max(by: { $0.lowerBound < $1.lowerBound }) else {
      return (text, nil)
    }
    var comments: [(place: Substring, body: String)] = []
    for line in text[header.upperBound...].split(separator: "\n", omittingEmptySubsequences: false)
    {
      if line.hasPrefix("- ") {
        if let comment = comment(line.dropFirst(2)) { comments.append(comment) }
      } else if line.hasPrefix("  ") {
        if !comments.isEmpty { comments[comments.count - 1].body += "\n" + line.dropFirst(2) }
      } else if !(line.isEmpty && line.endIndex == text.endIndex) {
        return (text, nil)
      }
    }
    guard !comments.isEmpty else { return (text, nil) }
    let label = comments.count == 1 ? "1 comment" : "\(comments.count) comments"
    let body = comments.map { "`\($0.place)`\n\n\(lines($0.body))" }.joined(separator: "\n\n---\n\n")
    return (
      String(text[..<header.lowerBound]), MessageBadge(kind: .comments, label: label, body: body)
    )
  }

  /// `src/main.rs:42 (R): words`, or without the side for a file's own line.
  private static func comment(_ bullet: Substring) -> (place: Substring, body: String)? {
    var from = bullet.startIndex
    while let colon = bullet[from...].range(of: ": ") {
      var place = bullet[..<colon.lowerBound]
      for side in [" (L)", " (R)"] where place.hasSuffix(side) { place = place.dropLast(4) }
      if let line = place.lastIndex(of: ":"), UInt32(place[place.index(after: line)...]) != nil {
        return (place, String(bullet[colon.upperBound...]))
      }
      from = colon.upperBound
    }
    return nil
  }
}

/// Where a message came from when nobody typed it into Zuse: activity on a pull request, or a
/// request in Slack. The stored text is the agent's; `text` is what people read. The rules are
/// `MessageSource` in crates/protocol/src/chat_bridges.rs.
public struct MessageOrigin: Equatable, Sendable {
  public enum Service: Sendable { case github, slack }
  public let service: Service
  public let label: String
  public let text: String
  /// The activity on GitHub.
  public let url: String?

  public init?(_ source: JSONValue) {
    guard let text = source["text"].string else { return nil }
    let author = source["author"].string
    self.text = text
    switch source["_tag"].string {
    case "github":
      guard let repository = source["repository"].string, let number = source["number"].int else {
        return nil
      }
      service = .github
      label = (author.map { "\($0) on " } ?? "") + "\(repository)#\(number)"
      url = source["url"].string
    case "slack":
      service = .slack
      let channel = source["channel"].string.map { "#\($0)" }
      label =
        switch (author, channel) {
        case (let author?, let channel?): "\(author) in \(channel)"
        case (let one?, nil), (nil, let one?): one
        case (nil, nil): "Slack"
        }
      url = nil
    default: return nil
    }
  }
}
