"""Adds, on the runner only, a second chat to the test computer and the test that switches between two."""
import re

p = "apps/ios/scripts/rpc-fixture.ts"
s = open(p).read()


def swap(old, new):
    global s
    assert s.count(old) == 1, (s.count(old), old)
    s = s.replace(old, new)


swap("// A real, single-page PDF", """const secondSession: FixtureSession = {
	...fixtureSession,
	id: "second-fixture",
	title: "Second conversation",
};
const row = (sessionId: string, id: string, role: string, text: string) => ({
	id,
	sessionId,
	role,
	content: { _tag: role, text },
	createdAt: new Date().toISOString(),
});
const kept = new Map<string, unknown[]>([
	[
		secondSession.id,
		Array.from({ length: 12 }, (_, n) => [
			row(secondSession.id, `q${n + 1}`, "user", `Second question ${n + 1}`),
			row(secondSession.id, `r${n + 1}`, "assistant", `Second answer ${n + 1}`),
		]).flat(),
	],
]);
const keptIn = (id: string) => kept.get(id) ?? kept.set(id, []).get(id)!;
const timelines = new Map<string, string>();
// A real, single-page PDF""")
swap("const activeSession = socket.data.session ?? fixtureSession;", """const activeSession =
				frame.payload?.sessionId === secondSession.id
					? secondSession
					: (socket.data.session ?? fixtureSession);""")
swap("reply([activeSession]);", "reply([activeSession, secondSession]);")
swap("socket.data.timeline = frame.id;", "timelines.set(activeSession.id, frame.id);")
swap("""throughVersion: 0,
								cursor: { epoch: "fixture", version: 0 },""", """throughVersion: keptIn(activeSession.id).length,
								cursor: { epoch: "fixture", version: keptIn(activeSession.id).length },""")
swap("""											? previewMessages
											: [],""", """											? previewMessages
											: keptIn(activeSession.id),""")
swap("""								throughVersion: 0,
""", """								throughVersion: keptIn(activeSession.id).length,
""")
swap("throughVersion: socket.data.version,", "throughVersion: keptIn(activeSession.id).length,")
swap("""				].map((message) => ({
""", """				].map((message) => {
					const saved = { ...message, sessionId: activeSession.id, createdAt: new Date().toISOString() };
					keptIn(activeSession.id).push(saved);
					return {
""")
swap("streamVersion: ++socket.data.version,", "streamVersion: keptIn(activeSession.id).length,")
swap("""						message: {
							...message,
							sessionId: activeSession.id,
							createdAt: new Date().toISOString(),
						},
					},
				}));""", """						message: saved,
					},
				}; });""")
swap("requestId: socket.data.timeline,", "requestId: timelines.get(activeSession.id),")
open(p, "w").write(s)

p = "apps/ios/UITests/NativeChatTests.swift"
s = open(p).read()
swap("  /// Where a chat works, its permissions", """  /// A message sent in one chat moves nobody later: not when the chats are switched, and not while
  /// reading further up in either.
  @MainActor func testSwitchingChatsAfterASendJumpsNowhere() throws {
    let app = try connectedComposerApp()
    let composer = app.textViews["chat-composer"]
    let chat = app.scrollViews["chat-transcript"].firstMatch
    let latest = app.buttons["scroll-to-latest"]
    func send(_ text: String) {
      composer.tap()
      composer.typeText(text)
      app.buttons["Send message"].tap()
      let reply = app.textViews.matching(NSPredicate(format: "value == %@", "Received: " + text))
      XCTAssertTrue(reply.firstMatch.waitForExistence(timeout: 20))
    }
    /// Where a row is, looked at for three seconds.
    func stays(_ row: XCUIElement, _ what: String) {
      let place = row.frame.minY
      for _ in 0..<6 {
        Thread.sleep(forTimeInterval: 0.5)
        XCTAssertEqual(row.frame.minY, place, accuracy: 1, what)
      }
    }
    func readFurtherUp(_ start: String) {
      chat.swipeDown()
      chat.swipeDown()
      XCTAssertTrue(latest.waitForExistence(timeout: 5), "further up in " + start)
      Thread.sleep(forTimeInterval: 1)
      let rows = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", start))
      guard let row = rows.allElementsBoundByIndex.first(where: { $0.isHittable }) else {
        return XCTFail("no row of " + start)
      }
      let seen = app.staticTexts[row.label].firstMatch
      stays(seen, "reading further up in " + start)
      XCTAssertTrue(latest.exists)
    }
    func switchTo(_ title: String, showing last: String) {
      app.navigationBars.buttons.element(boundBy: 0).tap()
      let row = app.staticTexts[title].firstMatch
      XCTAssertTrue(row.waitForExistence(timeout: 10))
      row.tap()
      let end = app.staticTexts[last].firstMatch
      XCTAssertTrue(end.waitForExistence(timeout: 15))
      Thread.sleep(forTimeInterval: 2)
      XCTAssertTrue(end.isHittable, title + " opens at its end")
      stays(end, "opened " + title)
      XCTAssertFalse(latest.exists)
      capture(app, "opened " + title)
    }
    for number in 1...8 { send("Filling the chat \\(number)") }
    readFurtherUp("Filling the chat")
    send("Sent from further up")
    XCTAssertTrue(latest.waitForNonExistence(timeout: 5))
    readFurtherUp("Filling the chat")
    switchTo("Second conversation", showing: "Second question 12")
    readFurtherUp("Second question")
    switchTo("Fixture conversation", showing: "Sent from further up")
    readFurtherUp("Filling the chat")
    switchTo("Second conversation", showing: "Second question 12")
    readFurtherUp("Second question")
  }

  /// Where a chat works, its permissions""")
open(p, "w").write(s)
