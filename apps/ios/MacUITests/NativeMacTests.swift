import XCTest

final class NativeMacTests: XCTestCase {
  @MainActor func testLargeTranscriptStartsAtLatestAndKeepsComposerVisible() {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--large-transcript"]
    app.launch()
    let transcript = app.tables["chat-transcript"]
    XCTAssertTrue(transcript.waitForExistence(timeout: 15))
    // 3,334 messages you sent, each but the last followed by one reply and the actions under it.
    let last = transcript.tableRows.element(boundBy: 9_999)
    XCTAssertTrue(last.waitForExistence(timeout: 10))
    XCTAssertTrue(last.isHittable, "The transcript must open at its latest message")
    XCTAssertTrue(last.staticTexts["Review the changes for task 9999."].exists)
    transcript.scroll(byDeltaX: 0, deltaY: 600)
    XCTAssertTrue(
      app.descendants(matching: .any).matching(identifier: "chat-composer").firstMatch.exists)
    let screenshot = XCTAttachment(screenshot: app.screenshot())
    screenshot.name = "Native Mac large transcript"
    screenshot.lifetime = .keepAlways
    add(screenshot)
  }
}
