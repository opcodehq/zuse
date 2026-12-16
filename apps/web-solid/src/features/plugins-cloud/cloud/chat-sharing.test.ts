import assert from "node:assert/strict";
import test from "node:test";
import { chatLink, matchingPeople, policyOf, readSharing, sharingError, sharingUpdate, UNREADABLE, viewOnlyNote, withGrant, WORKSPACE_CHANGED, writeShared, type Sharing } from "./chat-sharing";

const data: Sharing = { workspaceId: "ws", revision: 3, audience: "private", permission: "view", grants: [{ membershipId: "m1", permission: "view", displayName: "Ada" }], candidates: [{ membershipId: "m2", displayName: "Grace", email: "grace@example.com" }], canManage: true };

test("a change keeps everyone else and repeats under the same key", () => {
  const added = withGrant(policyOf(data), "m2", "view");
  assert.deepEqual(added.grants, [{ membershipId: "m1", permission: "view" }, { membershipId: "m2", permission: "view" }]);
  assert.equal(sharingUpdate(data, added).idempotencyKey, sharingUpdate(data, withGrant(policyOf(data), "m2", "view")).idempotencyKey);
  assert.notEqual(sharingUpdate(data, added).idempotencyKey, sharingUpdate({ ...data, revision: 4 }, added).idempotencyKey);
  assert.match(sharingUpdate(data, added).idempotencyKey, /^chat-sharing:ws:3:[0-9a-f]{16}$/);
  assert.deepEqual(withGrant(added, "m1", null).grants.map(row => row.membershipId), ["m2"]);
  assert.equal(withGrant(added, "m1", "edit").grants[0]!.permission, "edit");
});
test("the write warning follows every way to write", () => {
  assert.equal(writeShared(data), false);
  assert.equal(writeShared({ ...data, permission: "edit" }), false);
  assert.equal(writeShared({ ...data, permission: "edit", audience: "organization" }), true);
  assert.equal(writeShared({ ...data, grants: [{ membershipId: "m", permission: "edit" }] }), true);
});
test("replies for another chat or without a policy are refused", () => {
  assert.equal(readSharing(data, "other"), WORKSPACE_CHANGED);
  assert.equal(readSharing({ workspaceId: "ws" }, "ws"), UNREADABLE);
  assert.equal(typeof readSharing(data, "ws"), "object");
});
test("people, links, errors and the read-only note", () => {
  assert.equal(matchingPeople(data, "GRACE@")[0]?.membershipId, "m2");
  assert.deepEqual(matchingPeople(data, " "), []);
  assert.equal(chatLink("a/b", "ws"), "zuse://open/chat/a%2Fb?workspace=ws");
  assert.equal(sharingError("x chat_sharing_forbidden"), "Only the person who started this chat can change who has access.");
  assert.equal(viewOnlyNote({ shared: true, yourPermission: "view", creatorDisplayName: "Ada" }), "View only. Ada shared this chat with you.");
  assert.equal(viewOnlyNote({ shared: true, yourPermission: "edit" }), null);
});
