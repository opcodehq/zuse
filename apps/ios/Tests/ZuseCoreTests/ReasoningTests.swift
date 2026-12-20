import Foundation
import Testing

@testable import ZuseCore

private func model(_ json: String) throws -> ModelProvider.Model {
  try JSONDecoder().decode(ModelProvider.Model.self, from: Data(json.utf8))
}

@Test func theEnginesReasoningLevelsCanBePicked() throws {
  let opus = try model(
    #"{"id":"opus","label":"Opus","reasoningLevels":["low","medium","high","xhigh"],"options":[]}"#)
  let reasoning = try #require(opus.reasoning)
  #expect(reasoning.id == "reasoning")
  #expect(reasoning.options?.map(\.id) == ["low", "medium", "high", "xhigh"])
  #expect(reasoning.options?.last?.label == "X-High")
  // What the engine runs when none is picked.
  #expect(reasoning.defaultId == "high")
  #expect(
    try model(#"{"id":"m","label":"M","reasoningLevels":["low","medium"]}"#).reasoning?.defaultId
      == "medium")
  #expect(try model(#"{"id":"haiku","label":"Haiku","reasoningLevels":[]}"#).reasoning == nil)
  #expect(try model(#"{"id":"haiku","label":"Haiku"}"#).reasoning == nil)
}

@Test func aModelChangeDropsALevelTheModelLacks() {
  let saved = JSONValue.object([
    "harness": .string("codex"), "model": .string("sol"), "reasoning": .string("max"),
  ])
  func moved(_ levels: [String]?) -> JSONValue {
    CanonicalWorkspace.config(saved, harness: "codex", model: "mini", levels: levels)["reasoning"]
  }
  #expect(moved(["low", "max"]) == .string("max"))
  #expect(moved(["low", "high"]) == .null)
  #expect(moved([]) == .null)
  #expect(moved(nil) == .string("max"))
}

@Test func aCloudReasoningPickIsCarriedByTheNextMessage() throws {
  let saved = JSONValue.object([
    "harness": .string("codex"), "model": .string("sol"), "reasoning": .string("high"),
    "sandbox": .string(AccessLevel.ask),
  ])
  var choices = CloudChatChoices()
  choices.pick(reasoning: "low", chat: "c", config: saved)
  choices = try JSONDecoder().decode(CloudChatChoices.self, from: JSONEncoder().encode(choices))
  #expect(choices.applied(to: saved, chat: "c")["reasoning"].string == "low")
  #expect(choices.applied(to: saved, chat: "d") == saved)
  // On another model, even the saved level has to be sent.
  choices.pick(.model, "mini", chat: "c", saved: "sol")
  choices.pick(reasoning: "high", chat: "c", config: saved)
  let next = choices.applied(to: saved, chat: "c")
  #expect(next["model"].string == "mini" && next["reasoning"].string == "high")
  // The message took the chat there; nothing is left to pick.
  choices.settle(chat: "c", config: next)
  #expect(choices == CloudChatChoices())
}

@Test func newChatsHaveFullAccessUntilAnotherLevelIsPicked() {
  #expect(AccessLevel.resolved(nil, for: "codex") == AccessLevel.full)
  #expect(AccessLevel.resolved(nil, for: "grok") == AccessLevel.full)
  #expect(AccessLevel.resolved(AccessLevel.ask, for: "codex") == AccessLevel.ask)
  // An agent without its own approver asks.
  #expect(AccessLevel.resolved(AccessLevel.automatic, for: "grok") == AccessLevel.ask)
}
