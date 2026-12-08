import Testing

@testable import ZuseCore

@Suite struct MarkdownBlockTests {
  private let prose = String(repeating: "word ", count: 30)

  @Test func longProseIsSplitBeforeParagraphsAndHeadings() {
    let parts = MarkdownBlock.sections("\(prose)\n\n## Next\n\(prose)\n\n**Bold** end", size: 100)
    #expect(parts.count == 3)
    #expect(parts[1].hasPrefix("## Next"))
    #expect(parts[2] == "**Bold** end")
  }
  @Test func listsCodeAndLinkedProseStayWhole() {
    let list = "- \(prose)\n\n- \(prose)\n\n  more\n\n- \(prose)"
    #expect(MarkdownBlock.sections(list, size: 100) == [list])
    let numbered = "1. \(prose)\n\n2. \(prose)"
    #expect(MarkdownBlock.sections(numbered, size: 100) == [numbered])
    let code = "````md\n\(prose)\n\n```\nlet a = 1\n\nlet b = 2\n```\n\nstill code\n````"
    #expect(MarkdownBlock.sections(code, size: 100) == [code])
    let linked = "\(prose)\n\nSee [docs][1].\n\n[1]: https://example.com"
    #expect(MarkdownBlock.sections(linked, size: 100) == [linked])
  }
  @Test func codeTablesQuotesAndRulesStandAlone() {
    let text =
      "One\n```swift\nlet a = 1\n\nlet b = 2\n```\nTwo\n\n| a | b |\n|---|---|\n| 1 | 2 |"
      + "\n\n> quoted\n\n---\n\n- item\n\n  ```\n  code\n  ```\n\nEnd\n\n```\nunfinished"
    #expect(
      MarkdownBlock.sections(text) == [
        "One", "```swift\nlet a = 1\n\nlet b = 2\n```", "Two", "| a | b |\n|---|---|\n| 1 | 2 |",
        "> quoted", "---", "- item\n\n  ```\n  code\n  ```\n\nEnd", "```\nunfinished",
      ])
  }
  @Test func aGrowingReplyChangesOnlyItsLastPart() {
    let start = Array(repeating: prose, count: 12).joined(separator: "\n\n")
    let before = MarkdownBlock.parse(start)
    let after = MarkdownBlock.parse(start + " and more")
    #expect(before.count > 1)
    #expect(before.dropLast() == after.dropLast())
  }
  @Test func theTailIsTheLastBlocks() {
    let blocks = MarkdownBlock.parse(Array(repeating: prose, count: 12).joined(separator: "\n\n"))
    #expect(MarkdownBlock.tail(blocks, size: 1).map(\.id) == [blocks.count - 1])
    #expect(MarkdownBlock.tail(blocks, size: .max).count == blocks.count)
    #expect(MarkdownBlock.tail([], size: 100).isEmpty)
  }
}
