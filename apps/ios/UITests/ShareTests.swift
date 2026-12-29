import XCTest

final class ShareTests: XCTestCase {
  override func setUp() { continueAfterFailure = false }

  @MainActor private func launch(_ arguments: String...) throws -> XCUIApplication {
    guard let url = ProcessInfo.processInfo.environment["ZUSE_IOS_FIXTURE_URL"] else {
      throw XCTSkip("Run scripts/test-simulator.sh to start the RPC fixture.")
    }
    let app = XCUIApplication()
    app.launchArguments = ["--rpc-fixture", "--tab=chats"] + arguments
    app.launchEnvironment["ZUSE_IOS_FIXTURE_URL"] = url
    app.launch()
    return app
  }
  @MainActor private func capture(_ name: String) {
    let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
    attachment.name = name
    attachment.lifetime = .keepAlways
    add(attachment)
  }

  @MainActor func testAShareGoesIntoTheChosenChatAndWaitsToBeSent() throws {
    for look in ["light", "dark"] {
      let app = try launch("--share-preview", "-native.appearance", look)
      let chat = app.buttons.matching(
        NSPredicate(format: "label CONTAINS %@", "Fixture conversation")
      ).firstMatch
      XCTAssertTrue(app.navigationBars["Add to a chat"].waitForExistence(timeout: 20))
      XCTAssertTrue(chat.waitForExistence(timeout: 15))
      capture("share-picker-\(look)")
      chat.tap()
      let composer = app.textViews["chat-composer"]
      XCTAssertTrue(composer.waitForExistence(timeout: 15))
      let filled = expectation(
        for: NSPredicate(format: "value CONTAINS %@", "too close to the total"),
        evaluatedWith: composer)
      wait(for: [filled], timeout: 15)
      let send = app.buttons["Send message"]
      let ready = expectation(for: NSPredicate(format: "enabled == true"), evaluatedWith: send)
      wait(for: [ready], timeout: 20)
      XCTAssertTrue(app.staticTexts["Release notes.txt"].exists)
      capture("share-in-message-\(look)")
      app.terminate()
    }
  }

  @MainActor func testAShareThatIsPutOffWaitsOnTheChatsList() throws {
    let app = try launch("--share-preview=cut-short")
    XCTAssertTrue(app.staticTexts["Screen recording.mov"].waitForExistence(timeout: 20))
    capture("share-cut-short")
    app.navigationBars["Add to a chat"].buttons.firstMatch.tap()
    let choose = app.buttons["share-choose"]
    XCTAssertTrue(choose.waitForExistence(timeout: 10))
    capture("share-put-off")
    choose.tap()
    let new = app.buttons["share-new-chat"]
    XCTAssertTrue(new.waitForExistence(timeout: 10))
    new.tap()
    let prompt = app.textFields["new-chat-prompt"]
    XCTAssertTrue(prompt.waitForExistence(timeout: 10))
    XCTAssertTrue((prompt.value as? String)?.contains("too close to the total") == true)
    capture("share-new-chat")
  }

  /// The extension itself, from another app's share sheet.
  @MainActor func testSafariSharesAPageIntoZuse() throws {
    let app = try launch()
    app.terminate()
    let safari = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari")
    safari.launch()
    safari.open(URL(string: "https://example.com")!)
    XCTAssertTrue(safari.staticTexts["Learn more"].firstMatch.waitForExistence(timeout: 30))
    // A tip from iOS covers the menu the first time.
    let tip = safari.buttons["xmark.circle.fill"]
    if tip.waitForExistence(timeout: 5) { tip.tap() }
    let share = safari.buttons["ShareButton"]
    if !share.waitForExistence(timeout: 5) { safari.buttons["MoreMenuButton"].firstMatch.tap() }
    safari.buttons.matching(NSPredicate(format: "label == 'Share'")).firstMatch.tap()
    let zuse = safari.cells["Zuse"].firstMatch
    if !zuse.waitForExistence(timeout: 10) { capture("share-sheet-without-zuse") }
    capture("share-sheet")
    zuse.tap()
    // iOS may leave opening Zuse to the person; what was shared waits there either way.
    if !app.wait(for: .runningForeground, timeout: 10) {
      XCTAssertTrue(safari.staticTexts["Saved to Zuse"].exists)
      capture("share-saved")
      safari.buttons["Done"].firstMatch.tap()
      app.activate()
    }
    XCTAssertTrue(app.navigationBars["Add to a chat"].waitForExistence(timeout: 15))
    capture("share-from-safari")
  }
}
