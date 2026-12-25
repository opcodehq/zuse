import Testing

@testable import ZuseCore

private func config(_ sandbox: String, model: String = "sonnet") -> JSONValue {
  .object(["harness": .string("claude-code"), "model": .string(model), "sandbox": .string(sandbox)])
}

@Test func aCloudPickIsCarriedByTheNextMessage() {
  var choices = CloudChatChoices()
  choices.pick(.sandbox, AccessLevel.full, chat: "c", saved: AccessLevel.ask)
  choices.pick(.model, "opus", chat: "c", saved: "sonnet")
  let next = choices.applied(to: config(AccessLevel.ask), chat: "c")
  #expect(next["sandbox"].string == AccessLevel.full)
  #expect(next["model"].string == "opus")
  #expect(next["harness"].string == "claude-code")
  // Other chats keep their own.
  #expect(choices.applied(to: config(AccessLevel.ask), chat: "d") == config(AccessLevel.ask))
  // Picking the saved setting again takes the pick back.
  choices.pick(.sandbox, AccessLevel.ask, chat: "c", saved: AccessLevel.ask)
  #expect(
    choices.applied(to: config(AccessLevel.ask), chat: "c")["sandbox"].string == AccessLevel.ask)
}

@Test func aCloudPickEndsWhenTheChatsOwnSettingChanges() {
  var choices = CloudChatChoices()
  choices.pick(.sandbox, AccessLevel.full, chat: "c", saved: AccessLevel.ask)
  choices.pick(.model, "opus", chat: "c", saved: "sonnet")
  // The message took the chat to full access; its saved model follows later.
  choices.settle(chat: "c", config: config(AccessLevel.full))
  #expect(
    choices.applied(to: config(AccessLevel.full), chat: "c")["sandbox"].string == AccessLevel.full)
  #expect(choices.value(.model, chat: "c", saved: "sonnet") == "opus")
  // Set back on another device, it stays back.
  #expect(choices.value(.sandbox, chat: "c", saved: AccessLevel.ask) == AccessLevel.ask)
}

@Test func aPickMadeBeforeTheChatsSettingsAreKnownStandsOverWhatTheyTurnOutToBe() {
  let saved = config(AccessLevel.ask).setting("reasoning", to: .string("low"))
  var choices = CloudChatChoices()
  choices.pick(.harness, "claude-code", chat: "c", saved: nil)
  choices.pick(.model, "opus", chat: "c", saved: nil)
  choices.pick(reasoning: "high", chat: "c", config: nil)
  #expect(choices.applied(to: saved, chat: "c")["model"].string == "opus")
  choices.settle(chat: "c", config: saved)
  #expect(choices.applied(to: saved, chat: "c")["model"].string == "opus")
  #expect(choices.applied(to: saved, chat: "c")["reasoning"].string == "high")
  // From then on they end like any other: when the chat's own model changes.
  let moved = config(AccessLevel.ask, model: "haiku")
  #expect(choices.applied(to: moved, chat: "c") == moved)
  // What the chat had already is no pick.
  var same = CloudChatChoices()
  same.pick(.model, "sonnet", chat: "c", saved: nil)
  same.settle(chat: "c", config: saved)
  #expect(same.picked(chat: "c") == nil)
}

@Test func anAddedCloudSessionStartsWithItsChatsPicks() {
  var choices = CloudChatChoices()
  choices.pick(.model, "opus", chat: "c", saved: "sonnet")
  choices.inherit(from: "c", to: "added")
  choices.inherit(from: "unpicked", to: "other")
  // Its computer doesn't know it yet, so its first message starts from the chat's config.
  let first = choices.applied(to: config(AccessLevel.ask), chat: "added")
  #expect(first["model"].string == "opus")
  #expect(choices.value(.model, chat: "added", saved: "sonnet") == "opus")
  #expect(choices.applied(to: config(AccessLevel.ask), chat: "other") == config(AccessLevel.ask))
  // From then on each has its own.
  choices.pick(.model, "sonnet", chat: "added", saved: "sonnet")
  #expect(choices.value(.model, chat: "c", saved: "sonnet") == "opus")
}

@Test func aCloudChatCanMoveToAnotherAgent() {
  var choices = CloudChatChoices()
  let saved = config(AccessLevel.ask).setting("reasoning", to: .string("high"))
    .setting("modelOptions", to: .object(["speed": .string("fast")]))
  choices.pick(.harness, "codex", chat: "c", saved: "claude-code")
  choices.pick(.model, "gpt", chat: "c", saved: "sonnet")
  let next = choices.applied(to: saved, chat: "c")
  #expect(next["harness"].string == "codex")
  #expect(next["model"].string == "gpt")
  // The other agent's settings would be refused.
  #expect(next["reasoning"] == .null)
  #expect(next["modelOptions"] == .object([:]))
  #expect(next["sandbox"].string == AccessLevel.ask)
  // Changed elsewhere, neither stands: the picked model isn't the new agent's.
  let moved = saved.setting("harness", to: .string("grok"))
  #expect(choices.applied(to: moved, chat: "c") == moved)
  choices.settle(chat: "c", config: moved)
  #expect(choices == CloudChatChoices())
}

@Test func aChatsConfigKeepsItsSettingsOnlyForTheSameAgent() {
  let saved = config(AccessLevel.full).setting("reasoning", to: .string("high"))
  let model = CanonicalWorkspace.config(saved, harness: "claude-code", model: "opus")
  #expect(model == saved.setting("model", to: .string("opus")))
  let agent = CanonicalWorkspace.config(saved, harness: "codex", model: "gpt")
  #expect(agent["harness"].string == "codex" && agent["model"].string == "gpt")
  #expect(agent["reasoning"] == .null)
  #expect(agent["sandbox"].string == AccessLevel.full)
}
