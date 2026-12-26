import Foundation
import Testing

@testable import ZuseCore

/// A `WatchInterns` item exactly as the Rust engine serializes it: explicit nulls for plain
/// `Option` fields, omitted `avatar`/`avatarImage`/`queuePosition`/`owner`/`parent`/`replyTo`.
private let snapshotJSON = #"""
  [{
    "id": "release",
    "revision": 12,
    "activityRevision": 4,
    "config": {
      "name": "Release lead",
      "purpose": "Ship the 2.4 release and keep main green.",
      "homeDeviceId": "mac-studio",
      "repositories": [{"deviceId": "mac-studio", "spaceId": "space-zuse"}],
      "coordinatorModel": {"harness": "claude-code", "model": null},
      "workerDeviceId": "mac-studio",
      "maxConcurrentWorkers": 2,
      "maxFollowups": 3,
      "avatar": {"mascot": "hex", "color": "pink"}
    },
    "status": "active",
    "coordinatorChatId": "intern-release-7",
    "previousCoordinatorChats": ["intern-release-0"],
    "workers": [
      {"chatId": "intern-worker-a1", "deviceId": "mac-studio", "spaceId": "space-zuse",
       "objective": "Fix flaky sync test", "followups": 1},
      {"chatId": "intern-worker-b2", "deviceId": "mac-studio", "spaceId": "space-zuse",
       "objective": "Draft release notes", "followups": 0, "queuePosition": 1}
    ],
    "decisions": [
      {"id": "d1", "workerChatId": null, "question": "Cut the release today?", "answer": null},
      {"id": "d2", "workerChatId": "intern-worker-a1", "question": "Skip the slow suite?",
       "answer": "No"}
    ],
    "issues": [{
      "id": "issue-1", "number": 3,
      "details": {
        "title": "Sync test flakes on CI", "description": "Fails 1 in 5 runs.",
        "status": "needsYou", "priority": "urgent", "assigned": false, "dueDate": "2026-12-01",
        "labels": ["ci"], "relations": [], "owner": {"type": "user"},
        "doneCriteria": "Ten green runs in a row.", "outOfScope": ""
      },
      "createdAt": 1764100000000, "updatedAt": 1764103600000,
      "threads": ["intern-worker-a1"],
      "pullRequests": [{"url": "https://github.com/acme/zuse/pull/41", "title": "Retry sync"}],
      "activity": [
        {"actor": null, "id": "act-1", "createdAt": 1764100000000, "kind": "created",
         "text": "Created the issue"},
        {"actor": "intern-release-7", "id": "act-2", "createdAt": 1764103600000,
         "kind": "question", "text": "Quarantine the test or keep fixing?"}
      ]
    }]
  }, {
    "id": "legacy",
    "revision": 1,
    "config": {
      "name": "Older", "purpose": "", "homeDeviceId": "d", "repositories": [],
      "coordinatorModel": {"harness": "codex", "model": "gpt"}, "workerDeviceId": "d",
      "maxConcurrentWorkers": 1, "maxFollowups": 0
    },
    "status": "paused",
    "coordinatorChatId": "zot-legacy-0",
    "previousCoordinatorChats": [],
    "workers": [],
    "decisions": []
  }, {
    "id": "broken", "revision": "not a number"
  }]
  """#

private func decodeSnapshot() throws -> [Intern] {
  Intern.snapshot(try JSONDecoder().decode(JSONValue.self, from: Data(snapshotJSON.utf8)))
}

@Test func issueDetailsFillRustDefaultsAndTolerateNewValues() throws {
  let details = try JSONDecoder().decode(
    InternIssueDetails.self,
    from: Data(
      #"{"title":"T","description":"","status":"someday","priority":"critical","dueDate":null,"owner":{"type":"thread","chatId":"intern-worker-x"}}"#
        .utf8))
  #expect(details.status == .backlog && details.priority == .normal)
  #expect(details.labels.isEmpty && details.relations.isEmpty && details.doneCriteria.isEmpty)
  #expect(details.owner == .thread(chatId: "intern-worker-x"))
  let legacy = try JSONDecoder().decode(
    InternIssueDetails.self,
    from: Data(#"{"title":"T","description":"","assigned":true,"dueDate":null}"#.utf8))
  #expect(legacy.owner == nil && legacy.currentOwner == .intern)
}

@Test func commandEnvelopesMatchTheRustCommandShape() throws {
  let decision = InternDecision(id: "d1", question: "Cut the release today?", answer: "Yes")
  let command = InternCommand(
    internId: "release", expectedRevision: 12, action: .decide(decision), commandId: "cmd-1")
  let payload = try command.payload()
  #expect(payload["commandId"] == .string("cmd-1"))
  // Sent under the pre-rename field so engines from before the rename read it too.
  #expect(payload["zapperId"] == .string("release"))
  #expect(payload["internId"] == nil)
  #expect(payload["expectedRevision"] == .number(12))
  #expect(payload["action"]?["type"] == .string("decide"))
  #expect(payload["action"]?["decision"]["answer"] == .string("Yes"))

  let status = try InternAction.setStatus(.paused).json()
  #expect(status == .object(["type": .string("setStatus"), "status": .string("paused")]))
  let comment = try InternAction.commentIssue(issueId: "i", text: "Keep fixing", replyTo: nil)
    .json()
  guard case .object(let fields) = comment else {
    Issue.record("not an object")
    return
  }
  #expect(Set(fields.keys) == ["type", "issueId", "text"])
  #expect(
    try InternAction.freshConversation.json() == .object(["type": .string("freshConversation")]))
  #expect(
    try InternAction.writeFile(path: "NOTES.md", content: "x", expectedVersion: 2).json()[
      "expectedVersion"] == .number(2))
  // As the desktop asks, so a new Intern speaks first. No other command does.
  let draft = InternDraft(name: "Ops", projectID: "space-1", harness: "codex")
  let creation = try #require(draft.command(homeDeviceID: "home", repositoryDeviceID: ""))
  #expect(try creation.payload()["introduce"] == .bool(true))
  #expect(payload["introduce"] == nil)
  let unpinned = try InternCommand(internId: "z", expectedRevision: nil, action: .delete).payload()
  #expect(unpinned["expectedRevision"] == nil)
  #expect(InternCommand(internId: "z", expectedRevision: 1, action: .delete).commandId.count == 36)
}

@Test func readsAndWritesPreRenameWireNames() throws {
  let owner = try JSONDecoder().decode(
    InternIssueOwner.self, from: Data(#"{"type":"zapper"}"#.utf8))
  #expect(owner == .intern)
  let current = try JSONDecoder().decode(
    InternIssueOwner.self, from: Data(#"{"type":"intern"}"#.utf8))
  #expect(current == .intern)
  let written = try JSONSerialization.jsonObject(with: JSONEncoder().encode(InternIssueOwner.intern))
  #expect((written as? [String: String])?["type"] == "zapper")
  let event = try JSONDecoder().decode(
    InternEvent.self,
    from: Data(
      #"{"id":"e","zapperId":"z","workerChatId":"","kind":"settled","summary":"","acknowledged":false}"#
        .utf8))
  #expect(event.internId == "z")
  #expect(InternProtocol.capabilities.contains("zappers.v1"))
  #expect(InternProtocol.coordinatorPrefixes.contains("zapper-"))
  #expect(InternProtocol.workerPrefixes.contains("zapper-worker-"))
}

@Test func mascotsAreStableAndDrawFaces() {
  #expect(InternMascots.hash("") == 0x811c_9dc5)
  let seeded = InternMascots.defaultAvatar(seed: "")
  #expect(seeded.mascot == InternMascots.mascots[Int(UInt32(0x811c_9dc5) % 9)].id)
  #expect(seeded.color == InternMascots.colors[Int((UInt32(0x811c_9dc5) >> 8) % 8)].id)
  let (mascot, color) = InternMascots.resolve(InternAvatar(mascot: "unknown", color: "nope"))
  #expect(mascot.id == "bolt" && color.id == "coral")
  #expect(
    InternMascots.steps("M0 -1.5L2 3C1 2 3 4 5 6Z") == [
      .move(CGPoint(x: 0, y: -1.5)), .line(CGPoint(x: 2, y: 3)),
      .curve(CGPoint(x: 1, y: 2), CGPoint(x: 3, y: 4), to: CGPoint(x: 5, y: 6)), .close,
    ])
  for mascot in InternMascots.mascots {
    #expect(mascot.awake != mascot.resting)
    #expect(mascot.awake.contains { $0.color == nil })
    for layer in mascot.awake + mascot.resting {
      let commands = layer.path.filter(\.isLetter).count
      #expect(InternMascots.steps(layer.path).count == commands, "\(mascot.id)")
    }
  }
}

/// An Intern's conversations stay out of project lists by their ids alone, so they never land
/// under "No project" while the computer hosting the Intern is offline or still loading.
@Test func internConversationsStayOutOfProjectsWithoutASnapshot() {
  for id in [
    "intern-abc-0", "zapper-dc3bacaa-ea87-4cc0-a40c-94a7c7b8d387-0", "zot-f91804b1-0",
    "intern-worker-1", "zapper-worker-2", "zot-worker-3",
  ] {
    #expect(InternMembership.keepsChat(id, members: []), "\(id)")
  }
  #expect(InternMembership.keepsChat("session", threadId: "zot-f91804b1-0", members: []))
  #expect(InternMembership.keepsChat("side", parentChatId: "zapper-x-0", members: []))
  #expect(InternMembership.keepsChat("adopted", members: ["adopted"]))
  #expect(!InternMembership.keepsChat("bb357bf3-d113-4ac8-bb50-24601abe1805", members: []))
}
