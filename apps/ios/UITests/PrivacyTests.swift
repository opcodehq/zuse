import XCTest

/// Deleting the account, and the question before anything goes to an AI service.
final class PrivacyTests: XCTestCase {
  override func setUp() {
    continueAfterFailure = false
  }

  private func capture(_ app: XCUIApplication, _ name: String) {
    let attachment = XCTAttachment(screenshot: app.screenshot())
    attachment.name = name
    attachment.lifetime = .keepAlways
    add(attachment)
  }

  @MainActor func testDeletingTheAccountSignsOut() throws {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--cloud-preview", "--more=account"]
    app.launch()
    let row = app.buttons["account-delete"].firstMatch
    XCTAssertTrue(row.waitForExistence(timeout: 15))
    row.tap()
    let delete = app.buttons["delete-account-confirm"].firstMatch
    XCTAssertTrue(delete.waitForExistence(timeout: 8))
    capture(app, "delete-account")
    delete.tap()
    let confirm = app.alerts.firstMatch
    XCTAssertTrue(confirm.waitForExistence(timeout: 8))
    confirm.buttons["Delete account"].firstMatch.tap()
    let done = app.alerts["Your account is being deleted"].firstMatch
    XCTAssertTrue(done.waitForExistence(timeout: 10))
    done.buttons["OK"].firstMatch.tap()
    XCTAssertTrue(app.staticTexts["Sign in to Zuse"].firstMatch.waitForExistence(timeout: 8))
    XCTAssertFalse(row.exists)
  }

  @MainActor func testSendingAsksBeforeSharingWithAI() throws {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--ai-consent-preview"]
    app.launch()
    let allow = app.buttons["ai-consent-allow"].firstMatch
    XCTAssertTrue(allow.waitForExistence(timeout: 15))
    capture(app, "ai-consent")
    app.buttons["ai-consent-decline"].firstMatch.tap()
    XCTAssertTrue(
      XCTWaiter.wait(
        for: [
          XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "exists == false"), object: allow)
        ], timeout: 8) == .completed)
  }
}
