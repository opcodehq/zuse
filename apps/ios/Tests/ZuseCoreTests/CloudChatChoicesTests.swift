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
