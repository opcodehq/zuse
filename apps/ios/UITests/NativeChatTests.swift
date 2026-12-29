import UIKit
import UniformTypeIdentifiers
import XCTest

final class NativeChatTests: XCTestCase {
  @MainActor private func connectedComposerApp() throws -> XCUIApplication {
    guard let url = ProcessInfo.processInfo.environment["ZUSE_IOS_FIXTURE_URL"] else {
      throw XCTSkip("Run scripts/test-simulator.sh to start the RPC fixture.")
    }
    let app = XCUIApplication()
    app.launchArguments = ["--rpc-fixture", "--tab=chats"]
    app.launchEnvironment["ZUSE_IOS_FIXTURE_URL"] = url
    app.launch()
    let chat = app.staticTexts["Fixture conversation"].firstMatch
    XCTAssertTrue(chat.waitForExistence(timeout: 15))
    chat.tap()
    XCTAssertTrue(app.textViews["chat-composer"].waitForExistence(timeout: 15))
    return app
  }

  @MainActor func testConnectedNewChatCreatesAndSendsWithNativeComposer() throws {
    guard let url = ProcessInfo.processInfo.environment["ZUSE_IOS_FIXTURE_URL"] else {
      throw XCTSkip("Run scripts/test-simulator.sh to start the local RPC fixture.")
    }
    let app = XCUIApplication()
    app.launchArguments = ["--rpc-fixture", "--tab=chats"]
    app.launchEnvironment["ZUSE_IOS_FIXTURE_URL"] = url
    app.launch()
    XCTAssertTrue(app.staticTexts["Fixture conversation"].firstMatch.waitForExistence(timeout: 15))
    XCTAssertTrue(app.staticTexts["#42"].waitForExistence(timeout: 10))
    app.buttons["chats-more"].tap()
    app.buttons["New chat"].firstMatch.tap()
    XCTAssertTrue(app.buttons["new-chat-destination"].waitForExistence(timeout: 5))
    let create = app.buttons["new-chat-create"]
    XCTAssertTrue(create.waitForExistence(timeout: 10))
    let ready = expectation(for: NSPredicate(format: "enabled == true"), evaluatedWith: create)
    wait(for: [ready], timeout: 10)
    let firstPrompt = app.textFields["new-chat-prompt"]
    firstPrompt.tap()
    firstPrompt.typeText("Start with this prompt")
    create.tap()
    XCTAssertTrue(app.staticTexts["Start with this prompt"].waitForExistence(timeout: 10))
    let composer = app.textViews["chat-composer"]
    XCTAssertTrue(composer.waitForExistence(timeout: 15))
    composer.tap()
    composer.typeText("A fresh native chat")
    app.buttons["Send message"].tap()
    // A reply is selectable text.
    let reply = app.textViews.matching(
      NSPredicate(format: "value == %@", "Received: A fresh native chat"))
    XCTAssertTrue(reply.firstMatch.waitForExistence(timeout: 10))
  }

  /// Where a chat works, its permissions and its reasoning are each one tap from the composer.
  @MainActor func testNewChatSettingsAreBesideTheComposer() throws {
    guard let url = ProcessInfo.processInfo.environment["ZUSE_IOS_FIXTURE_URL"] else {
      throw XCTSkip("Run scripts/test-simulator.sh to start the local RPC fixture.")
    }
    let app = XCUIApplication()
    app.launchArguments = ["--rpc-fixture", "--tab=chats"]
    app.launchEnvironment["ZUSE_IOS_FIXTURE_URL"] = url
    app.launch()
    XCTAssertTrue(app.staticTexts["Fixture conversation"].firstMatch.waitForExistence(timeout: 15))
    app.buttons["chats-more"].tap()
    app.buttons["New chat"].firstMatch.tap()

    func choose(_ choice: String, from menu: String, expecting label: String) {
      let button = app.buttons[menu].firstMatch
      XCTAssertTrue(button.waitForExistence(timeout: 10))
      let ready = expectation(for: NSPredicate(format: "enabled == true"), evaluatedWith: button)
      wait(for: [ready], timeout: 10)
      button.tap()
      let row = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", choice)).firstMatch
      XCTAssertTrue(row.waitForExistence(timeout: 5))
      capture(app, menu)
      row.tap()
      let changed = expectation(
        for: NSPredicate(format: "label == %@", label), evaluatedWith: button)
      wait(for: [changed], timeout: 5)
    }
    choose("New worktree", from: "new-chat-source", expecting: "Work in: New worktree")
    choose(
      "Ask for approval", from: "permissions-picker", expecting: "Permissions: Ask for approval")
    choose("Full access", from: "permissions-picker", expecting: "Permissions: Full access")
    let reasoning = app.buttons["reasoning-picker"].firstMatch
    reasoning.tap()
    let slider = app.sliders["reasoning-slider"].firstMatch
    XCTAssertTrue(slider.waitForExistence(timeout: 5))
    slide(slider, to: 0.02)
    capture(app, "reasoning-picker")
    app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.2)).tap()
    let lowered = expectation(
      for: NSPredicate(format: "label == %@", "Reasoning: Low"), evaluatedWith: reasoning)
    wait(for: [lowered], timeout: 5)
    choose("Local", from: "new-chat-source", expecting: "Work in: Local")
    capture(app, "new-chat")
  }
  /// The composer only shows its settings while it is open, so the slider must not close it.
  @MainActor func testReasoningSliderStaysUpWhileWriting() throws {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--conversation-preview", "--focus-composer"]
    app.launch()
    let reasoning = app.buttons["reasoning-picker"].firstMatch
    XCTAssertTrue(reasoning.waitForExistence(timeout: 15))
    reasoning.tap()
    let slider = app.sliders["reasoning-slider"].firstMatch
    XCTAssertTrue(slider.waitForExistence(timeout: 5))
    slide(slider, to: 0.98)
    capture(app, "writing")
    XCTAssertTrue(slider.exists)
    app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.2)).tap()
    let raised = expectation(
      for: NSPredicate(format: "label == %@", "Reasoning: Max"), evaluatedWith: reasoning)
    wait(for: [raised], timeout: 5)
  }
  /// The model sheet takes the keyboard away, which used to close the composer and the sheet with it.
  @MainActor func testChoosingAModelWhileWritingKeepsTheComposerOpen() throws {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--conversation-preview", "--focus-composer"]
    app.launch()
    let picker = app.buttons["model-picker"].firstMatch
    XCTAssertTrue(app.buttons["reasoning-picker"].firstMatch.waitForExistence(timeout: 15))
    let composer = app.textViews["chat-composer"]
    composer.typeText("Half a thought")
    picker.tap()
    let mini = app.buttons["model-sample-fast"].firstMatch
    XCTAssertTrue(mini.waitForExistence(timeout: 5))
    // It closed by itself once the keyboard was down.
    XCTAssertFalse(mini.waitForNonExistence(timeout: 3))
    capture(app, "model-sheet-while-writing")
    let work = app.buttons["Work"].firstMatch
    work.tap()
    let picked = expectation(for: NSPredicate(format: "selected == true"), evaluatedWith: work)
    wait(for: [picked], timeout: 5)
    mini.tap()
    capture(app, "model-sheet-picked")
    app.navigationBars["Model"].buttons.firstMatch.tap()
    XCTAssertTrue(mini.waitForNonExistence(timeout: 5))
    XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
    XCTAssertTrue(app.descendants(matching: .any)["composer-expanded"].firstMatch.exists)
    XCTAssertEqual(picker.label, "Current model: GPT-6.1 mini, account Work")
    composer.typeText(" more")
    XCTAssertEqual(composer.value as? String, "Half a thought more")
    capture(app, "writing-goes-on")
  }
  @MainActor func testSwipingAModelFavoritesIt() throws {
    let app = XCUIApplication()
    app.launchArguments = [
      "--native-preview", "--conversation-preview", "--model-sheet-preview",
    ]
    app.launch()
    let mini = app.buttons["model-sample-fast"].firstMatch
    XCTAssertTrue(mini.waitForExistence(timeout: 15))
    let starred = app.staticTexts["Favorites"].exists
    if starred {
      // Left by an earlier run.
      mini.swipeLeft()
      app.buttons["Remove favorite"].firstMatch.tap()
    }
    mini.swipeRight()
    let favorite = app.buttons["Favorite"].firstMatch
    if favorite.waitForExistence(timeout: 2) {
      capture(app, "swipe")
      favorite.tap()
    }
    XCTAssertTrue(app.staticTexts["Favorites"].waitForExistence(timeout: 5))
    capture(app, "favorites")
    mini.swipeLeft()
    let remove = app.buttons["Remove favorite"].firstMatch
    if remove.waitForExistence(timeout: 2) { remove.tap() }
    XCTAssertTrue(app.staticTexts["Favorites"].waitForNonExistence(timeout: 5))
  }
  /// Drags along the track under the slider's title.
  @MainActor private func slide(_ slider: XCUIElement, to place: CGFloat) {
    slider.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.7)).press(
      forDuration: 0.05,
      thenDragTo: slider.coordinate(withNormalizedOffset: CGVector(dx: place, dy: 0.7)))
  }
  @MainActor private func capture(_ app: XCUIApplication, _ name: String) {
    let attachment = XCTAttachment(screenshot: app.screenshot())
    attachment.name = name
    attachment.lifetime = .keepAlways
    add(attachment)
  }
}
