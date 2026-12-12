import Testing

@testable import ZuseCore

@Test func guessesReplaceEachOtherUntilASentenceSettles() {
  var said = DictatedText()
  said.hear("Fix the", settled: false)
  said.hear("Fix the sidebar.", settled: true)
  said.hear(" Then", settled: false)
  said.hear(" Then push it", settled: false)
  #expect(said.text == "Fix the sidebar. Then push it")
  #expect(said.appended(to: "") == "Fix the sidebar. Then push it")
  #expect(said.appended(to: "Please:") == "Please: Fix the sidebar. Then push it")
  #expect(said.appended(to: "Please:\n") == "Please:\nFix the sidebar. Then push it")
}

@Test func aNewSentenceKeepsOneThatNeverSettled() {
  var said = DictatedText()
  said.hear("Open the workspace model", settled: false)
  said.hear("Then", settled: false)
  #expect(said.text == "Open the workspace model Then")
}

@Test func theLastWordOfARecognizerIsNotWrittenTwice() {
  var said = DictatedText()
  said.hear("Run the tests.", settled: true)
  said.hear("Run the tests.", settled: true, closing: true)
  #expect(said.text == "Run the tests.")
  said.hear("Run the tests. And push.", settled: true, closing: true)
  #expect(said.text == "Run the tests. And push.")

  // Said twice on purpose, it stays.
  var twice = DictatedText()
  twice.hear("Yes.", settled: true)
  twice.hear("Yes.", settled: true)
  #expect(twice.text == "Yes. Yes.")
}
