import Foundation
import Testing

@testable import ZuseCore

// Fixtures follow the Rust serializers: `routes.rs::context` and `agent_connections`,
// `cloud_computers::CloudCapabilities`, `cloud_connections::{AgentConnection, LoginOperation}`.

private func json(_ text: String) throws -> JSONValue {
  try JSONDecoder().decode(JSONValue.self, from: Data(text.utf8))
}

private let capabilities = #"""
  {"providers":[
    {"id":"boxd","configured":true,"managedBaseReady":false,"commandAdmissionVersion":2,
     "preservesDisk":true,"preservesMemory":true,"supportsSnapshots":true,"supportsDocker":false,
     "sizes":[{"id":"default","label":"Standard","vcpus":2,"memoryMib":2048,"diskGib":8}],
     "unavailableReason":"Not enabled for this account."},
    {"id":"e2b","configured":true,"managedBaseReady":true,"commandAdmissionVersion":2,
     "preservesDisk":true,"preservesMemory":true,"supportsSnapshots":true,"supportsDocker":false,
     "sizes":[{"id":"default","label":"Standard","vcpus":2,"memoryMib":2048,"diskGib":8}],
     "unavailableReason":null}],
   "canConfigure":true,"canAllocate":true,"allocationBlockers":[],
   "computerSizes":[
    {"id":"default","label":"Standard · 4 vCPU · 16 GB","vcpus":4,"memoryMib":16384,"machineRate":4,"available":true},
    {"id":"large","label":"Large · 8 vCPU · 32 GB","vcpus":8,"memoryMib":32768,"machineRate":8,"available":false,"requiresPlan":"cloud-max"}]}
  """#

private let catalog = #"""
  {"providers":[
    {"id":"claude-code","name":"Claude","defaultModel":"sonnet","models":[
      {"id":"claude-sonnet-5","label":"Sonnet 5","reasoningLevels":["low","medium","high","ultrathink"],"options":[]},
      {"id":"claude-haiku-5","label":"Haiku 5"}]},
    {"id":"codex","name":"Codex","defaultModel":"gpt-codex","models":[
      {"id":"gpt-codex","label":"Codex","reasoningLevels":["low","medium","high"],"options":[]}]}]}
  """#

private func connection(_ id: String, agent: String, state: String = "connected", scope: String?)
  -> String
{
  let tag = scope.map { #","connectionScope":"\#($0)""# } ?? ""
  return
    #"{"connectionId":"\#(id)","agent":"\#(agent)","method":"api-key","state":"\#(state)","accountLabel":null,"expiresAt":null,"version":1,"errorCode":null\#(tag)}"#
}

private func context(
  owner: String = "user_1", connections: [String]? = nil, admission: Int? = 2,
  defaultProvider: String? = nil
) throws -> CloudContext {
  var computers = try json(capabilities)
  if let defaultProvider {
    computers = computers.setting("defaultProvider", to: .string(defaultProvider))
  }
  let rows = connections.map { "[" + $0.joined(separator: ",") + "]" } ?? "null"
  let text = #"""
    {"actor":{"accountId":"user_1"},"scope":{"kind":"personal"},"ownerId":"\#(owner)",
     "accountEvents":true,
     "projects":[{"projectId":"proj_1","repositoryIdentity":"github.com/acme/web",
       "repositoryUrl":"https://github.com/acme/web","displayName":"acme/web","defaultBranch":"trunk",
       "visibility":"private","state":"ready","activeBuilds":{},"latestBuilds":{},"createdAt":1,"updatedAt":2},
      {"projectId":"proj_2","displayName":"","defaultBranch":"","repositoryIdentity":"github.com/acme/api"}],
     "agentCatalog":\#(catalog),"providerAgentCatalogs":{"e2b":\#(catalog),"boxd":\#(catalog)},
     "computerCapabilities":\#(String(decoding: try JSONEncoder().encode(computers), as: UTF8.self)),
     "commandAdmissionVersion":\#(admission.map(String.init) ?? "null"),
     "launchAttachmentHoldVersion":null,"agentConnections":\#(rows)}
    """#
  return try json(text).decode(CloudContext.self)
}

@Suite struct CloudContractTests {
  @Test func projectConnectRequestsEncodeOnlyAcceptedFields() {
    let project = CloudProjectConnectRequest(
      repositoryUrl: " https://github.com/acme/web ", defaultBranch: "main", isPrivate: false)
    #expect(project.body["repositoryUrl"].string == "https://github.com/acme/web")
    #expect(project.body["visibility"].string == "public")
  }

  @Test func workspaceCreateRequestMatchesTheDenyUnknownFieldsContract() throws {
    let request = CloudWorkspaceCreateRequest(
      projectId: "proj_1", providerId: "e2b",
      baseRef: CloudWorkspaceCreateRequest.baseRef(
        branch: "main"),
      agent: "claude-code", model: "claude-sonnet-5", agentConnectionId: "conn_a",
      sizeId: "default", reasoning: "high", firstMessage: "Hello",
      initialMessageDelivery: CloudWorkspaceCreateRequest.serverAdmitted)
    let body = request.body
    guard case .object(let fields) = body else {
      Issue.record("Expected an object")
      return
    }
    #expect(Set(fields.keys).isSubset(of: CloudWorkspaceCreateRequest.acceptedFields))
    #expect(body["baseRef"].string == "refs/heads/main")
    #expect(body["runtimeMode"].string == "approval-required")
    #expect(body["initialMessageDelivery"].string == "server-admitted-v2")
    #expect(body["agentConnectionId"].string == "conn_a")
    #expect(body["idempotencyKey"] == .null)
    // Optional fields are omitted, never sent as null.
    let minimal = CloudWorkspaceCreateRequest(
      projectId: "p", providerId: "boxd", baseRef: "refs/heads/main", agent: "codex", model: "m"
    ).body
    #expect(minimal["sizeId"] == .null && minimal["agentConnectionId"] == .null)
    guard case .object(let minimalFields) = minimal else { return }
    #expect(minimalFields.count == 6)
    // A saved body round-trips; one with retired fields is refused.
    let saved = body.setting("idempotencyKey", to: .string("key"))
    #expect(CloudWorkspaceCreateRequest(body: saved) == request)
    #expect(CloudWorkspaceCreateRequest(body: body.setting("sealedSecret", to: .null)) == nil)
    #expect(CloudWorkspaceCreateRequest.baseRef(branch: "refs/tags/v1") == "refs/tags/v1")
  }

  @Test func aNewCloudChatCanStartOnAnyConnectedAccount() throws {
    let context = try context(
      owner: "organization:org",
      connections: [
        connection("z", agent: "claude", scope: "organization"),
        connection("b", agent: "claude", scope: "personal"),
        connection("a", agent: "claude", scope: "personal"),
        connection("gone", agent: "claude", state: "revoked", scope: "personal"),
        connection("c", agent: "codex", scope: "personal"),
      ])
    let options = CloudLaunchOptions(context: context, capabilities: nil)
    let claude = options.logins.filter { $0.agent == "claude-code" }
    #expect(claude.map(\.id) == ["z", "a", "b"])
    #expect(claude.map(\.name) == ["Workspace · API key", "API key", "API key 2"])
    #expect(claude.map(\.active) == [true, false, false])
    #expect(options.connection(forHarness: "claude-code")?.connectionId == "z")
    #expect(options.logins.filter { $0.agent == "codex" }.map(\.id) == ["c"])
  }
}
