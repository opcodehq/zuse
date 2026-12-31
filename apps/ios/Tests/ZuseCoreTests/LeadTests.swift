import Foundation
import Testing

@testable import ZuseCore

private func json(_ text: String) throws -> JSONValue {
  try JSONDecoder().decode(JSONValue.self, from: Data(text.utf8))
}

// As `lead::Lead` in crates/protocol serializes it: no `images` without pictures, no `reply` on a
// picture that isn't a version to choose.
@Test func theLeadCarriesItsCardsLongestWaitingFirst() throws {
  func snapshot(_ lead: String) throws -> Intern {
    let value = try json(
      """
      [{"id":"lead","revision":1,"config":{"name":"Lead","purpose":"","homeDeviceId":"d",
        "repositories":[],"coordinatorModel":{"harness":"codex","model":null},
        "workerDeviceId":"d","maxConcurrentWorkers":1,"maxFollowups":0},
        "status":"active","coordinatorChatId":"zapper-lead-0","previousCoordinatorChats":[],
        "workers":[],"decisions":[]\(lead)}]
      """)
    return try #require(Intern.snapshot(value).first)
  }
  #expect(try snapshot("").lead == nil)
  let lead = try #require(
    try snapshot(
      """
      ,"lead":{"mode":"ask","cases":[
       {"id":"b","chatId":"c2","title":"Fix login","ask":"Merge it?","reply":"yes, merge",
        "stoppedAt":1764103600000},
       {"id":"a","chatId":"c1","title":"New logo","ask":"Which one?","reply":"the first",
        "stoppedAt":1764100000000,"images":[
         {"name":"one","path":"uploads/lead/a/1.png","reply":"one"},
         {"name":"two","path":"uploads/lead/a/2.png"}]}]}
      """
    ).lead)
  #expect(lead.mode == .ask && lead.cases.map(\.id) == ["a", "b"])
  #expect([0, 1].map(lead.cases[0].suggestion) == ["one", "the first"])
  #expect(lead.cases[1].suggestion(0) == "yes, merge")
  #expect(
    try InternAction.lead(.send(caseID: "a", text: "one")).json()
      == json(#"{"type":"lead","lead":{"kind":"send","caseId":"a","text":"one"}}"#))
  #expect(
    try InternAction.lead(.setMode(.auto)).json()
      == json(#"{"type":"lead","lead":{"kind":"setMode","mode":"auto"}}"#))
}

@Test func whatTheLeadWasToldDrawsNothingUnlikeWhatItsOwnerWroteOrItSentToAChat() {
  func row(_ source: JSONValue = .null) -> ChatMessage {
    ChatMessage(
      id: "m:t0", sessionId: "s", role: "user",
      content: .object([
        "_tag": .string("text"), "text": .string("2 chats stopped"), "_source": source,
      ]), createdAt: "")
  }
  func from(_ id: String, typed: Bool) -> JSONValue {
    .object([
      "_tag": .string("zapper"), "text": .string("2 chats stopped"), "typed": .bool(typed),
      "sender": .object(["zapperId": .string(id)]),
    ])
  }
  let notice = row(from("lead", typed: false))
  #expect(ChatTimeline.project([notice]).isEmpty)
  // Its chat has only begun once one of the two said something.
  #expect(!Lead.talked([notice]))
  for shown in [row(from("lead", typed: true)), row(from("release", typed: false)), row()] {
    #expect(!ChatTimeline.project([shown]).isEmpty)
    #expect(Lead.talked([notice, shown]))
  }
}
