import XCTest

/// Running chats outside the app: the lock screen, the Dynamic Island and the widgets, with the
/// sample `--progress-preview` puts there.
final class ProgressTests: XCTestCase {
  @MainActor private var springboard: XCUIApplication {
    XCUIApplication(bundleIdentifier: "com.apple.springboard")
  }

  override func setUp() { continueAfterFailure = false }

  @MainActor private func launch(_ arguments: String...) -> XCUIApplication {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--cloud-preview", "--progress-preview"] + arguments
    app.launch()
    return app
  }
  @MainActor private func capture(_ name: String) {
    let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
    attachment.name = name
    attachment.lifetime = .keepAlways
    add(attachment)
  }
  /// iOS asks once whether an app may show Live Activities.
  @MainActor private func allow() {
    let allow = springboard.buttons["Allow"]
    if allow.waitForExistence(timeout: 3) { allow.tap() }
  }

  @MainActor func testTheSettingHidesChatNames() {
    for look in ["light", "dark"] {
      let app = launch("--more=progress", "-native.appearance", look, "-progress.names", "YES")
      let names = app.switches["progress-names"]
      XCTAssertTrue(names.waitForExistence(timeout: 20))
      capture("settings-\(look)")
      names.switches.firstMatch.tap()
      capture("settings-names-hidden-\(look)")
      app.terminate()
    }
  }

  @MainActor func testRunningChatsShowOnTheLockScreen() {
    let app = launch()
    XCTAssertTrue(app.wait(for: .runningForeground, timeout: 20))
    XCUIDevice.shared.press(.home)
    allow()
    Thread.sleep(forTimeInterval: 2)
    capture("dynamic-island")
    let island = springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.035))
    island.press(forDuration: 1.2)
    Thread.sleep(forTimeInterval: 1)
    capture("dynamic-island-expanded")
    XCUIDevice.shared.press(.home)
    captureLockScreen("lock-screen")
  }
  @MainActor private func captureLockScreen(_ name: String) {
    XCUIDevice.shared.perform(NSSelectorFromString("pressLockButton"))
    Thread.sleep(forTimeInterval: 2)
    XCUIDevice.shared.press(.home)
    allow()
    Thread.sleep(forTimeInterval: 2)
    capture(name)
  }

  @MainActor func testTheWidgetGoesOnTheHomeScreen() throws {
    let app = launch()
    XCTAssertTrue(app.wait(for: .runningForeground, timeout: 20))
    XCUIDevice.shared.press(.home)
    allow()
    springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.7)).press(forDuration: 2)
    let edit = springboard.buttons["Edit"]
    guard edit.waitForExistence(timeout: 5) else {
      capture("widget-no-edit")
      throw XCTSkip("This iOS edits its Home Screen another way.")
    }
    edit.tap()
    springboard.buttons["Add Widget"].firstMatch.tap()
    let search = springboard.searchFields.firstMatch
    XCTAssertTrue(search.waitForExistence(timeout: 10))
    search.tap()
    search.typeText("Zuse")
    Thread.sleep(forTimeInterval: 2)
    capture("widget-search")
    let found = springboard.descendants(matching: .any).matching(
      NSPredicate(format: "label BEGINSWITH 'Zuse' AND elementType != %d", XCUIElement.ElementType.icon.rawValue)
    ).firstMatch
    if found.waitForExistence(timeout: 10) { found.tap() }
    Thread.sleep(forTimeInterval: 2)
    capture("widget-gallery-small")
    springboard.swipeLeft()
    Thread.sleep(forTimeInterval: 1)
    capture("widget-gallery-medium")
    springboard.swipeLeft()
    Thread.sleep(forTimeInterval: 1)
    capture("widget-gallery-large")
    let add = springboard.buttons.matching(NSPredicate(format: "label CONTAINS 'Add Widget'")).firstMatch
    if add.waitForExistence(timeout: 5) { add.tap() }
    XCUIDevice.shared.press(.home)
    Thread.sleep(forTimeInterval: 2)
    capture("home-screen")
    // One chat has the room of all three.
    app.terminate()
    XCTAssertTrue(launch("--one-chat").wait(for: .runningForeground, timeout: 20))
    Thread.sleep(forTimeInterval: 2)
    XCUIDevice.shared.press(.home)
    Thread.sleep(forTimeInterval: 2)
    capture("home-screen-one-chat")
    captureLockScreen("lock-screen-one-chat")
  }
}
