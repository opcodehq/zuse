import Testing

@testable import ZuseCore

@Test func diagramFencesPreserveSurroundingMarkdown() {
  let blocks = MarkdownBlock.parse("Before\n```mermaid\nflowchart LR\n A --> B\n```\nAfter")
  #expect(blocks.count == 3)
  #expect(blocks[0].content == "Before")
  #expect(blocks[1].kind == .diagram)
  #expect(blocks[1].content == "flowchart LR\n A --> B")
  #expect(blocks[2].content == "After")
}
@Test func incompleteAndNestedFencesStayReadableDuringStreaming() {
  let incomplete = "```mermaid\nflowchart LR\nA -->"
  #expect(MarkdownBlock.parse(incomplete).first?.content == incomplete)
  let example = "````markdown\n```mermaid\nA --> B\n```\n````"
  #expect(MarkdownBlock.parse(example).count == 1)
  #expect(MarkdownBlock.parse(example).first?.kind == .text)
  #expect(MarkdownBlock.parse(example).first?.content == example)
}

@Test func fileCitationsPreserveProseOrderAndEscapedPaths() {
  let source =
    #"Before :codex-file-citation{path="/Users/a/Quarterly report.pdf" purpose="output"} between :codex-file-citation{purpose="out\"put" path="/tmp/a\"b\\c.txt"} after"#
  let blocks = MarkdownBlock.parse(source)
  #expect(blocks.map(\.kind) == [.text, .fileCitation, .text, .fileCitation, .text])
  #expect(
    blocks.map(\.content) == [
      "Before ", "/Users/a/Quarterly report.pdf", " between ", #"/tmp/a"b\c.txt"#, " after",
    ])
  #expect(blocks.map(\.id) == Array(0..<5))
}

@Test func fileCitationsStayLiteralInCodeAndMalformedStreamingText() {
  let directive = #":codex-file-citation{path="/tmp/report.pdf" purpose="output"}"#
  for code in [
    "`\(directive)`", "``\(directive) ` literal``", "```text\n\(directive)\n```",
    "\\\(directive)", "~~~\n\(directive)\n~~~", "```text\n\(directive)", "`a\n\(directive)\nb`",
  ] {
    #expect(MarkdownBlock.parse(code).map(\.kind) == [.text])
    #expect(MarkdownBlock.parse(code).first?.content == code)
  }
  for malformed in [
    #":codex-file-citation{path="/tmp/re"#, #":codex-file-citation{purpose="output"}"#,
    #":codex-file-citation{path=""}"#, #":codex-file-citation{path="a" path="b"}"#,
    #":codex-file-citation{path="a" invalid="b"}"#, #":codex-file-citation{path="a\q"}"#,
  ] {
    #expect(MarkdownBlock.parse(malformed).first?.content == malformed)
    #expect(MarkdownBlock.parse(malformed).first?.kind == .text)
  }
  let surrounding = "```swift\n\(directive)\n```\n\(directive)\n```mermaid\nA --> B\n```\nEnd"
  #expect(MarkdownBlock.parse(surrounding).filter { $0.kind == .fileCitation }.count == 1)
  #expect(MarkdownBlock.parse(surrounding).filter { $0.kind == .diagram }.count == 1)
}

@Test func ordinaryWebSourceCitationsRemainMarkdownLinks() {
  let prose = "A source [report](https://example.org/report.pdf) and [1](https://example.org)."
  #expect(MarkdownBlock.parse(prose).map(\.kind) == [.text])
  #expect(MarkdownBlock.parse(prose).first?.content == prose)
}

@Test func fileCitationsStayLiteralInsideMarkdownCodeContainers() {
  let directive = #":codex-file-citation{path="/tmp/report.pdf" purpose="output"}"#
  for code in [
    "    \(directive)", "\t\(directive)", ">     \(directive)",
    "> ~~~text\n> \(directive)\n> ~~~", "> > ~~~\n> > \(directive)\n> > ~~~",
    "- ~~~text\n  \(directive)\n  ~~~", "1. ~~~\n   \(directive)\n   ~~~",
    "100. ~~~\n     \(directive)\n     ~~~",
    "> 100. ~~~\n>      \(directive)\n>      ~~~",
  ] {
    #expect(MarkdownBlock.parse(code).map(\.kind) == [.text])
    #expect(MarkdownBlock.parse(code).first?.content == code)
    let followed = code + "\n\n" + directive
    #expect(MarkdownBlock.parse(followed).filter { $0.kind == .fileCitation }.count == 1)
  }
}
