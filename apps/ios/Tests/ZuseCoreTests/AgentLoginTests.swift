import Foundation
import Testing

@testable import ZuseCore

private func json(_ text: String) throws -> JSONValue {
  try JSONDecoder().decode(JSONValue.self, from: Data(text.utf8))
}
private func login(
  _ id: String, _ agent: String = "claude-code", active: Bool = false, cloud: Bool = false
) -> AgentLogin {
  AgentLogin(id: id, agent: agent, name: id, active: active, cloud: cloud)
}

@Test func aComputersAccountsAreNamedApart() throws {
  let listed = try json(
    #"""
    {"accounts":[
      {"id":"a","harness":"claude-code","email":"sam@example.com","active":true,"switchable":true},
      {"id":"b","harness":"claude-code","email":"sam@work.example","active":false,"switchable":true},
      {"id":"c","harness":"codex","email":"sam@example.com","displayName":" Sam ","active":true,"switchable":true},
      {"id":"d","harness":"codex","email":"kim@example.com","active":false,"switchable":true},
      {"id":"e","harness":"codex","email":"locked@example.com","active":false,"switchable":false},
      {"id":"f","harness":"opencode","email":"sam@example.com","active":true,"switchable":true}
    ],"warnings":[]}
    """#)
  let logins = AgentLogin.saved(listed, labels: .null)
  #expect(logins.map(\.id) == ["a", "b", "c", "d"])
  // Two of the same short name show their whole address.
  #expect(logins.map(\.name) == ["sam@example.com", "sam@work.example", "Sam", "kim"])
  #expect(logins.filter(\.active).map(\.id) == ["a", "c"])
  // The names given in Settings win.
  let named = AgentLogin.saved(listed, labels: try json(#"{"claude-code/b":"Work"}"#))
  #expect(named.map(\.name) == ["sam@example.com", "Work", "Sam", "kim"])
  #expect(named[1].initials == "W")
  #expect(AgentLogin.saved(.null, labels: .null).isEmpty)
}

@Test func anAccountIsOnlyChosenWhereThereAreSeveral() {
  let logins = [login("a", active: true), login("b"), login("c", "codex", active: true)]
  func choices(_ agent: String, _ model: String = "m", picked: String? = nil) -> [String] {
    AgentLogin.choices(in: logins, agent: agent, model: model, picked: picked).map(\.id)
  }
  #expect(choices("claude-code") == ["a", "b"])
  #expect(choices("codex").isEmpty)
  #expect(choices("opencode").isEmpty)
  // The one picked is gone: the one that is left can be picked instead.
  #expect(choices("codex", picked: "x") == ["c"])
  // Another agent's pick says nothing about this one.
  #expect(choices("codex", picked: "b").isEmpty)
  // On a computer Zuse's own agent has its own logins; in the cloud a connected plan pays.
  #expect(choices("zuse", "chatgpt/gpt-5.5").isEmpty)
  let cloud = [login("c1", "codex", cloud: true), login("c2", "codex", cloud: true)]
  func paid(_ model: String) -> Int {
    AgentLogin.choices(in: cloud, agent: "zuse", model: model).count
  }
  #expect(paid("chatgpt/gpt-5.5") == 2)
  #expect(paid("supergrok/grok-5") == 0)
  #expect(paid("managed/glm-5") == 0)
}

@Test func theAccountInUseIsThePickedOneElseTheActiveOne() {
  let logins = [login("a"), login("b", active: true), login("c", "codex", active: true)]
  let choices = Array(logins.prefix(2))
  func current(_ picked: String?) -> String? {
    AgentLogin.current(picked, of: choices, in: logins)?.id
  }
  #expect(current(nil) == "b")
  #expect(current("a") == "a")
  // Picked for the agent used before.
  #expect(current("c") == "b")
  // Gone: nothing stands in for it unseen.
  #expect(current("x") == nil)
}

@Test func aConfigKeepsItsOtherOptionsWhenItsAccountChanges() throws {
  let config = try json(#"{"harness":"codex","model":"m","modelOptions":{"fast":"on"}}"#)
  let moved = config.settingAccount(to: "a")
  #expect(moved.account == "a")
  #expect(moved["modelOptions"]["fast"].string == "on")
  #expect(try json(#"{"harness":"codex","modelOptions":null}"#).settingAccount(to: "a").account == "a")
  // The same agent's other models stay on the account; another agent starts without one.
  let same = CanonicalWorkspace.config(moved, harness: "codex", model: "n")
  #expect(same.account == "a")
  #expect(CanonicalWorkspace.config(moved, harness: "claude-code", model: "n").account == nil)
}

@Test func aCloudChatsAccountIsPickedForTheAgentItSignsIn() throws {
  let saved = try json(
    #"{"harness":"codex","model":"gpt-5.5","modelOptions":{"zuseAgentAccount":"c1","fast":"on"}}"#)
  var choices = CloudChatChoices()
  choices.pick(account: "c2", of: "codex", chat: "c", config: saved)
  let next = choices.applied(to: saved, chat: "c")
  #expect(next.account == "c2")
  #expect(next["modelOptions"]["fast"].string == "on")
  #expect(choices.applied(to: saved, chat: "d") == saved)
  // Another of its models runs on it too, without options it may not have.
  choices.pick(.model, "gpt-5.5-mini", chat: "c", saved: "gpt-5.5")
  let model = choices.applied(to: saved, chat: "c")
  #expect(model["modelOptions"] == .object([AgentLogin.option: .string("c2")]))
  // Another agent doesn't.
  choices.pick(.harness, "claude-code", chat: "c", saved: "codex")
  choices.pick(.model, "opus", chat: "c", saved: "gpt-5.5")
  #expect(choices.applied(to: saved, chat: "c").account == nil)
  choices.pick(account: "a2", of: "claude-code", chat: "c", config: saved)
  #expect(choices.applied(to: saved, chat: "c").account == "a2")
  // A message sent before the chat's settings are known carries the same.
  let picked = try #require(choices.picked(chat: "c"))
  #expect(CloudChatChoices.with(picked, over: saved) == choices.applied(to: saved, chat: "c"))
  // The message took it there.
  let now = try json(
    #"{"harness":"claude-code","model":"opus","modelOptions":{"zuseAgentAccount":"a2"}}"#)
  choices.settle(chat: "c", config: now)
  #expect(choices.account(chat: "c") == nil)
  #expect(choices.applied(to: now, chat: "c") == now)
}

@Test func aCloudAccountPickEndsWhenAnotherIsPickedElsewhere() throws {
  let saved = try json(#"{"harness":"codex","model":"m","modelOptions":{}}"#)
  var choices = CloudChatChoices()
  // Picked before the chat's settings were known.
  choices.pick(account: "c2", of: "codex", chat: "c", config: nil)
  choices.settle(chat: "c", config: saved.settingAccount(to: "c1"))
  #expect(choices.applied(to: saved.settingAccount(to: "c1"), chat: "c").account == "c2")
  // A computer's own list doesn't say the account, which ends nothing.
  choices.settle(chat: "c", config: saved)
  #expect(choices.applied(to: saved, chat: "c").account == "c2")
  choices.inherit(from: "c", to: "side")
  #expect(choices.account(chat: "side") == "c2")
  choices.settle(chat: "c", config: saved.settingAccount(to: "c3"))
  #expect(choices.applied(to: saved.settingAccount(to: "c3"), chat: "c").account == "c3")
  // Picking the chat's own again is no pick.
  choices.pick(account: "c3", of: "codex", chat: "c", config: saved.settingAccount(to: "c3"))
  #expect(choices.picked(chat: "c") == nil)
  // What an earlier version kept still loads.
  let old = try JSONDecoder().decode(CloudChatChoices.self, from: Data(#"{"picks":{}}"#.utf8))
  #expect(old.account(chat: "c") == nil)
}

@Test func theServersAccountIsOneOfAChatsSettings() throws {
  let view = CloudSettings(
    try json(#"{"settings":{"harness":"codex","model":"m"},"account":"connection_1","revision":4}"#))
  #expect(view?.settings?.account == "connection_1")
  #expect(CloudSettings(try json(#"{"account":"connection_1","revision":4}"#))?.settings == nil)
}

@Test func aCloudChatsAccountsAreTheOnesThatPay() throws {
  let models = try json(
    #"""
    {"offers":{"offers":[
      {"agent":"claude-code","name":"Claude Code","payer":{"kind":"connection","connectionId":"c1","label":"API key"},"models":[{"id":"opus","label":"Opus"}]},
      {"agent":"claude-code","name":"Claude Code","payer":{"kind":"connection","connectionId":"c2","label":"API key"},"models":[{"id":"opus","label":"Opus"}]},
      {"agent":"claude-code","name":"Claude Code","payer":{"kind":"connectRequired"},"models":[{"id":"opus","label":"Opus"}]},
      {"agent":"codex","name":"Codex","payer":{"kind":"connection","connectionId":"c3","owner":"workspace"},"models":[{"id":"gpt","label":"GPT"}]},
      {"agent":"zuse","name":"Zuse","payer":{"kind":"credits"},"models":[{"id":"managed/glm","label":"GLM"}]}
    ]}}
    """#
  ).decode(CloudChatModels.self)
  #expect(models.logins.map(\.id) == ["c1", "c2", "c3"])
  #expect(models.logins.map(\.name) == ["API key", "API key 2", "Workspace"])
  #expect(models.logins.map(\.active) == [true, false, true])
}

@Test func newChatsRememberAnAccountForEachPlace() throws {
  var choices = NewChatChoices()
  choices.pick(account: "a", for: "codex", place: "mac")
  choices.pick(account: "b", for: "codex", place: "cloud")
  let kept = try JSONDecoder().decode(NewChatChoices.self, from: JSONEncoder().encode(choices))
  #expect(kept.account(for: "codex", place: "mac") == "a")
  #expect(kept.account(for: "codex", place: "cloud") == "b")
  #expect(kept.account(for: "claude-code", place: "mac") == nil)
}
