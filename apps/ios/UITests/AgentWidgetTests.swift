import XCTest

/// Widgets agents make: the card in the chat, the settings page and the Home Screen, with the
/// samples of `--widget-preview`.
final class AgentWidgetTests: XCTestCase {
  @MainActor private var springboard: XCUIApplication {
    XCUIApplication(bundleIdentifier: "com.apple.springboard")
  }

  override func setUp() { continueAfterFailure = false }

  @MainActor private func launch(_ arguments: String...) -> XCUIApplication {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--widget-preview"] + arguments
    app.launch()
    return app
  }
  @MainActor private func capture(_ name: String) {
    let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
    attachment.name = name
    attachment.lifetime = .keepAlways
    add(attachment)
  }

  @MainActor func testTheChatShowsTheWidgetAndHowToAddIt() {
    for look in ["light", "dark"] {
      let app = launch("-native.appearance", look)
      let add = app.buttons["add-widget"].firstMatch
      XCTAssertTrue(add.waitForExistence(timeout: 20))
      XCTAssertTrue(app.staticTexts["Ships on Friday"].exists)
      capture("agent-widget-chat-\(look)")
      add.tap()
      XCTAssertTrue(app.navigationBars["Add to Home Screen"].waitForExistence(timeout: 5))
      capture("agent-widget-steps-\(look)")
      app.terminate()
    }
  }

  @MainActor func testTheSettingsListEveryWidget() {
    for look in ["light", "dark"] {
      let app = launch("--more=widgets", "-native.appearance", look)
      XCTAssertTrue(app.staticTexts["Open pull requests"].waitForExistence(timeout: 20))
      capture("agent-widget-settings-\(look)")
      app.terminate()
    }
  }

  @MainActor func testTheWidgetGoesOnTheHomeScreen() throws {
    let app = launch()
    XCTAssertTrue(app.buttons["add-widget"].firstMatch.waitForExistence(timeout: 20))
    XCUIDevice.shared.press(.home)
    springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.7)).press(forDuration: 2)
    let edit = springboard.buttons["Edit"]
    guard edit.waitForExistence(timeout: 5) else {
      throw XCTSkip("This iOS edits its Home Screen another way.")
    }
    edit.tap()
    springboard.buttons["Add Widget"].firstMatch.tap()
    let search = springboard.searchFields.firstMatch
    XCTAssertTrue(search.waitForExistence(timeout: 10))
    search.tap()
    search.typeText("Zuse")
    let found = springboard.descendants(matching: .any).matching(
      NSPredicate(
        format: "label BEGINSWITH 'Zuse' AND elementType != %d",
        XCUIElement.ElementType.icon.rawValue)
    ).firstMatch
    if found.waitForExistence(timeout: 10) { found.tap() }
    // The gallery lists the running chats' three sizes first.
    for _ in 0..<5 {
      Thread.sleep(forTimeInterval: 1)
      springboard.swipeLeft()
    }
    Thread.sleep(forTimeInterval: 1)
    capture("agent-widget-gallery")
    let add = springboard.buttons.matching(NSPredicate(format: "label CONTAINS 'Add Widget'"))
      .firstMatch
    if add.waitForExistence(timeout: 5) { add.tap() }
    Thread.sleep(forTimeInterval: 1)
    XCUIDevice.shared.press(.home)
    Thread.sleep(forTimeInterval: 2)
    capture("agent-widget-home-screen")
  }
}
