import XCTest

/// Answering chats from the Lead's cards, on sample data.
final class LeadTests: XCTestCase {
  override func setUp() { continueAfterFailure = false }

  @MainActor private func launch(_ look: String, _ tab: String, _ more: [String] = [])
    -> XCUIApplication
  {
    let app = XCUIApplication()
    app.launchArguments =
      [
        "--native-preview", "--home-preview", "--lead-preview", "--store-preview", "--tab=\(tab)",
        "-native.appearance", look,
      ] + more
    app.launch()
    return app
  }
  @MainActor private func capture(_ name: String) {
    let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
    attachment.name = name
    attachment.lifetime = .keepAlways
    add(attachment)
  }

  @MainActor func testChatsAreAnsweredFromTheCards() throws {
    for look in ["dark", "light"] {
      let app = launch(look, "chats")
      let row = app.buttons["lead-row"]
      XCTAssertTrue(row.waitForExistence(timeout: 20))
      XCTAssertEqual(row.label, "Lead, 3 chats need you")
      capture("lead-1-row-\(look)")
      row.tap()
      let send = app.buttons["lead-send"]
      XCTAssertTrue(send.waitForExistence(timeout: 10))
      XCTAssertTrue(app.staticTexts["1 of 3"].exists)
      sleep(1)
      capture("lead-2-card-\(look)")
      app.buttons["Next chat"].tap()
      let quiet = app.buttons["Open Quiet"]
      XCTAssertTrue(quiet.waitForExistence(timeout: 10))
      sleep(1)
      capture("lead-3-pictures-\(look)")
      quiet.swipeLeft()
      XCTAssertTrue(app.buttons["Open Bold"].waitForExistence(timeout: 5))
      sleep(1)
      capture("lead-4-swiped-\(look)")
      app.buttons["Edit this reply"].tap()
      let reply =
        app.textViews["lead-reply"].exists
        ? app.textViews["lead-reply"] : app.textFields["lead-reply"]
      XCTAssertTrue(reply.waitForExistence(timeout: 5))
      XCTAssertEqual(reply.value as? String, "Go with Bold")
      reply.typeText(", but bigger")
      sleep(1)
      // The message box gives its place to the keyboard.
      XCTAssertFalse(app.textViews["chat-composer"].exists)
      capture("lead-5-writing-\(look)")
      send.tap()
      XCTAssertTrue(app.staticTexts["1 of 2"].waitForExistence(timeout: 5))
      XCTAssertTrue(app.textViews["chat-composer"].waitForExistence(timeout: 5))
      app.buttons["Skip"].tap()
      sleep(1)
      app.buttons["lead-mode"].tap()
      XCTAssertTrue(
        app.buttons.matching(NSPredicate(format: "label CONTAINS 'Auto'")).firstMatch
          .waitForExistence(timeout: 5))
      sleep(1)
      capture("lead-6-modes-\(look)")
      app.terminate()
    }
  }

  /// The message box lies over the end of a chat, and Lead's cards make it far taller.
  @MainActor func testAnApprovalStaysAboveTheMessageBox() throws {
    let lead = launch("dark", "chats", ["--approval-preview"])
    XCTAssertTrue(lead.buttons["lead-row"].waitForExistence(timeout: 20))
    lead.buttons["lead-row"].tap()
    XCTAssertTrue(lead.buttons["lead-send"].waitForExistence(timeout: 10))
    XCTAssertTrue(lead.buttons["Allow once"].waitForExistence(timeout: 5))
    sleep(1)
    capture("approval-lead")
    XCTAssertTrue(lead.buttons["Allow once"].isHittable)
    lead.terminate()

    let chat = XCUIApplication()
    chat.launchArguments = ["--native-preview", "--conversation-preview", "--approval-preview"]
    chat.launch()
    XCTAssertTrue(chat.buttons["Allow once"].waitForExistence(timeout: 20))
    sleep(1)
    capture("approval-chat")
    XCTAssertTrue(chat.buttons["Allow once"].isHittable)
  }

  @MainActor func testTheLeadIsTurnedOnUnderExperimental() throws {
    let app = launch("dark", "more")
    let row = app.descendants(matching: .any)["more-experimental"].firstMatch
    XCTAssertTrue(app.staticTexts["More"].firstMatch.waitForExistence(timeout: 20))
    for _ in 0..<4 where !row.isHittable { app.swipeUp() }
    row.tap()
    let lead = app.switches["lead-switch"]
    XCTAssertTrue(lead.waitForExistence(timeout: 10))
    XCTAssertEqual(lead.value as? String, "1")
    // A switch in a list only answers at its end.
    let knob = lead.coordinate(withNormalizedOffset: CGVector(dx: 0.93, dy: 0.5))
    knob.tap()
    let off = expectation(for: NSPredicate(format: "value == '0'"), evaluatedWith: lead)
    wait(for: [off], timeout: 5)
    capture("lead-7-experimental")
    knob.tap()
    let start = app.buttons["lead-start"]
    XCTAssertTrue(start.waitForExistence(timeout: 10))
    sleep(1)
    capture("lead-8-start")
    start.tap()
    XCTAssertTrue(app.buttons["lead-send"].waitForExistence(timeout: 10))
    capture("lead-9-started")
  }
}
