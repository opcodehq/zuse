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

  @MainActor func testComposerPastesTextAndImagesAsAttachments() throws {
    let app = try connectedComposerApp()
    let input = app.textViews["chat-composer"]
    let afterDraft = input.coordinate(withNormalizedOffset: CGVector(dx: 0.75, dy: 0.5))
    func paste() {
      afterDraft.press(forDuration: 1.2)
      let item = app.menuItems["Paste"]
      if item.waitForExistence(timeout: 3) {
        item.tap()
      } else {
        let button = app.buttons["Paste"]
        XCTAssertTrue(button.waitForExistence(timeout: 3))
        button.tap()
      }
    }
    UIPasteboard.general.string = "Keep this pasted draft"
    input.tap()
    paste()
    XCTAssertEqual(input.value as? String, "Keep this pasted draft")
    let image = UIGraphicsImageRenderer(size: CGSize(width: 2, height: 2)).image { context in
      UIColor.red.setFill()
      context.fill(CGRect(x: 0, y: 0, width: 2, height: 2))
    }
    UIPasteboard.general.image = image
    paste()
    XCTAssertTrue(app.buttons["Remove"].firstMatch.waitForExistence(timeout: 20))
    XCTAssertEqual(input.value as? String, "Keep this pasted draft")
    app.buttons["Remove"].firstMatch.tap()
    afterDraft.tap()
    input.typeText(
      String(repeating: XCUIKeyboardKey.delete.rawValue, count: "Keep this pasted draft".count))
    UIPasteboard.general.items = [
      [
        UTType.png.identifier: image.pngData()!,
        UTType.utf8PlainText.identifier: "Image alternate text",
      ],
      [UTType.utf8PlainText.identifier: "Caption with image"],
    ]
    paste()
    XCTAssertTrue(app.buttons["Remove"].firstMatch.waitForExistence(timeout: 20))
    XCTAssertEqual(input.value as? String, "Caption with image")
    app.buttons["Remove"].firstMatch.tap()
    UIPasteboard.general.items = []
  }

  @MainActor func testPhotoLibraryPresentsFromAttachmentMenu() throws {
    let app = try connectedComposerApp()
    app.buttons["Add attachment"].tap()
    app.buttons["Photo library"].tap()
    let cancel = app.buttons["Cancel"]
    XCTAssertTrue(cancel.waitForExistence(timeout: 10))
    cancel.tap()
    XCTAssertTrue(app.textViews["chat-composer"].waitForExistence(timeout: 5))
    app.buttons["Add attachment"].tap()
    app.buttons["Photo library"].tap()
    XCTAssertTrue(cancel.waitForExistence(timeout: 10))
    cancel.tap()
  }

  @MainActor func testSampleModelPickerChangesOnlyPreviewSelection() throws {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--conversation-preview", "--model-picker-preview"]
    app.launch()
    let picker = app.buttons["Current model: sample-balanced"]
    XCTAssertTrue(picker.waitForExistence(timeout: 15))
    XCTAssertTrue(picker.isEnabled)
    picker.tap()
    let effort = app.sliders["Reasoning effort"]
    XCTAssertTrue(effort.waitForExistence(timeout: 5))
    effort.adjust(toNormalizedSliderPosition: 1)
    XCTAssertEqual(effort.value as? String, "Max")
    app.buttons["model-model-menu"].coordinate(withNormalizedOffset: CGVector(dx: 0.85, dy: 0.5))
      .tap()
    XCTAssertTrue(app.buttons["selection-choice-sample-fast"].waitForExistence(timeout: 5))
    XCTAssertTrue(app.buttons["selection-choice-sample-reasoning"].exists)
    XCTAssertTrue(app.buttons["selection-choice-sample-code"].exists)
    let capture = XCTAttachment(screenshot: app.screenshot())
    capture.name = "Sample model picker"
    capture.lifetime = .keepAlways
    add(capture)
    app.buttons["selection-choice-sample-reasoning"].tap()
    app.buttons["model-provider-menu"].coordinate(withNormalizedOffset: CGVector(dx: 0.85, dy: 0.5))
      .tap()
    app.buttons["selection-choice-sample-anthropic"].tap()
    app.buttons["model-model-menu"].coordinate(withNormalizedOffset: CGVector(dx: 0.85, dy: 0.5))
      .tap()
    let sonnet = app.buttons["selection-choice-sample-sonnet"]
    XCTAssertTrue(sonnet.waitForExistence(timeout: 5))
    sonnet.tap()
    app.buttons["Close"].tap()
    XCTAssertTrue(app.buttons["Current model: sample-sonnet"].waitForExistence(timeout: 5))
    XCTAssertTrue(app.buttons["tool-group-turn-2:t0:activity"].exists)
    XCTAssertFalse(app.buttons["Send message"].isEnabled)
  }

  @MainActor func testConversationPreviewExpandsToolCalls() throws {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--conversation-preview"]
    app.launch()
    let transcript = app.scrollViews["chat-transcript"]
    XCTAssertTrue(transcript.waitForExistence(timeout: 15))
    // The latest turn folds its work behind one line saying what it did; how long it took
    // closes the turn beside the reply's actions.
    let heading = app.buttons["tool-group-turn-2:t0:activity"]
    XCTAssertTrue(heading.waitForExistence(timeout: 10))
    XCTAssertTrue(heading.label.hasPrefix("Ran 2 commands · searched once"))
    XCTAssertTrue(
      app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "Worked for 21s"))
        .firstMatch.exists)
    XCTAssertFalse(app.buttons["activity-reply-2:x2"].exists)
    heading.tap()
    let run = app.buttons["activity-reply-2:x2"]
    XCTAssertTrue(run.waitForExistence(timeout: 5))
    XCTAssertLessThanOrEqual(run.frame.height, 36)
    run.tap()
    XCTAssertTrue(
      app.descendants(matching: .any).matching(
        NSPredicate(
          format: "label CONTAINS %@ OR value CONTAINS %@", "Executed 214 tests",
          "Executed 214 tests")
      ).firstMatch.waitForExistence(timeout: 5))
    let screenshot = XCTAttachment(screenshot: app.screenshot())
    screenshot.name = "Expanded tool call and composer"
    screenshot.lifetime = .keepAlways
    add(screenshot)
    XCTAssertTrue(app.textViews["chat-composer"].exists)
    XCTAssertFalse(app.buttons["Send message"].isEnabled)
  }

  @MainActor func testComposerCollapsesAndNewChatHasDestinationInside() throws {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--conversation-preview"]
    app.launch()
    let collapsed = app.otherElements["composer-collapsed"]
    XCTAssertTrue(collapsed.waitForExistence(timeout: 15))
    XCTAssertLessThanOrEqual(collapsed.frame.height, 58)
    let collapsedHeight = collapsed.frame.height
    let input = app.textViews["chat-composer"]
    XCTAssertLessThan(app.staticTexts["Offline preview"].frame.maxY, input.frame.minY)
    let screenshot = XCTAttachment(screenshot: app.screenshot())
    screenshot.name = "Compact conversation"
    screenshot.lifetime = .keepAlways
    add(screenshot)
    input.tap()
    input.typeText("Review the changes")
    let expanded = app.otherElements["composer-expanded"]
    XCTAssertTrue(expanded.waitForExistence(timeout: 5))
    XCTAssertGreaterThan(expanded.frame.height, collapsedHeight)
    let draft = XCTAttachment(screenshot: app.screenshot())
    draft.name = "Expanded composer"
    draft.lifetime = .keepAlways
    add(draft)

    app.terminate()
    app.launchArguments = ["--native-preview", "--home-preview", "--tab=chats"]
    app.launch()
    let newChat = app.buttons["ask-anything"]
    XCTAssertTrue(newChat.waitForExistence(timeout: 5))
    newChat.tap()
    XCTAssertTrue(app.navigationBars["New Chat"].waitForExistence(timeout: 5))
    let newPrompt = app.textFields["new-chat-prompt"]
    XCTAssertTrue(newPrompt.waitForExistence(timeout: 5))
    newPrompt.tap()
    newPrompt.typeText("Keep this draft")
    app.buttons["new-chat-destination"].tap()
    app.buttons["Cloud"].tap()
    XCTAssertTrue(app.buttons["Sign in to Zuse"].waitForExistence(timeout: 5))
    XCTAssertEqual(app.textFields["new-chat-prompt"].value as? String, "Keep this draft")
    let setup = XCTAttachment(screenshot: app.screenshot())
    setup.name = "New chat destination"
    setup.lifetime = .keepAlways
    add(setup)
  }

  @MainActor func testHomePreviewOpensConversation() throws {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--home-preview", "--tab=chats"]
    app.launch()
    let row = app.staticTexts["Polish the mobile navigation"]
    XCTAssertTrue(row.waitForExistence(timeout: 15))
    row.tap()
    XCTAssertTrue(app.scrollViews["chat-transcript"].waitForExistence(timeout: 10))
    XCTAssertFalse(app.buttons["Send message"].isEnabled)
  }

  /// iPad lists fill the window in landscape too, under a tab bar centred along the bottom, and
  /// a chat opens over the whole window with the bar out of the way.
  @MainActor func testTabletListFillsWindowAndPushesChatInLandscape() throws {
    guard UIDevice.current.userInterfaceIdiom == .pad else {
      throw XCTSkip("Checks the iPad layout.")
    }
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--home-preview", "--tab=chats"]
    app.launch()
    addTeardownBlock { @MainActor in XCUIDevice.shared.orientation = .portrait }
    XCUIDevice.shared.orientation = .landscapeLeft
    let row = app.staticTexts["Polish the mobile navigation"]
    XCTAssertTrue(row.waitForExistence(timeout: 15))
    Thread.sleep(forTimeInterval: 1)
    let window = app.windows.firstMatch.frame
    let middleTab = app.buttons["tab-prs"]
    XCTAssertTrue(middleTab.exists)
    XCTAssertGreaterThan(middleTab.frame.minY, window.midY, "Tab bar sits along the bottom")
    XCTAssertLessThan(abs(middleTab.frame.midX - window.midX), 4, "Tab bar is centred")
    XCTAssertFalse(app.staticTexts["Your work, wherever you are"].exists, "No page beside the list")
    row.tap()
    XCTAssertTrue(app.scrollViews["chat-transcript"].waitForExistence(timeout: 10))
    XCTAssertFalse(app.buttons["tab-prs"].exists, "The chat covers the tab bar")
  }

  /// Each project shows its first six chats, then "Show N more" opens the rest in place, and
  /// tapping the project's header folds it away.
  @MainActor func testChatSectionsShowMoreAndFold() throws {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--home-preview", "--tab=chats"]
    app.launch()
    func attach(_ name: String) {
      let shot = XCTAttachment(screenshot: app.screenshot())
      shot.name = name
      shot.lifetime = .keepAlways
      add(shot)
    }
    let first = app.staticTexts["Polish the mobile navigation"]
    XCTAssertTrue(first.waitForExistence(timeout: 15))
    let older = app.staticTexts["Trim the onboarding copy"]
    XCTAssertFalse(older.exists, "Only the first six chats show")
    let more = app.buttons["chats-show-more-computer|preview-project"]
    XCTAssertEqual(more.label, "Show 2 more")
    more.tap()
    XCTAssertTrue(older.waitForExistence(timeout: 5))
    XCTAssertEqual(more.label, "Show less")
    attach("Chats section expanded")
    more.tap()
    XCTAssertTrue(older.waitForNonExistence(timeout: 5))
    let header = app.buttons["chats-section-computer|preview-project"]
    header.tap()
    XCTAssertTrue(first.waitForNonExistence(timeout: 5))
    XCTAssertEqual(header.value as? String, "Collapsed")
    XCTAssertTrue(app.staticTexts["Refresh the pricing page"].exists, "Other projects stay open")
    attach("Chats section folded")
    header.tap()
    XCTAssertTrue(first.waitForExistence(timeout: 5))
    // A project's compose button opens the new chat page (in that project once connected).
    app.buttons["chats-section-new-computer|preview-website"].tap()
    XCTAssertTrue(app.buttons["new-chat-create"].waitForExistence(timeout: 5))
  }

  @MainActor func testTabsFilterChatsAndReachComputers() throws {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--home-preview", "--tab=chats"]
    app.launch()
    XCTAssertTrue(app.staticTexts["Polish the mobile navigation"].waitForExistence(timeout: 15))
    XCTAssertFalse(app.buttons["Sign in to Zuse"].exists)
    XCTAssertFalse(app.buttons["Connect a computer"].exists)
    let archivedRow = app.buttons["Try the old sidebar, archived"]
    XCTAssertFalse(archivedRow.exists)
    app.buttons["archive-filter"].tap()
    app.buttons["Archived"].firstMatch.tap()
    XCTAssertTrue(archivedRow.waitForExistence(timeout: 5))
    XCTAssertFalse(app.staticTexts["Polish the mobile navigation"].exists)
    app.buttons["Show all chats"].tap()
    XCTAssertTrue(app.staticTexts["Polish the mobile navigation"].waitForExistence(timeout: 5))
    // iPad draws its own tab bar; iPhone's is the system one.
    let tablet = UIDevice.current.userInterfaceIdiom == .pad
    app.buttons[tablet ? "tab-more" : "More"].firstMatch.tap()
    XCTAssertTrue(app.buttons["more-account"].waitForExistence(timeout: 5))
    XCTAssertTrue(app.staticTexts["Sign in"].exists)
    XCTAssertTrue(app.staticTexts["Archived chats"].exists)
    app.buttons["settings-computers"].firstMatch.tap()
    XCTAssertTrue(app.staticTexts["Connect your computer"].waitForExistence(timeout: 5))
    let computers = XCTAttachment(screenshot: app.screenshot())
    computers.name = "Computer connections"
    computers.lifetime = .keepAlways
    add(computers)
    app.buttons["Add computer"].tap()
    XCTAssertTrue(app.textFields["Invitation link"].waitForExistence(timeout: 5))
    XCTAssertTrue(app.staticTexts["Connect with SSH"].exists)
    XCTAssertFalse(app.secureTextFields["Connection token"].exists)
    XCTAssertFalse(app.staticTexts["Nearby computers"].exists)
  }

  @MainActor func testSearchFindsChatsAndZappers() throws {
    let app = XCUIApplication()
    app.launchArguments = [
      "--native-preview", "--home-preview", "--zapper-preview", "--search=authentication",
    ]
    app.launch()
    XCTAssertTrue(app.staticTexts["Review authentication changes"].waitForExistence(timeout: 15))
    XCTAssertFalse(app.staticTexts["Polish the mobile navigation"].exists)
    // iPad searches from its own full-width field; iPhone from the system one.
    let tablet = UIDevice.current.userInterfaceIdiom == .pad
    let search = tablet ? app.textFields["search-field"] : app.searchFields.firstMatch
    XCTAssertTrue(search.waitForExistence(timeout: 5))
    search.tap()
    (tablet ? app.buttons["Clear text"] : search.buttons["Clear text"]).tap()
    search.typeText("Release")
    let zapper = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Release lead'"))
    XCTAssertTrue(zapper.firstMatch.waitForExistence(timeout: 5))
  }

  @MainActor func testTranscriptScrollsWithKeyboardAndDraftRestsCompactly() throws {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--large-transcript"]
    app.launch()
    let latest = app.staticTexts["Review the changes for task 9999."]
    XCTAssertTrue(latest.waitForExistence(timeout: 20))
    let input = app.textViews["chat-composer"]
    input.tap()
    input.typeText("Keep this draft")
    XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
    let transcript = app.scrollViews["chat-transcript"]
    let before = latest.frame.minY
    transcript.swipeDown()
    XCTAssertTrue(!latest.exists || abs(latest.frame.minY - before) > 20)
    if app.keyboards.firstMatch.exists { transcript.swipeDown() }
    let resting = app.otherElements["composer-collapsed"]
    XCTAssertTrue(resting.waitForExistence(timeout: 5))
    XCTAssertLessThanOrEqual(resting.frame.height, 48)
    XCTAssertEqual(input.value as? String, "Keep this draft")
  }

  /// Self-sized rows keep the height they measured at the old width; after the column changes
  /// width they must measure again or they stack on top of each other.
  @MainActor func testTranscriptRowsStayApartWhenTheColumnChangesWidth() throws {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--conversation-preview", "--expand-activity"]
    app.launch()
    let transcript = app.scrollViews["chat-transcript"]
    XCTAssertTrue(transcript.waitForExistence(timeout: 15))
    addTeardownBlock { @MainActor in XCUIDevice.shared.orientation = .portrait }
    for orientation in [UIDeviceOrientation.landscapeLeft, .portrait] {
      XCUIDevice.shared.orientation = orientation
      Thread.sleep(forTimeInterval: 1.5)
      let frames = transcript.cells.allElementsBoundByIndex
        .map(\.frame).filter { !$0.isEmpty }.sorted { $0.minY < $1.minY }
      XCTAssertGreaterThan(frames.count, 1)
      for (upper, lower) in zip(frames, frames.dropFirst()) {
        XCTAssertLessThanOrEqual(upper.maxY, lower.minY + 1, "Rows overlap after rotating")
      }
    }
    let screenshot = XCTAttachment(screenshot: app.screenshot())
    screenshot.name = "Transcript after rotating"
    screenshot.lifetime = .keepAlways
    add(screenshot)
  }

  @MainActor func testLargeTranscriptOpensAtLatestMessageAndScrolls() throws {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--large-transcript"]
    app.launch()
    XCTAssertTrue(
      app.staticTexts["Review the changes for task 9999."].waitForExistence(timeout: 20))
    let transcript = app.scrollViews["chat-transcript"]
    XCTAssertTrue(transcript.exists)
    transcript.swipeDown()
    transcript.swipeDown()
    XCTAssertTrue(app.textViews["chat-composer"].exists)
    XCTAssertFalse(app.buttons["Send message"].isEnabled)
    let attachment = XCTAttachment(screenshot: app.screenshot())
    attachment.name = "Native transcript"
    attachment.lifetime = .keepAlways
    add(attachment)
  }
  @MainActor func testGeneratedVisualRendersNatively() throws {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--visual-preview"]
    app.launch()
    XCTAssertTrue(app.staticTexts["Project overview"].waitForExistence(timeout: 20))
    XCTAssertTrue(app.staticTexts["Completed tasks"].exists)
    XCTAssertTrue(app.staticTexts["Build checks"].exists)
    let attachment = XCTAttachment(screenshot: app.screenshot())
    attachment.name = "Native visual"
    attachment.lifetime = .keepAlways
    add(attachment)
  }
  @MainActor func testConnectedChatSendsAndShowsDiff() throws {
    guard let url = ProcessInfo.processInfo.environment["ZUSE_IOS_FIXTURE_URL"] else {
      throw XCTSkip("Run scripts/test-simulator.sh to start the local RPC fixture.")
    }
    let app = XCUIApplication()
    app.launchArguments = ["--rpc-fixture", "--tab=chats"]
    app.launchEnvironment["ZUSE_IOS_FIXTURE_URL"] = url
    app.launch()
    let chat = app.buttons["Fixture conversation"]
    if chat.waitForExistence(timeout: 10) {
      chat.tap()
    } else {
      let link = app.staticTexts["Fixture conversation"].firstMatch
      XCTAssertTrue(link.waitForExistence(timeout: 10))
      link.tap()
    }
    let composer = app.textViews["chat-composer"]
    XCTAssertTrue(composer.waitForExistence(timeout: 15))
    composer.tap()
    composer.typeText("Hello from native UI")
    app.buttons["Send message"].tap()
    XCTAssertTrue(app.staticTexts["Received: Hello from native UI"].waitForExistence(timeout: 10))
    // Changes lives in the chat's ··· sheet and is enabled once the chat is connected.
    app.buttons["chat-actions"].tap()
    let changes = app.buttons["Changes"]
    XCTAssertTrue(changes.waitForExistence(timeout: 15))
    wait(
      for: [expectation(for: NSPredicate(format: "enabled == true"), evaluatedWith: changes)],
      timeout: 15)
    changes.tap()
    XCTAssertTrue(app.staticTexts["example.swift"].waitForExistence(timeout: 10))
    XCTAssertTrue(app.staticTexts["+let value = 2"].exists)
    let diffCapture = XCTAttachment(screenshot: app.screenshot())
    diffCapture.name = "Compact diff"
    diffCapture.lifetime = .keepAlways
    add(diffCapture)
  }
  /// A fixture-backed host PDF opens beside the conversation, keeping its draft and pane identity.
  @MainActor func testFileCitationsAndAttachmentsOpenPreviewPanes() throws {
    guard let url = ProcessInfo.processInfo.environment["ZUSE_IOS_FIXTURE_URL"] else {
      throw XCTSkip("Requires the hosted RPC fixture.")
    }
    let app = XCUIApplication()
    app.launchArguments = ["--rpc-fixture", "--file-preview-fixture", "--tab=chats"]
    app.launchEnvironment["ZUSE_IOS_FIXTURE_URL"] =
      url + (url.contains("?") ? "&" : "?") + "filePreview=1"
    app.launch()
    let chat = app.buttons["Fixture conversation"]
    if chat.waitForExistence(timeout: 10) {
      chat.tap()
    } else {
      let link = app.staticTexts["Fixture conversation"].firstMatch
      XCTAssertTrue(link.waitForExistence(timeout: 10))
      link.tap()
    }
    let citation = app.buttons["file-citation-Quarterly report.pdf"]
    XCTAssertTrue(citation.waitForExistence(timeout: 15))
    XCTAssertTrue(citation.label.contains("Quarterly report.pdf"))
    XCTAssertEqual(
      app.staticTexts.matching(NSPredicate(format: "label CONTAINS ':codex-file-citation{'")).count,
      0)
    let composer = app.textViews["chat-composer"]
    composer.tap()
    composer.typeText("Keep my draft")
    // Collapse the keyboard before opening the report's pane.
    app.scrollViews["chat-transcript"].swipeDown()
    if !citation.isHittable { app.scrollViews["chat-transcript"].swipeUp() }
    citation.tap()
    let close = app.buttons["Close Quarterly report.pdf"]
    XCTAssertTrue(close.waitForExistence(timeout: 10))
    XCTAssertTrue(
      app.buttons["Share file"].waitForExistence(timeout: 15), "The host PDF finished loading")
    XCTAssertFalse(app.sheets.firstMatch.exists)
    let dots = app.descendants(matching: .any)["pane-dots"].firstMatch
    func expectPage(_ label: String) {
      let ready = XCTNSPredicateExpectation(
        predicate: NSPredicate(format: "label ENDSWITH %@", label), object: dots)
      XCTAssertEqual(XCTWaiter.wait(for: [ready], timeout: 8), .completed)
    }
    func returnToChat() {
      app.buttons["pane-dots"].tap()
      let main = app.buttons["pane-card-main"]
      XCTAssertTrue(main.waitForExistence(timeout: 5))
      main.tap()
      XCTAssertTrue(citation.waitForExistence(timeout: 5))
    }
    expectPage("Page 2 of 3")
    let capture = XCTAttachment(screenshot: app.screenshot())
    capture.name = "Connected host PDF in chat pane"
    capture.lifetime = .keepAlways
    add(capture)
    returnToChat()
    XCTAssertEqual(composer.value as? String, "Keep my draft")
    citation.tap()
    XCTAssertTrue(close.waitForExistence(timeout: 5))
    expectPage("Page 2 of 3")
    close.tap()
    expectPage("Page 1 of 2")
    XCTAssertEqual(composer.value as? String, "Keep my draft")
    for name in ["notes.txt", "pixel.png"] {
      app.buttons["file-citation-\(name)"].tap()
      XCTAssertTrue(app.buttons["Share file"].waitForExistence(timeout: 10))
      if name == "notes.txt" {
        XCTAssertTrue(app.staticTexts["Preview notes from the connected computer."].exists)
      } else {
        XCTAssertTrue(app.images["file-preview-image"].exists)
      }
      XCTAssertFalse(app.sheets.firstMatch.exists)
      app.buttons["Close \(name)"].tap()
      expectPage("Page 1 of 2")
    }
    let attachment = app.buttons["Attached report"]
    if !attachment.isHittable { app.scrollViews["chat-transcript"].swipeDown() }
    XCTAssertTrue(attachment.waitForExistence(timeout: 5))
    attachment.tap()
    XCTAssertTrue(app.buttons["Close Attached report"].waitForExistence(timeout: 5))
    XCTAssertTrue(app.buttons["Share file"].waitForExistence(timeout: 10))
    XCTAssertFalse(app.sheets.firstMatch.exists)
    expectPage("Page 2 of 3")
    app.buttons["Close Attached report"].tap()
    expectPage("Page 1 of 2")
  }

  @MainActor func testDiagramRendersOffline() throws {
    let app = XCUIApplication()
    app.launchArguments = ["--native-preview", "--diagram-preview"]
    app.launch()
    XCTAssertTrue(app.webViews.firstMatch.waitForExistence(timeout: 15))
    XCTAssertTrue(app.webViews.staticTexts["Complete"].waitForExistence(timeout: 15))
    XCTAssertTrue(app.buttons["Expand diagram"].exists)
    let attachment = XCTAttachment(screenshot: app.screenshot())
    attachment.name = "Offline diagram"
    attachment.lifetime = .keepAlways
    add(attachment)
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
    app.buttons["New chat"].tap()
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
    XCTAssertTrue(app.staticTexts["Received: A fresh native chat"].waitForExistence(timeout: 10))
  }
}
