import Foundation
import Testing

@testable import ZuseCore

@Test func chatRetriesKeepDurableIdentitiesAndWorkspacePolicy() throws {
  let request = ChatCreation(
    projectID: "project", providerID: "claude", model: "model",
    permissionMode: "plan", freshWorktree: true)
  let restored = try JSONDecoder().decode(ChatCreation.self, from: JSONEncoder().encode(request))
  #expect(restored.payload == request.payload)
  #expect(restored.payload["operationId"]?.string == request.operationID)
  #expect(restored.payload["workspacePolicy"]?["_tag"].string == "fresh")
  #expect(restored.payload["permissionMode"]?.string == "plan")
  let existing = ChatCreation(
    projectID: "project", providerID: "codex", model: "model", worktreeID: "tree")
  #expect(existing.payload["workspacePolicy"]?["worktreeId"].string == "tree")
  #expect(existing.payload["workspacePolicy"]?["_tag"].string == "existing")
}
