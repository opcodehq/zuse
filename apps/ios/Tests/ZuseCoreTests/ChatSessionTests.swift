import Foundation
import Testing

@testable import ZuseCore

private func chat(
  _ id: String, thread: String? = nil, parent: String? = nil, archived: Bool = false,
  created: String = "2026-12-01T00:00:00Z"
) -> JSONValue {
  .object([
    "id": .string(id), "title": .string("Chat " + id), "spaceId": .string("p"),
    "threadId": thread.map(JSONValue.string) ?? .null,
    "parentChatId": parent.map(JSONValue.string) ?? .null, "archived": .bool(archived),
    "createdAt": .string(created),
    "config": .object(["harness": .string("claude"), "model": .string("opus")]),
  ])
}
private func row(_ id: String, title: String = "Session") -> SessionRow {
  SessionRow(
    id: id, projectId: "p", title: title, providerId: "claude", model: "opus", worktreeId: nil,
    threadId: "root")
}

@Test func aChatsFurtherSessionsArePartOfItInTheList() {
  let rows = [
    chat("root"), chat("later", thread: "root", created: "2026-12-03T00:00:00Z"),
    chat("sooner", thread: "root", created: "2026-12-02T00:00:00Z"),
    chat("side", parent: "root"), chat("gone", thread: "root", archived: true),
    chat("orphan", thread: "deleted"),
  ]
  let (active, archived) = CanonicalWorkspace.partition(rows)
  #expect(active.map(\.id) == ["root", "orphan"])
  #expect(archived.isEmpty)
  #expect(CanonicalWorkspace.addedSessions(rows).map(\.id) == ["orphan", "sooner", "later"])
  #expect(CanonicalWorkspace.addedSessions(rows).last?.threadId == "root")
  // On a cloud computer every conversation is one, the first included.
  let listed = CanonicalWorkspace.partition(rows, listingSessions: true).active.map(\.id)
  #expect(listed == ["root", "later", "sooner", "orphan"])
}

@Test func sessionsFollowTheChatAheadOfOtherPanes() {
  var deck = ChatPaneDeck()
  deck.open(.terminal, title: "Terminal")
  deck.sync(sessions: [row("a"), row("b")], complete: true)
  #expect(deck.panes.map(\.target) == ["a", "b", nil])
  // Arriving doesn't take you off what you were looking at.
  #expect(deck.focusedPane?.kind == .terminal)
  deck.open(.session, target: "c", title: "New chat")
  #expect(deck.panes.map(\.target) == ["a", "b", "c", nil])
  #expect(deck.focusedPane?.target == "c")
}

@Test func sessionPanesKeepTheirNamesAndStayClosed() throws {
  var deck = ChatPaneDeck()
  deck.sync(sessions: [row("a"), row("b")], complete: true)
  deck.sync(sessions: [row("a", title: "Fix the tests"), row("b")], complete: true)
  #expect(deck.pane(session: "a")?.title == "Fix the tests")
  deck.close(try #require(deck.pane(session: "b")).id)
  deck.sync(sessions: [row("a"), row("b")], complete: true)
  #expect(deck.pane(session: "b") == nil)
  deck = try JSONDecoder().decode(ChatPaneDeck.self, from: JSONEncoder().encode(deck))
  deck.sync(sessions: [row("a"), row("b")], complete: true)
  #expect(deck.pane(session: "b") == nil)
  // Until it is opened again.
  deck.open(.session, target: "b", title: "Session")
  deck.sync(sessions: [row("a"), row("b")], complete: true)
  #expect(deck.pane(session: "b") != nil)
}

@Test func sessionsGoneFromTheChatLoseTheirPanesOnlyWhenAllAreKnown() {
  var deck = ChatPaneDeck()
  deck.open(.session, target: "a", title: "New chat")
  deck.sync(sessions: [], complete: false)
  #expect(deck.focusedPane?.target == "a")
  deck.sync(sessions: [], complete: true)
  #expect(deck.panes.isEmpty)
  #expect(deck.focus == ChatPaneDeck.mainID)
}

@Test func panesSavedBeforeSessionsStillOpen() throws {
  let saved = #"{"panes":[{"id":"t","kind":"terminal","title":"Terminal"}],"focus":"t"}"#
  let deck = try JSONDecoder().decode(ChatPaneDeck.self, from: Data(saved.utf8))
  #expect(deck.focusedPane?.kind == .terminal)
}

@Test func cloudSessionsAreAddedWithoutWakingTheComputer() {
  let request = CloudTaskCommands.createSession(commandID: "c1", sessionID: "s2")
  #expect(request["commandId"].string == "c1")
  #expect(request["sessionId"].string == "s2")
  #expect(request["wake"].string == "preserve-sleep")
  #expect(request["action"]["type"].string == "create-session")
  #expect(request["action"]["title"] == .null)
}
