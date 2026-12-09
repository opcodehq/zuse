import Foundation
import Testing

@testable import ZuseCore

private func screen(_ output: String, cols: Int = 20, rows: Int = 5) -> TerminalScreen {
  var screen = TerminalScreen(cols: cols, rows: rows)
  _ = screen.feed(output)
  return screen
}

@Test func hugeCsiCountsDoNotOverflowOrOverAllocate() {
  // Oversized move, insert and erase counts must not trap or allocate past the row.
  let shown = screen("abc\u{1B}[99999999999C\u{1B}[2;1H\u{1B}[99999999999@x\u{1B}[99999999999X")
  #expect(shown.cursorCol <= shown.lines[0].cells.count)
  #expect(shown.lines[shown.cursorLine].cells.count <= 20)
}
