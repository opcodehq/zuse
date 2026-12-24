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

/// Scratch only: the app used by hand against the address and account handed over in the
/// environment. Pictures and results go to a folder; the log says nothing of what is on screen.
final class PhoneWalk: XCTestCase {
  private var count = 0
  private var began = Date()
  private var environment: [String: String] { ProcessInfo.processInfo.environment }
  private var folder: URL { URL(fileURLWithPath: environment["SCREENS"] ?? "/tmp") }
  @MainActor private lazy var app = XCUIApplication()

  @MainActor private func start() throws {
    guard let account = environment["ACCOUNT"], let api = environment["API"] else {
      throw XCTSkip("Only the scratch workflow runs this.")
    }
    continueAfterFailure = true
    count =
      (try FileManager.default.contentsOfDirectory(atPath: folder.path))
      .filter { $0.hasSuffix(".png") }.count
    app.launchEnvironment = ["ZUSE_SCRATCH_ACCOUNT": account, "ZUSE_SCRATCH_API": api]
    app.launchArguments = ["--tab=chats"]
    app.launch()
  }
  @MainActor private func shot(_ name: String) {
    count += 1
    let file = folder.appendingPathComponent(String(format: "%02d-%@.png", count, name))
    try? XCUIScreen.main.screenshot().pngRepresentation.write(to: file)
  }
  private func result(_ what: String, _ good: Bool) {
    let line = "RESULT \(what): \(good ? "yes" : "NO") at \(Int(Date().timeIntervalSince(began)))s\n"
    let file = folder.appendingPathComponent("results.txt")
    let before = (try? String(contentsOf: file, encoding: .utf8)) ?? ""
    try? (before + line).write(to: file, atomically: true, encoding: .utf8)
  }
  private func pause(_ seconds: Double) { Thread.sleep(forTimeInterval: seconds) }
  @MainActor private func text(_ words: String) -> XCUIElement {
    app.descendants(matching: .any).matching(
      NSPredicate(format: "label CONTAINS[c] %@ OR value CONTAINS[c] %@", words, words)
    ).firstMatch
  }
  @MainActor @discardableResult private func tap(_ element: XCUIElement, _ name: String) -> Bool {
    guard element.waitForExistence(timeout: 12), element.isHittable else {
      result("could tap " + name, false)
      shot("not-found")
      return false
    }
    element.tap()
    pause(1)
    return true
  }
  @MainActor private func consent() {
    let allow = app.buttons["ai-consent-allow"]
    if allow.waitForExistence(timeout: 2) {
      shot("consent")
      allow.tap()
      pause(1)
    }
  }
  @MainActor private func write(_ text: String, _ name: String) {
    let composer = app.textViews["chat-composer"].firstMatch
    guard tap(composer, "the composer") else { return }
    composer.typeText(text)
    shot(name + "-typed")
    tap(app.buttons["Send message"].firstMatch, "send")
    shot(name + "-just-sent")
    consent()
  }
  /// Waits for a word nobody typed.
  @MainActor private func reply(_ word: String, _ name: String, _ seconds: Double) {
    let end = Date().addingTimeInterval(seconds)
    var pictures = 0
    while Date() < end {
      if self.text(word).exists {
        shot(name + "-replied")
        return result(name + " is answered", true)
      }
      if pictures < 4, Date() > end.addingTimeInterval(-seconds + 6 + Double(pictures) * 25) {
        pictures += 1
        shot(name + "-waiting")
      }
      pause(1.5)
    }
    shot(name + "-no-reply-yet")
    result(name + " is answered in this part", false)
  }
  @MainActor private func settled(_ seconds: Double = 50) {
    let stop = app.buttons["Stop response"]
    let end = Date().addingTimeInterval(seconds)
    while stop.exists, Date() < end { pause(1.5) }
  }
  @MainActor private func row(_ title: String) -> XCUIElement {
    app.collectionViews.buttons.matching(NSPredicate(format: "label CONTAINS %@", title)).firstMatch
  }
  @MainActor private func chat(_ title: String, _ name: String) {
    let found = row(title)
    let label = app.staticTexts[title].firstMatch
    tap(found.waitForExistence(timeout: 25) ? found : label, "the chat")
    pause(4)
    shot(name)
  }
  /// The chat this run made, by the title the server gives it now.
  @MainActor private func mine() throws {
    try start()
    chat(environment["CHAT"] ?? "zz phone", "chat")
  }

  // MARK: Against the stand-in: one chat for each state

  @MainActor func testStandin() throws {
    try start()
    _ = row("Never ran").waitForExistence(timeout: 30)
    shot("home")
    chat("Fix the login redirect", "chat")
    write("Please also check the sign-up page.", "asleep")
    pause(6)
    shot("asleep-after-6s")
    try start()
    chat("Never ran", "never-ran")
    app.swipeUp()
    shot("never-ran-end")
    tap(app.buttons["Dismiss"].firstMatch, "Dismiss")
    pause(3)
    shot("never-ran-dismissed")
    tap(app.buttons["Retry"].firstMatch, "Retry")
    pause(3)
    shot("never-ran-retried")
    try start()
    chat("Needs credits", "credits")
    result("nothing thinks under it", !app.staticTexts["Thinking…"].exists)
    try start()
    chat("Audit the sitemap", "intern-headers")
    result("no header is shown", !self.text("[Message from").exists)
    try start()
    chat("Waiting messages", "queue")
    tap(app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Queued: '")).firstMatch, "a queued message")
    shot("queue-row-tapped")
    try start()
    chat("Model not offered", "kept")
    tap(app.textViews["chat-composer"].firstMatch, "the composer")
    tap(app.buttons["model-picker"].firstMatch, "the model button")
    shot("kept-picker")
    tap(app.buttons["model-claude-haiku-5"].firstMatch, "the other model")
    if app.buttons["Close"].exists { app.buttons["Close"].firstMatch.tap() }
    write("Use the smaller model for this one.", "kept")
    pause(5)
    shot("kept-note")
    try start()
    chat("Cloud out of order", "outage")
    write("Does this get through?", "outage")
    pause(12)
    shot("outage-after-12s")
  }
  @MainActor func testStandinDeleted() throws {
    try start()
    chat("Computer deleted", "deleted-before")
    // The workflow takes the computer away 20 seconds after this file appears.
    try Data().write(to: folder.appendingPathComponent("take-away"))
    let gone = app.descendants(matching: .any)["chat-gone"].firstMatch
    result("the open chat says it is gone", gone.waitForExistence(timeout: 60))
    shot("deleted-while-open")
    write("Are you still there?", "deleted")
    pause(5)
    shot("deleted-after-5s")
  }

  // MARK: Staging

  @MainActor func testStaging01New() throws {
    try start()
    let ask = app.buttons["ask-anything"].firstMatch
    result("the chat list opens", ask.waitForExistence(timeout: 40))
    pause(5)
    shot("home")
    tap(ask, "new chat")
    let prompt = app.textFields["new-chat-prompt"].firstMatch
    _ = prompt.waitForExistence(timeout: 10)
    pause(4)
    shot("new-chat")
    let place = app.buttons["new-chat-destination"].firstMatch
    if place.exists, !place.label.contains("Cloud") {
      place.tap()
      tap(app.buttons["Cloud"].firstMatch, "Cloud")
    }
    let repository = app.buttons["new-chat-repository"].firstMatch
    if repository.exists, !repository.label.contains("zuse") {
      repository.tap()
      shot("new-chat-repositories")
      tap(app.buttons.matching(NSPredicate(format: "label CONTAINS 'zuse'")).firstMatch, "the project")
    }
    guard tap(prompt, "the message") else { return }
    prompt.typeText("zz phone two. Reply with only the word zebra spelled backwards.")
    shot("first-message-typed")
    let create = app.buttons["new-chat-create"].firstMatch
    result("the chat can be started", create.isEnabled)
    tap(create, "start")
    shot("first-message-just-sent")
    consent()
    pause(3)
    shot("first-message-3s")
    reply("arbez", "first message", 80)
  }
  @MainActor func testStaging02First() throws {
    try mine()
    reply("arbez", "first message, later part", 130)
  }
  @MainActor func testStaging03Second() throws {
    try mine()
    settled()
    write("Reply with only the word tiger spelled backwards.", "second-message")
    reply("regit", "second message", 90)
  }
  @MainActor func testStaging04WhileRunning() throws {
    try mine()
    settled()
    write(
      "Run this in the shell and wait for it: sleep 60; echo done. Then reply with only the word camel spelled backwards.",
      "long-turn")
    result("shows that it works", app.buttons["Stop response"].waitForExistence(timeout: 30))
    write("Then reply with only the word otter spelled backwards.", "follow-up")
    let queued = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Queued: Then reply'"))
    result("the follow-up waits in the queue", queued.firstMatch.waitForExistence(timeout: 15))
    write("This one is taken back.", "to-take-back")
    let back = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Queued: This one'"))
      .firstMatch
    if back.waitForExistence(timeout: 15) {
      shot("two-queued")
      tap(back, "the queued message")
      pause(2)
      shot("taken-back")
      let composer = app.textViews["chat-composer"].firstMatch
      result(
        "the text is back in the composer", (composer.value as? String)?.contains("taken back") == true)
      result("it left the queue", !back.exists)
      composer.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 30))
    } else {
      result("a second message waits in the queue", false)
    }
    reply("lemac", "long turn", 60)
  }
  @MainActor func testStaging05FollowUp() throws {
    try mine()
    reply("retto", "the queued follow-up", 110)
  }
  @MainActor func testStaging06Model() throws {
    try mine()
    settled()
    tap(app.textViews["chat-composer"].firstMatch, "the composer")
    let button = app.buttons["model-picker"].firstMatch
    shot("model-before")
    guard tap(button, "the model button") else { return }
    shot("model-picker")
    let rows = app.buttons.matching(
      NSPredicate(format: "identifier BEGINSWITH 'model-' AND identifier != 'model-picker'"))
    for index in 0..<min(rows.count, 12) {
      let other = rows.element(boundBy: index)
      if other.isHittable, !other.isSelected {
        other.tap()
        break
      }
    }
    pause(1)
    shot("model-picked")
    if app.buttons["Close"].firstMatch.exists { app.buttons["Close"].firstMatch.tap() }
    write("Reply with only the word panda spelled backwards.", "new-model")
    reply("adnap", "message on the other model", 80)
  }
  @MainActor private func question(_ about: String, _ options: String) -> Bool {
    settled()
    write(
      "Use your question tool to ask me which \(about) I like, with the options \(options). After my answer reply with only that \(about) spelled backwards, in lower case.",
      "ask-" + about)
    let card = app.buttons["Answer agent questions"].firstMatch
    let shows = card.waitForExistence(timeout: 70)
    result("the question about a \(about) shows", shows)
    shot("question-" + about)
    return shows && tap(card, "the question")
  }
  @MainActor func testStaging07Question() throws {
    try mine()
    guard question("colour", "Red, Green and Blue") else { return }
    tap(app.buttons["Green"].firstMatch, "an option")
    shot("question-tapped")
    tap(app.buttons["Send answers"].firstMatch, "send answers")
    shot("question-submitted")
    reply("neerg", "the tapped answer", 50)
  }
  @MainActor func testStaging08TypedAnswer() throws {
    try mine()
    guard question("animal", "Cat and Dog") else { return }
    let other = app.descendants(matching: .any).matching(
      NSPredicate(format: "placeholderValue == 'Other answer'")
    ).firstMatch
    if tap(other, "the other answer") { other.typeText("horse") }
    shot("question-typed")
    tap(app.buttons["Send answers"].firstMatch, "send answers")
    reply("esroh", "the typed answer", 50)
  }
  @MainActor func testStaging09Reopen() throws {
    app.terminate()
    try mine()
    result("the chat still has its last reply", self.text("esroh").exists || self.text("neerg").exists)
  }
  @MainActor func testStaging10Sleep() throws {
    try start()
    let title = environment["CHAT"] ?? "zz phone"
    let mine = row(title)
    guard mine.waitForExistence(timeout: 30) else { return result("the chat is in the list", false) }
    mine.press(forDuration: 1.2)
    shot("chat-menu")
    tap(app.buttons["Pause"].firstMatch, "Pause")
    shot("pause-confirm")
    tap(app.buttons["Pause"].firstMatch, "Pause, again")
    pause(40)
    shot("paused")
    chat(title, "asleep-chat")
    write("Reply with only the word lemon spelled backwards.", "to-sleeping")
    reply("nomel", "message to a sleeping computer", 45)
  }
  @MainActor func testStaging11Woken() throws {
    try mine()
    reply("nomel", "message to a sleeping computer, later part", 130)
  }
  @MainActor func testStaging12Intern() throws {
    try mine()
    settled()
    app.navigationBars.buttons.firstMatch.tap()
    tap(app.tabBars.buttons["Interns"].firstMatch, "Interns")
    pause(4)
    shot("interns")
    let new = app.buttons["new-intern"].firstMatch
    guard new.waitForExistence(timeout: 5) else {
      return result("an Intern can be made here", false)
    }
    new.tap()
    let name = app.descendants(matching: .any)["new-intern-name"].firstMatch
    if tap(name, "the name") { name.typeText("zz phone intern two") }
    shot("new-intern-filled")
    tap(app.buttons["create-intern"].firstMatch, "create")
    pause(25)
    shot("intern-created")
    let made = self.text("zz phone intern two")
    if made.exists, made.isHittable { made.tap() }
    let card = app.buttons["Answer agent questions"].firstMatch
    result("the Intern asks its first question", card.waitForExistence(timeout: 60))
    shot("intern-chat")
  }
  @MainActor func testStaging13SignOut() throws {
    try start()
    tap(app.tabBars.buttons["More"].firstMatch, "More")
    tap(app.descendants(matching: .any)["more-account"].firstMatch, "the account")
    app.swipeUp()
    shot("account")
    tap(app.buttons["Sign out"].firstMatch, "Sign out")
    let sure = app.sheets.buttons["Sign out"].firstMatch
    tap(sure.exists ? sure : app.buttons["Sign out"].firstMatch, "Sign out, again")
    pause(3)
    shot("signed-out")
  }
}
