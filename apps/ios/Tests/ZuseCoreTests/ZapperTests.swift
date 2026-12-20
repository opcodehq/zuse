import Foundation
import Testing

@testable import ZuseCore

/// A `WatchZappers` item exactly as the Rust engine serializes it: explicit nulls for plain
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
    "coordinatorChatId": "zapper-release-7",
    "previousCoordinatorChats": ["zapper-release-0"],
    "workers": [
      {"chatId": "zapper-worker-a1", "deviceId": "mac-studio", "spaceId": "space-zuse",
       "objective": "Fix flaky sync test", "followups": 1},
      {"chatId": "zapper-worker-b2", "deviceId": "mac-studio", "spaceId": "space-zuse",
       "objective": "Draft release notes", "followups": 0, "queuePosition": 1}
    ],
    "decisions": [
      {"id": "d1", "workerChatId": null, "question": "Cut the release today?", "answer": null},
      {"id": "d2", "workerChatId": "zapper-worker-a1", "question": "Skip the slow suite?",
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
      "threads": ["zapper-worker-a1"],
      "pullRequests": [{"url": "https://github.com/acme/zuse/pull/41", "title": "Retry sync"}],
      "activity": [
        {"actor": null, "id": "act-1", "createdAt": 1764100000000, "kind": "created",
         "text": "Created the issue"},
        {"actor": "zapper-release-7", "id": "act-2", "createdAt": 1764103600000,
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

private func decodeSnapshot() throws -> [Zapper] {
  Zapper.snapshot(try JSONDecoder().decode(JSONValue.self, from: Data(snapshotJSON.utf8)))
}

@Test func issueDetailsFillRustDefaultsAndTolerateNewValues() throws {
  let details = try JSONDecoder().decode(
    ZapperIssueDetails.self,
    from: Data(
      #"{"title":"T","description":"","status":"someday","priority":"critical","dueDate":null,"owner":{"type":"thread","chatId":"zapper-worker-x"}}"#
        .utf8))
  #expect(details.status == .backlog && details.priority == .normal)
  #expect(details.labels.isEmpty && details.relations.isEmpty && details.doneCriteria.isEmpty)
  #expect(details.owner == .thread(chatId: "zapper-worker-x"))
  let legacy = try JSONDecoder().decode(
    ZapperIssueDetails.self,
    from: Data(#"{"title":"T","description":"","assigned":true,"dueDate":null}"#.utf8))
  #expect(legacy.owner == nil && legacy.currentOwner == .zapper)
}

@Test func commandEnvelopesMatchTheRustCommandShape() throws {
  let decision = ZapperDecision(id: "d1", question: "Cut the release today?", answer: "Yes")
  let command = ZapperCommand(
    zapperId: "release", expectedRevision: 12, action: .decide(decision), commandId: "cmd-1")
  let payload = try command.payload()
  #expect(payload["commandId"] == .string("cmd-1"))
  #expect(payload["zapperId"] == .string("release"))
  #expect(payload["expectedRevision"] == .number(12))
  #expect(payload["action"]?["type"] == .string("decide"))
  #expect(payload["action"]?["decision"]["answer"] == .string("Yes"))

  let status = try ZapperAction.setStatus(.paused).json()
  #expect(status == .object(["type": .string("setStatus"), "status": .string("paused")]))
  let comment = try ZapperAction.commentIssue(issueId: "i", text: "Keep fixing", replyTo: nil)
    .json()
  guard case .object(let fields) = comment else {
    Issue.record("not an object")
    return
  }
  #expect(Set(fields.keys) == ["type", "issueId", "text"])
  #expect(
    try ZapperAction.freshConversation.json() == .object(["type": .string("freshConversation")]))
  #expect(
    try ZapperAction.writeFile(path: "NOTES.md", content: "x", expectedVersion: 2).json()[
      "expectedVersion"] == .number(2))
  let unpinned = try ZapperCommand(zapperId: "z", expectedRevision: nil, action: .delete).payload()
  #expect(unpinned["expectedRevision"] == nil)
  #expect(ZapperCommand(zapperId: "z", expectedRevision: 1, action: .delete).commandId.count == 36)
}

@Test func mascotsAreStableAndDrawFaces() {
  #expect(ZapperMascots.hash("") == 0x811c_9dc5)
  let seeded = ZapperMascots.defaultAvatar(seed: "")
  #expect(seeded.mascot == ZapperMascots.mascots[Int(UInt32(0x811c_9dc5) % 9)].id)
  #expect(seeded.color == ZapperMascots.colors[Int((UInt32(0x811c_9dc5) >> 8) % 8)].id)
  let (mascot, color) = ZapperMascots.resolve(ZapperAvatar(mascot: "unknown", color: "nope"))
  #expect(mascot.id == "bolt" && color.id == "coral")
  #expect(
    ZapperMascots.steps("M0 -1.5L2 3C1 2 3 4 5 6Z") == [
      .move(CGPoint(x: 0, y: -1.5)), .line(CGPoint(x: 2, y: 3)),
      .curve(CGPoint(x: 1, y: 2), CGPoint(x: 3, y: 4), to: CGPoint(x: 5, y: 6)), .close,
    ])
  for mascot in ZapperMascots.mascots {
    #expect(mascot.awake != mascot.resting)
    #expect(mascot.awake.contains { $0.color == nil })
    for layer in mascot.awake + mascot.resting {
      let commands = layer.path.filter(\.isLetter).count
      #expect(ZapperMascots.steps(layer.path).count == commands, "\(mascot.id)")
    }
  }
}
