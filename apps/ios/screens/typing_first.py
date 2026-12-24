"""Adds, on the runner only, the proof that this Mac can drive the app at all."""
p = "apps/ios/UITests/NativeChatTests.swift"
s = open(p).read()
mark = "  /// Scrolled back, a chat goes to its end"
assert s.count(mark) == 1
s = s.replace(mark, """  @MainActor func testTheMacCanTypeIntoTheApp() throws {
    let app = try connectedComposerApp()
    let composer = app.textViews["chat-composer"]
    let start = Date()
    composer.tap()
    composer.typeText("Typing works")
    XCTAssertEqual(composer.value as? String, "Typing works")
    XCTAssertLessThan(Date().timeIntervalSince(start), 45, "too slow to test anything")
  }

""" + mark)
open(p, "w").write(s)
