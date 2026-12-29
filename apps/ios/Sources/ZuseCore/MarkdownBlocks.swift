import Foundation

public struct MarkdownBlock: Identifiable, Equatable, Sendable {
  public enum Kind: Equatable, Sendable {
    case text, diagram, fileCitation
    /// What a picture shows; `content` is where it is.
    case picture(String)
    /// A web page an agent made; `content` is its file's path.
    case page
  }
  public let id: Int
  public let kind: Kind
  public let content: String
  /// Whether a picture is on the web rather than a file on the chat's computer.
  public var isRemote: Bool { Self.isRemote(content) }
  private static func isRemote(_ source: String) -> Bool {
    let start = source.prefix(8).lowercased()
    return start.hasPrefix("http://") || start.hasPrefix("https://")
  }
  public static func parse(_ markdown: String) -> [MarkdownBlock] {
    var blocks: [MarkdownBlock] = []
    var text: [String] = []
    var diagram: [String] = []
    var fence: (character: Character, length: Int, diagram: Bool)?
    func appendText() {
      if !text.isEmpty {
        blocks.append(
          MarkdownBlock(id: blocks.count, kind: .text, content: text.joined(separator: "\n")))
        text = []
      }
    }
    for line in markdown.components(separatedBy: "\n") {
      let trimmed = line.drop(while: { $0 == " " })
      let indent = line.count - trimmed.count
      let character = trimmed.first ?? " "
      let length = trimmed.prefix(while: { $0 == character }).count
      if let active = fence {
        if indent <= 3, character == active.character, length >= active.length,
          trimmed.dropFirst(length).trimmingCharacters(in: .whitespaces).isEmpty
        {
          if active.diagram {
            appendText()
            blocks.append(
              MarkdownBlock(
                id: blocks.count, kind: .diagram,
                content: diagram.dropFirst().joined(separator: "\n")))
            diagram = []
          } else {
            text.append(line)
          }
          fence = nil
        } else if active.diagram {
          diagram.append(line)
        } else {
          text.append(line)
        }
      } else if indent <= 3, character == "`" || character == "~", length >= 3 {
        let language = trimmed.dropFirst(length).trimmingCharacters(in: .whitespaces)
        let isDiagram = language.lowercased() == "mermaid"
        fence = (character, length, isDiagram)
        if isDiagram { diagram = [line] } else { text.append(line) }
      } else {
        text.append(line)
      }
    }
    if !diagram.isEmpty { text.append(contentsOf: diagram) }
    appendText()
    return blocks.flatMap { block in
      block.kind == .text ? splitCitations(block.content) : [block]
    }.flatMap { block in
      block.kind == .text
        ? sections(block.content).map { MarkdownBlock(id: 0, kind: .text, content: $0) } : [block]
    }.enumerated().map { index, block in
      MarkdownBlock(id: index, kind: block.kind, content: block.content)
    }
  }
}

extension MarkdownBlock {
  /// Splits directives only in prose. Code fences and matching inline backtick runs stay literal.
  private static func splitCitations(_ source: String) -> [MarkdownBlock] {
    let chars = Array(source)
    var result: [MarkdownBlock] = []
    var start = 0
    var index = 0
    var fence: (character: Character, length: Int, quotes: Int, listIndent: Int)?
    func escaped(_ position: Int) -> Bool {
      var previous = position
      while previous > 0 && chars[previous - 1] == "\\" { previous -= 1 }
      return (position - previous) % 2 == 1
    }
    func emit(_ end: Int) {
      if end > start {
        result.append(MarkdownBlock(id: 0, kind: .text, content: String(chars[start..<end])))
      }
    }
    while index < chars.count {
      if index == 0 || chars[index - 1] == "\n" {
        let lineEnd = chars[index...].firstIndex(of: "\n") ?? chars.count
        var marker = index
        var quotes = 0
        var indented = false
        var listIndent = 0
        // Strip quote/list containers only for recognizing code boundaries. The emitted
        // Markdown keeps every original character and its container structure.
        while marker < lineEnd {
          var columns = 0
          while marker < lineEnd, chars[marker] == " " || chars[marker] == "\t" {
            columns += chars[marker] == "\t" ? 4 - columns % 4 : 1
            marker += 1
          }
          if columns >= 4,
            !(fence.map { $0.listIndent > 0 && columns <= $0.listIndent + 3 } ?? false)
          {
            indented = true
            break
          }
          if marker < lineEnd, chars[marker] == ">" {
            quotes += 1
            marker += 1
            if marker < lineEnd, chars[marker] == " " { marker += 1 }
            continue
          }
          var listEnd = marker
          if marker < lineEnd, ["-", "+", "*"].contains(chars[marker]) {
            listEnd += 1
          } else {
            while listEnd < lineEnd, chars[listEnd].isNumber { listEnd += 1 }
            if listEnd == marker || listEnd - marker > 9 || listEnd >= lineEnd
              || (chars[listEnd] != "." && chars[listEnd] != ")")
            {
              listEnd = marker
            } else {
              listEnd += 1
            }
          }
          if listEnd > marker, listEnd < lineEnd,
            chars[listEnd] == " " || chars[listEnd] == "\t"
          {
            listIndent += columns + listEnd - marker + 1
            marker = listEnd + 1
            continue
          }
          break
        }
        if let active = fence, quotes < active.quotes { fence = nil }
        if indented {
          index = lineEnd
          continue
        }
        if marker < lineEnd, chars[marker] == "`" || chars[marker] == "~" {
          var end = marker
          while end < lineEnd && chars[end] == chars[marker] { end += 1 }
          if let active = fence {
            if chars[marker] == active.character, end - marker >= active.length,
              chars[end..<lineEnd].allSatisfy({ $0.isWhitespace })
            {
              fence = nil
            }
          } else if end - marker >= 3 {
            fence = (chars[marker], end - marker, quotes, listIndent)
          }
          if fence != nil || end - marker >= 3 {
            index = lineEnd
            continue
          }
        }
      }
      if fence != nil {
        index += 1
        continue
      }
      if chars[index] == "`", !escaped(index) {
        var end = index
        while end < chars.count && chars[end] == "`" { end += 1 }
        var closing = end
        var matched = false
        while closing < chars.count {
          if chars[closing] != "`" {
            closing += 1
            continue
          }
          var runEnd = closing
          while runEnd < chars.count && chars[runEnd] == "`" { runEnd += 1 }
          if runEnd - closing == end - index {
            index = runEnd
            matched = true
            break
          }
          closing = runEnd
        }
        if !matched { index = end }
        continue
      }
      let prefix = Array(":codex-file-citation{")
      if !escaped(index), chars[index...].starts(with: prefix),
        let citation = citation(chars, from: index + prefix.count)
      {
        emit(index)
        result.append(MarkdownBlock(id: 0, kind: .fileCitation, content: citation.path))
        index = citation.end
        start = index
      } else if !escaped(index), let found = picture(chars, from: index) ?? page(chars, from: index)
      {
        emit(index)
        result.append(MarkdownBlock(id: 0, kind: found.kind, content: found.content))
        index = found.end
        start = index
      } else {
        index += 1
      }
    }
    emit(chars.count)
    return result
  }

  private typealias Found = (kind: Kind, content: String, end: Int)

  private static func lineStart(_ chars: [Character], _ from: Int) -> Int {
    chars[..<from].lastIndex(of: "\n").map { $0 + 1 } ?? 0
  }

  /// `![what it shows](where "title")`. One inside a link or a table stays text.
  private static func picture(_ chars: [Character], from: Int) -> Found? {
    guard chars[from] == "!", from + 1 < chars.count, chars[from + 1] == "[",
      from == 0 || chars[from - 1] != "[",
      chars[lineStart(chars, from)..<from].first(where: { !$0.isWhitespace }) != "|"
    else { return nil }
    let end = chars[from...].firstIndex(of: "\n") ?? chars.count
    guard let close = (from + 2..<end).first(where: { chars[$0] == "]" && $0 + 1 < end && chars[$0 + 1] == "(" })
    else { return nil }
    var index = close + 2
    let angled = index < end && chars[index] == "<"
    if angled { index += 1 }
    let start = index
    var depth = 0
    while index < end {
      let character = chars[index]
      if angled {
        if character == ">" { break }
      } else if character == "(" {
        depth += 1
      } else if character == ")" {
        if depth == 0 { break }
        depth -= 1
      } else if character == " " {
        break
      }
      index += 1
    }
    let source = String(chars[start..<index])
    if angled { index += 1 }
    // A title may follow; nothing shows it on a phone.
    let rest = String(chars[min(index, end)..<end])
    guard !source.isEmpty, !source.lowercased().hasPrefix("data:"),
      !source.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }),
      let title = rest.range(
        of: #"^\s*(?:"[^"]*"|'[^']*')?\s*\)"#, options: .regularExpression)
    else { return nil }
    let file = source.hasPrefix("file://") ? String(source.dropFirst(7)) : source
    return (
      .picture(String(chars[(from + 2)..<close]).trimmingCharacters(in: .whitespaces)),
      isRemote(source) ? source : file.removingPercentEncoding ?? file,
      min(index, end) + rest[title].count
    )
  }

  /// A web page an agent drew, on a line of its own; the same words elsewhere stay text.
  private static func page(_ chars: [Character], from: Int) -> Found? {
    let opening = Array("\u{E200}visualize\u{E202}")
    guard chars[from] == opening[0], chars[from...].starts(with: opening),
      let close = chars[from...].firstIndex(of: "\u{E201}"),
      chars[lineStart(chars, from)..<from].allSatisfy(\.isWhitespace),
      chars[(close + 1)...].prefix(while: { $0 != "\n" }).allSatisfy(\.isWhitespace),
      let value = try? JSONValue(
        json: Data(String(chars[(from + opening.count)..<close]).utf8)),
      let path = value["path"].string, path.hasPrefix("/"),
      [".html", ".htm"].contains(where: path.lowercased().hasSuffix),
      !path.unicodeScalars.contains(where: {
        CharacterSet.controlCharacters.contains($0) || $0 == "\\"
      })
    else { return nil }
    return (.page, path, close + 1)
  }

  private static func citation(_ chars: [Character], from start: Int) -> (path: String, end: Int)? {
    var index = start
    var attributes: [String: String] = [:]
    func spaces() { while index < chars.count && chars[index].isWhitespace { index += 1 } }
    while index < chars.count {
      spaces()
      if index < chars.count, chars[index] == "}" {
        guard let path = attributes["path"], !path.trimmingCharacters(in: .whitespaces).isEmpty,
          !path.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) })
        else { return nil }
        return (path, index + 1)
      }
      let keyStart = index
      while index < chars.count && chars[index].isLetter { index += 1 }
      let key = String(chars[keyStart..<index])
      guard ["path", "purpose"].contains(key), attributes[key] == nil else { return nil }
      spaces()
      guard index < chars.count, chars[index] == "=" else { return nil }
      index += 1
      spaces()
      guard index < chars.count, chars[index] == "\"" else { return nil }
      index += 1
      var value = ""
      while index < chars.count && chars[index] != "\"" {
        if chars[index] == "\\" {
          index += 1
          guard index < chars.count, chars[index] == "\\" || chars[index] == "\"" else {
            return nil
          }
        }
        value.append(chars[index])
        index += 1
      }
      guard index < chars.count else { return nil }
      index += 1
      attributes[key] = value
      guard index < chars.count, chars[index].isWhitespace || chars[index] == "}" else {
        return nil
      }
    }
    return nil
  }
}

extension MarkdownBlock {
  /// Whether a section opens with a heading, which stands further from what is above it.
  public var startsWithHeading: Bool { kind == .text && content.hasPrefix("#") }

  /// The last blocks, with about `size` characters in them.
  public static func tail(_ blocks: [MarkdownBlock], size: Int) -> ArraySlice<MarkdownBlock> {
    var start = blocks.endIndex
    var shown = 0
    while start > blocks.startIndex, start == blocks.endIndex || shown < size {
      start -= 1
      shown += blocks[start].content.utf8.count
    }
    return blocks[start...]
  }

  /// Prose in parts that read the same drawn one after another. Code, tables, quotes and rules
  /// stand alone, so what is around them can be drawn as plain text. Long text is split again
  /// before a paragraph or heading, never inside a list, so a reply being written only redraws
  /// its last part.
  static func sections(_ text: String, size: Int = 900) -> [String] {
    let all = text.split(separator: "\n", omittingEmptySubsequences: false)
    var sections: [String] = []
    var lines: [Substring] = []
    var length = 0
    var fence: Substring?
    var math = false
    // A table, quote or rule: alone until the blank line after it.
    var alone = false
    func blank(_ line: Substring?) -> Bool { line?.allSatisfy(\.isWhitespace) ?? true }
    func close() {
      while let last = lines.last, blank(last) { lines.removeLast() }
      while let first = lines.first, blank(first) { lines.removeFirst() }
      if !lines.isEmpty { sections.append(lines.joined(separator: "\n")) }
      lines = []
      length = 0
      alone = false
    }
    for (index, line) in all.enumerated() {
      let content = line.drop { $0 == " " || $0 == "\t" }
      let opensFence = content.hasPrefix("```") || content.hasPrefix("~~~")
      if let open = fence {
        lines.append(line)
        let marks = content.prefix { $0 == open.first }
        // Only as many marks again, alone on their line, end a code block.
        if marks.hasPrefix(open), blank(content.dropFirst(marks.count)) {
          fence = nil
          if alone { close() }
        }
        continue
      }
      // A link defined anywhere is used anywhere.
      if content.first == "[", content.contains("]:") { return [text] }
      let afterBlank = blank(lines.last)
      if opensFence {
        fence = content.prefix { $0 == content.first }
        // Indented, it belongs to a list.
        if !math, content.startIndex == line.startIndex {
          close()
          alone = true
        }
      } else if content.hasPrefix("$$"), !content.dropFirst(2).contains("$$") {
        math.toggle()
      } else if !math, alone {
        if blank(line) { close() }
      } else if !math, afterBlank,
        standsAlone(line, next: index + 1 < all.count ? all[index + 1] : "")
      {
        close()
        alone = true
      } else if !math, afterBlank, length >= size, startsParagraph(line) {
        close()
      }
      lines.append(line)
      length += line.utf8.count + 1
    }
    close()
    return sections
  }
  private static func standsAlone(_ line: Substring, next: Substring) -> Bool {
    guard let first = line.first, !first.isWhitespace else { return false }
    if first == ">" { return true }
    if "-*_".contains(first), line.count >= 3, line.allSatisfy({ $0 == first }) { return true }
    return line.contains("|") && next.contains("|") && next.contains("-")
      && next.allSatisfy { "|-: \t".contains($0) }
  }
  private static func startsParagraph(_ line: Substring) -> Bool {
    guard let first = line.first, !first.isWhitespace, !"-*+>|[<$".contains(first) else {
      // Bold opens a paragraph; a star and a space opens a list.
      return line.hasPrefix("**")
    }
    let rest = line.drop(while: \.isNumber)
    return rest.startIndex == line.startIndex || !(rest.isEmpty || ".)".contains(rest.first!))
  }
}
