import Foundation
import Synchronization

/// One drawn part of a GitHub comment or description.
public indirect enum PullRequestBlock: Equatable, Sendable {
  /// Plain Markdown, with any HTML already turned into it.
  case markdown(String)
  /// A `<details>` section: its title, whether it starts open, and what it folds away.
  case section(title: String, open: Bool, content: [PullRequestBlock])
  /// A quote holding sections or alerts. Quotes of plain text stay Markdown.
  case quote([PullRequestBlock])
  /// A `> [!WARNING]` style callout.
  case alert(PullRequestAlert, content: [PullRequestBlock])
}

public enum PullRequestAlert: String, CaseIterable, Sendable {
  case note, tip, important, warning, caution
  public var title: String { rawValue.capitalized }
}

/// GitHub comment bodies mix Markdown with HTML (bots especially). The native renderer reads
/// Markdown only, so this splits a body into blocks the app can draw, turning the common HTML into
/// its Markdown equivalent and dropping the rest instead of showing raw tags.
public enum PullRequestMarkdown {
  public static func blocks(_ body: String) -> [PullRequestBlock] {
    let text = body.replacingOccurrences(of: "\r\n", with: "\n")
      .replacingOccurrences(of: stashStart, with: "").replacingOccurrences(of: stashEnd, with: "")
    return parse(withoutComments(text.components(separatedBy: "\n")), depth: 0)
  }

  /// The first meaningful line, for previews.
  public static func firstLine(_ body: String) -> String { firstLine(blocks(body)) }

  private static func firstLine(_ blocks: [PullRequestBlock]) -> String {
    for block in blocks {
      let line: String
      switch block {
      case .markdown(let text):
        line = text.components(separatedBy: "\n").lazy.map(plain).first { !$0.isEmpty } ?? ""
      case .section(let title, _, _): line = plain(title)
      case .quote(let content): line = firstLine(content)
      case .alert(let kind, let content):
        let first = firstLine(content)
        line = first.isEmpty ? kind.title : first
      }
      if !line.isEmpty { return line }
    }
    return ""
  }

  private static func plain(_ line: String) -> String {
    line.trimmingCharacters(in: CharacterSet(charactersIn: "#>*_` ").union(.whitespaces))
  }

  // MARK: Blocks

  /// Quotes and sections nested deeper than this read as plain text.
  private static let maxDepth = 12

  /// An open code fence. What it holds is left exactly as written.
  private struct Fence {
    let marker: Character
    let length: Int

    init?(opening line: String) {
      guard line.contains("```") || line.contains("~~~") else { return nil }
      let text = replace(#"^\s*(?:(?:[-*+]|\d+[.)])\s+)*"#, in: line, with: "")
      guard let first = text.first, first == "`" || first == "~" else { return nil }
      let run = text.prefix { $0 == first }.count
      guard run >= 3, first == "~" || !text.dropFirst(run).contains("`") else { return nil }
      marker = first
      length = run
    }

    func closes(with line: String) -> Bool {
      let text = line.trimmingCharacters(in: .whitespaces)
      return text.count >= length && text.allSatisfy { $0 == marker }
    }
  }

  private static func parse(_ source: [String], depth: Int) -> [PullRequestBlock] {
    var lines = source
    var blocks: [PullRequestBlock] = []
    var ready: [String] = []
    var prose: [String] = []
    var fence: Fence?
    func flushProse() {
      if !prose.isEmpty { ready.append(convert(prose)) }
      prose = []
    }
    func flush() {
      flushProse()
      let text = ready.joined(separator: "\n")
      ready = []
      if !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
        blocks.append(.markdown(trimBlankLines(text)))
      }
    }
    var index = 0
    while index < lines.count {
      let line = lines[index]
      if let open = fence {
        ready.append(line)
        if open.closes(with: line) { fence = nil }
        index += 1
      } else if let open = Fence(opening: line) {
        flushProse()
        ready.append(line)
        fence = open
        index += 1
      } else if depth < maxDepth, isQuoted(line) {
        var inner: [String] = []
        while index < lines.count, isQuoted(lines[index]) {
          let text = lines[index].drop { $0 == " " }.dropFirst()
          inner.append(String(text.first == " " ? text.dropFirst() : text))
          index += 1
        }
        if let alert = alert(in: inner) {
          flush()
          blocks.append(.alert(alert.kind, content: parse(alert.content, depth: depth + 1)))
          continue
        }
        let content = parse(inner, depth: depth + 1)
        if content.isEmpty { continue }
        if content.count == 1, case .markdown(let text) = content[0] {
          flushProse()
          ready += text.components(separatedBy: "\n").map { $0.isEmpty ? ">" : "> " + $0 }
        } else {
          flush()
          blocks.append(.quote(content))
        }
      } else if depth < maxDepth, let tag = detailsTags(in: line).first {
        let before = String(line[..<tag.range.lowerBound])
        // A list marker with nothing but the section after it would leave an empty bullet.
        if !matches(#"^\s*(?:[-*+]|\d+[.)])?\s*$"#, in: before) { prose.append(before) }
        lines[index] = String(line[tag.range.upperBound...])
        guard tag.opens else { continue }
        let body = takeSection(&lines, &index)
        let section = section(body, depth: depth + 1)
        flush()
        let open = matches(#"\sopen(?=[\s=>])"#, in: String(line[tag.range]))
        if section.content.isEmpty {
          blocks.append(.markdown(section.title))
        } else {
          blocks.append(.section(title: section.title, open: open, content: section.content))
        }
      } else {
        prose.append(line)
        index += 1
      }
    }
    flush()
    return blocks
  }

  private static func isQuoted(_ line: String) -> Bool {
    let text = line.drop { $0 == " " }
    return text.first == ">" && line.count - text.count <= 3
  }

  private static func alert(in quote: [String]) -> (kind: PullRequestAlert, content: [String])? {
    guard let start = quote.firstIndex(where: { !$0.allSatisfy(\.isWhitespace) }) else {
      return nil
    }
    let label = quote[start].trimmingCharacters(in: .whitespaces).lowercased()
    guard let kind = PullRequestAlert.allCases.first(where: { label == "[!\($0.rawValue)]" })
    else { return nil }
    return (kind, Array(quote[(start + 1)...]))
  }

  /// The `<details>` tags of one line, leaving out quoted code and table rows, where a section
  /// can't be drawn.
  private static func detailsTags(
    in line: String
  ) -> [(range: Range<String.Index>, opens: Bool)] {
    guard line.contains("<"), !isTableRow(line) else { return [] }
    let masked = maskCode(line)
    return expression(#"<(/?)details(?=[\s>])[^>]*>"#).matches(in: masked, range: whole(masked))
      .compactMap { match in
        Range(match.range, in: line).map { ($0, match.range(at: 1).length == 0) }
      }
  }

  /// Reads up to the `</details>` matching a tag that was just opened, leaving `index` at what
  /// follows it. An unclosed section runs to the end.
  private static func takeSection(_ lines: inout [String], _ index: inout Int) -> [String] {
    var body: [String] = []
    var fence: Fence?
    var depth = 1
    while index < lines.count {
      let line = lines[index]
      if let open = fence {
        if open.closes(with: line) { fence = nil }
      } else if let open = Fence(opening: line) {
        fence = open
      } else if !isQuoted(line) {
        for tag in detailsTags(in: line) {
          depth += tag.opens ? 1 : -1
          if depth == 0 {
            body.append(String(line[..<tag.range.lowerBound]))
            lines[index] = String(line[tag.range.upperBound...])
            return body
          }
        }
      }
      body.append(line)
      index += 1
    }
    return body
  }

  private static func section(
    _ body: [String], depth: Int
  ) -> (title: String, content: [PullRequestBlock]) {
    // Sections inside a list are indented with it, which would turn their text into code.
    let indent =
      body.dropFirst().filter { !$0.allSatisfy(\.isWhitespace) }
      .map { $0.prefix { $0 == " " }.count }.min() ?? 0
    let lines = body.prefix(1) + body.dropFirst().map { String($0.dropFirst(indent)) }
    let text = lines.joined(separator: "\n")
    guard
      let summary = expression(#"^\s*<summary(?:\s[^>]*)?>([\s\S]*?)</summary\s*>"#)
        .firstMatch(in: text, range: whole(text)),
      let tag = Range(summary.range, in: text), let label = Range(summary.range(at: 1), in: text)
    else { return ("Details", parse(Array(lines), depth: depth)) }
    let content = String(text[tag.upperBound...])
    var title = singleLine(convert(String(text[label]).components(separatedBy: "\n")))
    // Titles are drawn bold already, and aren't headings inside their row.
    title = replace(#"^#{1,6}\s+"#, in: title, with: "")
    if title.count > 4, title.hasPrefix("**"), title.hasSuffix("**") {
      let words = title.dropFirst(2).dropLast(2)
      if !words.contains("**") { title = String(words) }
    }
    return (
      title.isEmpty ? "Details" : title,
      parse(content.components(separatedBy: "\n"), depth: depth)
    )
  }

  /// Drops `<!-- hidden notes -->`, which bots use to keep their state, except inside code.
  private static func withoutComments(_ lines: [String]) -> [String] {
    var output: [String] = []
    var fence: (open: Fence, quoted: Bool)?
    var hidden = false
    for line in lines {
      if !hidden {
        let quoted = isQuoted(line)
        let text = quoted ? String(line.drop { $0 == ">" || $0 == " " }) : line
        if let current = fence, quoted || !current.quoted {
          output.append(line)
          if current.open.closes(with: text) { fence = nil }
          continue
        }
        fence = Fence(opening: text).map { ($0, quoted) }
        if fence != nil {
          output.append(line)
          continue
        }
      }
      let startedHidden = hidden
      var kept = ""
      var rest = line
      while true {
        if hidden {
          guard let end = rest.range(of: "-->") else { break }
          rest = String(rest[end.upperBound...])
          hidden = false
        } else {
          guard rest.contains("<!--") else {
            kept += rest
            break
          }
          let masked = maskCode(rest)
          guard let start = masked.range(of: "<!--"),
            let tag = Range(NSRange(start, in: masked), in: rest)
          else {
            kept += rest
            break
          }
          kept += rest[..<tag.lowerBound]
          rest = String(rest[tag.upperBound...])
          hidden = true
        }
      }
      if !startedHidden || !kept.allSatisfy(\.isWhitespace) { output.append(kept) }
    }
    return output
  }

  // MARK: HTML in prose

  private static let stashStart = "\u{E000}"
  private static let stashEnd = "\u{E001}"
  private static let unchecked = "☐"
  // Drawn as text, not as an emoji.
  private static let checked = "☑\u{FE0E}"

  private static let blockTags =
    "address|article|aside|blockquote|center|dd|details|div|dl|dt|figcaption|figure|footer|header"
    + "|main|nav|ol|p|section|summary|table|tbody|tfoot|thead|tr|ul"
  private static let otherTags =
    "a|abbr|b|big|caption|cite|code|col|colgroup|del|dfn|em|font|g-emoji|h[1-6]|i|img|ins|kbd|li"
    + "|mark|picture|pre|q|rp|rt|ruby|s|samp|small|source|span|strike|strong|sub|sup|td|th|time"
    + "|tt|u|var|video|wbr"

  private static func convert(_ lines: [String]) -> String {
    // Inline code is kept aside so the tags it quotes stay readable.
    var stash: [String] = []
    func restore(_ text: String) -> String {
      guard text.contains(stashStart) else { return text }
      return replace("\(stashStart)(\\d+)\(stashEnd)", in: text) { stash[Int($0[1]) ?? 0] }
    }
    func keep(_ code: String) -> String {
      stash.append(restore(code))
      return "\(stashStart)\(stash.count - 1)\(stashEnd)"
    }
    var insideHTML = false
    var text = lines.map { line in
      // A line break would end the table.
      if isTableRow(line) {
        return !line.contains("<") ? line : replace(
          #"\s*(?:<br\s*/?>|</?(?:\#(blockTags)|li|hr|h[1-6])(?=[\s/>])[^>]*>)\s*"#, in: line,
          with: " ")
      }
      let trimmed = line.trimmingCharacters(in: .whitespaces)
      if trimmed.isEmpty {
        insideHTML = false
      } else if !insideHTML, trimmed.hasPrefix("<") {
        insideHTML = matches(#"^</?(?:\#(blockTags)|li|h[1-6])(?=[\s/>])"#, in: trimmed)
      }
      // Indentation of nested HTML is layout, not a code block.
      return insideHTML ? trimmed : line
    }.joined(separator: "\n")
    if text.contains("`") { text = replace(codeSpan, in: text) { keep($0[0]) } }
    if text.contains("<") { text = withoutTags(text, keep: keep) }
    if text.contains("[ ]") || text.contains("[x]") || text.contains("[X]") {
      text = withCheckboxes(text)
    }
    text = decode(text)
    text = replace(#"(?<=\S)[ ]{2,}(?=\S)"#, in: text, with: " ")
    text = replace(#"(?m)^[ \t]+$"#, in: text, with: "")
    text = replace(#"\n{3,}"#, in: text, with: "\n\n")
    return restore(text)
  }

  private static func withoutTags(_ source: String, keep: (String) -> String) -> String {
    var text = source
    text = replace(#"<(code|kbd|samp|tt)(?:\s[^>]*)?>([\s\S]*?)</\1\s*>"#, in: text) {
      let code = decode(singleLine(replace(#"</?[a-z][^>]*>"#, in: $0[2], with: "")))
      if code.isEmpty { return "" }
      return keep(code.contains("`") ? "`` \(code) ``" : "`\(code)`")
    }
    // Images keep their description; small ones are icons beside a label that says the same.
    text = replace(#"<img\s[^>]*>"#, in: text) {
      let width = attribute("width", in: $0[0]).flatMap { Int($0.prefix(while: \.isNumber)) }
      return width.map { $0 <= 24 } == true ? "" : attribute("alt", in: $0[0]) ?? ""
    }
    text = replace(#"</?(?:picture|source|video)(?=[\s/>])[^>]*>"#, in: text, with: "")
    text = replace(#"<a\s[^>]*>([\s\S]*?)</a\s*>"#, in: text) {
      let label = singleLine($0[1])
      guard let link = attribute("href", in: $0[0]), !label.isEmpty else { return label }
      return link.contains { "() ".contains($0) } ? "[\(label)](<\(link)>)" : "[\(label)](\(link))"
    }
    for (tags, mark) in [("b|strong", "**"), ("i|em", "*"), ("s|strike|del", "~~")] {
      text = replace(#"<(\#(tags))(?:\s[^>]*)?>([\s\S]*?)</\1\s*>"#, in: text) {
        let words = $0[2].trimmingCharacters(in: .whitespacesAndNewlines)
        guard !words.isEmpty, !words.contains("\n\n") else { return $0[2] }
        // Markdown only reads the marks when they touch the words.
        let before = $0[2].prefix(while: \.isWhitespace)
        let after = $0[2].reversed().prefix(while: \.isWhitespace).reversed()
        return before + mark + words + mark + String(after)
      }
    }
    text = replace(#"<h([1-6])(?:\s[^>]*)?>([\s\S]*?)</h\1\s*>"#, in: text) {
      let title = singleLine($0[2])
      let marks = String(repeating: "#", count: Int($0[1]) ?? 1)
      return title.isEmpty ? "" : "\n\n\(marks) \(title)\n\n"
    }
    text = replace(#"<dt(?:\s[^>]*)?>([\s\S]*?)</dt\s*>"#, in: text) {
      let term = singleLine($0[1])
      return term.isEmpty || term.contains("**") ? "\n\n\(term)\n\n" : "\n\n**\(term)**\n\n"
    }
    text = replace(#"[ \t]*<br\s*/?>[ \t]*\n?"#, in: text, with: "  \n")
    text = replace(#"[ \t]*<hr(?:\s[^>]*)?/?>[ \t]*"#, in: text, with: "\n\n---\n\n")
    text = replace(#"[ \t]*\n?[ \t]*<li(?:\s[^>]*)?>\s*"#, in: text, with: "\n- ")
    text = replace(#"[ \t]*</?(?:\#(blockTags))(?=[\s/>])[^>]*>[ \t]*"#, in: text, with: "\n\n")
    text = replace(#"</t[dh]\s*>"#, in: text, with: " ")
    text = replace(#"</?(?:\#(otherTags))(?=[\s/>])[^>]*>"#, in: text, with: "")
    return text
  }

  /// The renderer has no checkboxes, so they are drawn as characters. A task at the start of a line
  /// takes its box instead of a bullet, as on GitHub; an indented one stays in its list.
  private static func withCheckboxes(_ text: String) -> String {
    var output: [String] = []
    var afterTask = false
    for line in text.components(separatedBy: "\n") {
      let nested = replace(#"^([ \t]+(?:[-*+]|\d+[.)])[ \t]+)\[([ x])\](?=\s)"#, in: line) {
        $0[1] + ($0[2] == " " ? unchecked : checked)
      }
      let task = replace(#"^(?:[-*+]|\d+[.)])[ \t]+\[([ x])\][ \t]+(.*?)[ \t]*$"#, in: line) {
        "\($0[1] == " " ? unchecked : checked) \($0[2])  "
      }
      let isTask = task != line
      let continues = line.first?.isWhitespace ?? true
      // Tasks share a paragraph, one to a line, apart from the text around them.
      if isTask != afterTask, !(afterTask && continues), output.last?.isEmpty == false {
        output.append("")
      }
      output.append(isTask ? task : nested)
      afterTask = isTask || (afterTask && continues && !line.isEmpty)
    }
    return output.joined(separator: "\n")
  }

  private static func isTableRow(_ line: String) -> Bool {
    line.first { !$0.isWhitespace } == "|"
  }

  private static func singleLine(_ text: String) -> String {
    replace(#"\s+"#, in: text, with: " ").trimmingCharacters(in: .whitespaces)
  }

  private static func trimBlankLines(_ text: String) -> String {
    replace(#"^(?:[ \t]*\n)+|\s+$"#, in: text, with: "")
  }

  private static func decode(_ text: String) -> String {
    guard text.contains("&") else { return text }
    var text = text
    for (entity, character) in [
      ("&nbsp;", " "), ("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"),
      ("&apos;", "'"),
      ("&amp;", "&"),
    ] {
      text = text.replacingOccurrences(of: entity, with: character)
    }
    return text
  }

  private static func attribute(_ name: String, in tag: String) -> String? {
    let pattern = #"\s\#(name)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))"#
    guard let match = expression(pattern).firstMatch(in: tag, range: whole(tag)) else {
      return nil
    }
    return (1...3).lazy.compactMap { Range(match.range(at: $0), in: tag) }.first
      .map { String(tag[$0]) }
  }

  // MARK: Matching

  private static let codeSpan = #"(?<!`)(`+)(?!`)[^\n]*?[^`\n]\1(?!`)"#

  /// The line with its inline code blanked out, at the same offsets.
  private static func maskCode(_ line: String) -> String {
    guard line.contains("`") else { return line }
    return replace(codeSpan, in: line) { String(repeating: "x", count: $0[0].utf16.count) }
  }

  private static let expressions = Mutex<[String: NSRegularExpression]>([:])

  private static func expression(_ pattern: String) -> NSRegularExpression {
    expressions.withLock { known in
      if let expression = known[pattern] { return expression }
      // Every pattern is written in this file.
      let expression = try! NSRegularExpression(pattern: pattern, options: [.caseInsensitive])
      known[pattern] = expression
      return expression
    }
  }

  private static func matches(_ pattern: String, in text: String) -> Bool {
    expression(pattern).firstMatch(in: text, range: whole(text)) != nil
  }

  private static func replace(_ pattern: String, in text: String, with template: String) -> String {
    expression(pattern).stringByReplacingMatches(
      in: text, range: whole(text), withTemplate: template)
  }

  /// Replaces each match with what `transform` makes of its groups; a missing group is empty.
  private static func replace(
    _ pattern: String, in text: String, using transform: ([String]) -> String
  ) -> String {
    var output = ""
    var end = text.startIndex
    for match in expression(pattern).matches(in: text, range: whole(text)) {
      guard let range = Range(match.range, in: text) else { continue }
      output += text[end..<range.lowerBound]
      output += transform(
        (0..<match.numberOfRanges).map { group in
          Range(match.range(at: group), in: text).map { String(text[$0]) } ?? ""
        })
      end = range.upperBound
    }
    return end == text.startIndex ? text : output + text[end...]
  }

  private static func whole(_ text: String) -> NSRange {
    NSRange(location: 0, length: text.utf16.count)
  }
}
