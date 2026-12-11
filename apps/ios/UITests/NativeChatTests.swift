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
}
