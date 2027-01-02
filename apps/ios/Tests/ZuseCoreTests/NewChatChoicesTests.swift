import Foundation
import Testing

@testable import ZuseCore

private func catalog() throws -> [ModelProvider] {
  let json = #"""
    {"providers":{
      "claude-code":{"displayName":"Claude","defaultModelId":"sonnet","models":[
        {"id":"sonnet","label":"Sonnet"},
        {"id":"opus","label":"Opus","optionDescriptors":[{"id":"reasoning","kind":"select",
          "options":[{"id":"low","label":"Low"},{"id":"high","label":"High"}]}]}]},
      "codex":{"displayName":"Codex","models":[{"id":"sol","label":"Sol"}]}}}
    """#
  return try ModelProvider.parse(JSONDecoder().decode(JSONValue.self, from: Data(json.utf8)))
}

@Test func newChatsStartWithTheLastAgentModelAndReasoning() throws {
  let catalog = try catalog()
  var choices = NewChatChoices()
  let first = try #require(choices.agent(in: catalog))
  #expect(first.id == "claude-code" && choices.model(in: first) == "sonnet")

  choices.pick(agent: "claude-code", model: "opus")
  choices.pick(options: ["reasoning": "high"], agent: "claude-code", model: "opus")
  choices.pick(agent: "codex", model: "sol")
  let saved = try JSONDecoder().decode(NewChatChoices.self, from: JSONEncoder().encode(choices))
  #expect(saved == choices)
  #expect(saved.agent(in: catalog)?.id == "codex")
  // Each agent keeps its own model, and each model its own reasoning.
  #expect(saved.model(in: catalog[0]) == "opus")
  #expect(saved.options(in: catalog[0], model: "opus") == ["reasoning": "high"])
  #expect(saved.options(in: catalog[0], model: "sonnet").isEmpty)
  // An agent that can't start here isn't used.
  #expect(saved.agent(in: catalog) { $0 == "claude-code" }?.id == "claude-code")
  #expect(saved.agent(in: []) == nil)
}

@Test func choicesNoLongerOfferedAreDropped() throws {
  let catalog = try catalog()
  var choices = NewChatChoices()
  choices.pick(agent: "claude-code", model: "retired")
  choices.pick(options: ["reasoning": "max", "other": "low"], agent: "claude-code", model: "opus")
  #expect(choices.model(in: catalog[0]) == "sonnet")
  #expect(choices.options(in: catalog[0], model: "opus").isEmpty)
  // A saved value from another version, with fields missing and added.
  let other = try JSONDecoder().decode(
    NewChatChoices.self, from: Data(#"{"cloud":true,"later":1}"#.utf8))
  #expect(other.cloud && other.access == nil && other.agent(in: catalog)?.id == "claude-code")
}

@Test func favoriteModelsAreKeptAndListedWhereTheyAreOffered() throws {
  let catalog = try catalog()
  var choices = NewChatChoices()
  choices.toggleFavorite("sol", agent: "codex")
  choices.toggleFavorite("retired", agent: "codex")
  choices.toggleFavorite("opus", agent: "claude-code")
  let saved = try JSONDecoder().decode(NewChatChoices.self, from: JSONEncoder().encode(choices))
  #expect(saved.favorites(in: catalog).map(\.model.id) == ["sol", "opus"])
  #expect(saved.isFavorite("retired", agent: "codex"))
  choices.toggleFavorite("sol", agent: "codex")
  #expect(choices.favorites(in: catalog).map(\.model.id) == ["opus"])
}

@Test func theSameRepositoryIsPickedOnEveryComputer() {
  let laptop: [(id: String, repository: String?)] = [
    ("a", "github.com/acme/zuse"), ("b", "github.com/Other/zuse"), ("notes", nil),
  ]
  let desktop: [(id: String, repository: String?)] = [
    ("x", "github.com/acme/site"), ("y", "https://github.com/other/zuse.git"),
  ]
  var choices = NewChatChoices()
  #expect(choices.project(in: laptop, place: "laptop") == nil)
  choices.pick(project: "b", repository: "github.com/Other/zuse", place: "laptop")
  #expect(choices.project(in: desktop, place: "desktop") == "y")
  #expect(choices.repositoryName == "other/zuse")
  // Without that repository, the last project picked there.
  choices.pick(project: "x", repository: "github.com/acme/site", place: "desktop")
  #expect(choices.project(in: laptop, place: "laptop") == "b")
  choices.pick(project: "notes", repository: nil, place: "laptop")
  #expect(choices.project(in: desktop, place: "desktop") == "x")
  #expect(choices.project(in: laptop, place: "laptop") == "notes")
}

@Test func repositoriesOfOneNameShowTheirOwners() {
  let labels = RepositoryNames.labels([
    .init(name: "zuse", repository: "github.com/swarajbachu/zuse"),
    .init(name: "zuse", repository: "https://github.com/opcodehq/zuse.git"),
    .init(name: "notes", repository: nil),
    .init(name: "web", repository: "github.com/acme/web"),
    .init(name: "web-2", repository: "github.com/acme/web"),
    .init(name: "api", repository: "github.com/acme/api", path: "/work/api"),
    .init(name: "api", repository: "github.com/acme/api", path: "/old/api"),
  ])
  #expect(
    labels == [
      "swarajbachu/zuse", "opcodehq/zuse", "notes", "acme/web (web)", "acme/web (web-2)",
      "acme/api (/work/api)", "acme/api (/old/api)",
    ])
}

@Test func firstMessagesCarryUploadedFiles() throws {
  let file = JSONValue.object(["id": .string("/tmp/a.png"), "path": .string("/tmp/a.png")])
  let creation = ChatCreation(
    projectID: "p", providerID: "codex", model: "m", initialPrompt: " Look ", attachments: [file])
  let restored = try JSONDecoder().decode(ChatCreation.self, from: JSONEncoder().encode(creation))
  let message = try #require(restored.initialMessage(sessionID: "chat"))
  #expect(message.sessionID == "chat" && message.text == "Look")
  #expect(message.input?["attachments"].array == [file])
  // Files alone start the chat; nothing at all doesn't.
  let files = ChatCreation(projectID: "p", providerID: "codex", model: "m", attachments: [file])
  #expect(files.initialMessage(sessionID: "chat") != nil)
  let empty = ChatCreation(projectID: "p", providerID: "codex", model: "m", initialPrompt: "  ")
  #expect(empty.initialMessage(sessionID: "chat") == nil)
}

@Test func cloudTakesAnyFile() {
  func type(_ name: String, _ data: Data = Data("text".utf8)) -> String {
    CloudLaunchFiles.mimeType(name: name, data: data)
  }
  #expect(type("Photo.JPG") == "image/jpeg")
  #expect(type("main.swift") == "text/plain")
  #expect(type("app.bin", Data([0, 1, 2])) == "application/octet-stream")
  #expect(CloudLaunchFiles.encode(Data([0xfb, 0xff])) == "-_8")
}

@Test func cloudRequestsListTheirFiles() throws {
  var request = CloudWorkspaceCreateRequest(
    projectId: "p", providerId: "e2b", baseRef: "refs/heads/main", agent: "codex", model: "m")
  #expect(request.body["attachments"] == .null)
  request.attachments = [.object(["assetId": .string("asset_1")])]
  let restored = try #require(CloudWorkspaceCreateRequest(body: request.body))
  #expect(restored == request)
}

@Test func modelCatalogSkipsMalformedProviderWhenOthersSucceed() throws {
  let json = """
    {"providers": {
      "broken": {"displayName": "Broken", "models": "not-an-array"},
      "codex": {"displayName": "Codex", "models": [{"id": "gpt-6.2", "label": "GPT 6.2"}]}
    }}
    """
  let providers = try ModelProvider.parse(JSONDecoder().decode(JSONValue.self, from: Data(json.utf8)))
  #expect(providers.map(\.id) == ["codex"])
  #expect(providers[0].models.map(\.id) == ["gpt-6.2"])
}

@Test func connectedComputerPicksReachableRouteAndAccountEnvironment() {
  let payload = Data(#"{"v":1,"id":"inv","token":"tok"}"#.utf8).base64EncodedString()
    .replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_")
    .replacingOccurrences(of: "=", with: "")
  let computer = ConnectedComputer(
    id: "remote-1", label: "Build Box", deviceId: "dev-2",
    routes: [
      .init(kind: "paired", link: "https://127.0.0.1:7777/#pair=\(payload)"),
      .init(kind: "paired", link: "https://100.64.0.5:7777/#pair=\(payload)"),
      .init(kind: "account", environmentId: "env-2", label: "Build Box"),
    ])
  #expect(computer.reachablePairingLink?.contains("100.64.0.5") == true)
  #expect(computer.accountEnvironmentID == "env-2")
}
