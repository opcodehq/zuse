import Foundation
import Testing

@testable import ZuseCore

@Test func aMessageCarriesTheSameBadgesOnBothPhones() throws {
  guard case .object(let cases) = try contractFixture("message-badges") else {
    throw ClientError("Unreadable fixture")
  }
  for (name, value) in cases where name != "_about" {
    let (text, badges) = MessageBadge.split(try #require(value["text"].string))
    #expect(text == value["shown"].string, "\(name)")
    #expect(badges.map(\.label) == value["badges"].array.compactMap { $0["label"].string }, "\(name)")
    #expect(badges.map(\.body) == value["badges"].array.compactMap { $0["body"].string }, "\(name)")
  }
}

/// A user message as the host sends it, read down to its row.
private func row(_ text: String, source: JSONValue? = nil) throws -> TimelineUser? {
  var parts: [JSONValue] = [
    .object(["id": .string("t"), "kind": .string("text"), "text": .string(text)])
  ]
  if let source {
    parts.append(
      .object(["id": .string("s"), "kind": .string("messageSource"), "source": source]))
  }
  var transcript = CanonicalTranscript()
  try transcript.apply(
    .object([
      "reset": .array([
        .object(["id": .string("m"), "role": .string("user"), "parts": .array(parts)])
      ]), "count": .number(1),
    ]))
  return ChatTimeline.project(transcript.messages(sessionID: "c")).compactMap {
    if case .user(let user) = $0 { user } else { nil }
  }.first
}

@Test func aChatsMessageNamesTheChatAndOpensIt() throws {
  let header =
    "[Message from Zuse chat Edit from here (b3c91f89). Reply to it with the Zuse `send_message` tool, chat b3c91f89-2267-4861.]\n\n"
  let user = try #require(try row(header + "Thanks"))
  #expect(user.sender == "Edit from here")
  #expect(user.senderChatID == "b3c91f89-2267-4861")
  #expect(user.text == "Thanks")
  #expect(SentMessage.line(header + "Thanks") == "Edit from here: Thanks")
}

@Test func activityShowsWhereItIsFromInsteadOfThePrompt() throws {
  let user = try #require(
    try row(
      "Activity on pull request a/b#7: a long brief",
      source: .object([
        "_tag": .string("github"), "text": .string("It has merge conflicts."),
        "repository": .string("a/b"), "number": .number(7), "author": .string("mia"),
        "url": .string("https://github.com/a/b/pull/7"),
      ])))
  #expect(user.text == "It has merge conflicts.")
  #expect(user.origin?.label == "mia on a/b#7")
  #expect(user.origin?.url == "https://github.com/a/b/pull/7")
  let slack = MessageOrigin(
    .object(["_tag": .string("slack"), "text": .string("Hi"), "channel": .string("eng")]))
  #expect(slack?.label == "#eng")
  // A member's own message has no other text to show.
  #expect(MessageOrigin(.object(["_tag": .string("member"), "name": .string("Mia")])) == nil)
}

@Test func aBriefWithoutWordsStillShows() throws {
  let brief = "<context label=\"PR #7 · Merge conflicts\">\nBase: `main`\n</context>"
  let user = try #require(try row(brief))
  #expect(user.text.isEmpty)
  #expect(user.badges.map(\.label) == ["PR #7 · Merge conflicts"])
  #expect(SentMessage.line(brief) == "PR #7 · Merge conflicts")
  #expect(
    SentMessage.line("[Delegated by cloud workspace w, session s.]\n\nAudit it") == "Audit it")
}
