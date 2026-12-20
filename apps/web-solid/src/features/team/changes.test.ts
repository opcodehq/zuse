import { test } from "node:test";
import assert from "node:assert/strict";
import { aRole, assignableRoles, billingDetails, canEditMember, confirmed, deletion, friendly, hue, initials, memberName, roleChange } from "./changes";

test("only owners make or change owners, and nobody changes themselves", () => {
  const member = (id: string, role: string) => ({ id, role });
  assert.deepEqual(assignableRoles("admin"), ["member", "developer", "admin", "billing"]);
  assert.equal(assignableRoles("owner").at(-1), "owner");
  assert.equal(canEditMember("admin", member("a", "owner"), "me"), false);
  assert.equal(canEditMember("admin", member("a", "admin"), "me"), true);
  assert.equal(canEditMember("owner", member("a", "owner"), "me"), true);
  assert.equal(canEditMember("owner", member("me", "owner"), "me"), false);
  assert.equal(canEditMember("developer", member("a", "member"), "me"), false);
});
test("names fall back from the server's placeholder to the email", () => {
  assert.equal(memberName({ displayName: "Member", email: "a@x.com" }), "a@x.com");
  assert.equal(memberName({ displayName: "Ada" }), "Ada");
  assert.equal(memberName({}), "Workspace member");
});
test("a role change reads naturally", () => {
  const change = roleChange({ id: "m", role: "member" }, "Ada", "admin");
  assert.equal(change.title, "Make Ada an Admin?");
  assert.equal(change.message, "Admins: manages members, connections and settings.");
  assert.deepEqual(change.body, { membershipId: "m", role: "admin" });
  assert.equal(aRole("billing"), "a Billing");
});
test("seat prices show only when seats are billed", () => {
  assert.deepEqual(billingDetails({ seatBilling: false }), []);
  assert.deepEqual(
    billingDetails({ seatBilling: true, billableMembers: 3, amountDueCents: 1250, currency: "usd", agreement: { priceMicros: 40_000_000, seatPriceMicros: 10_000_000, interval: "month" } }),
    ["Billable members after this change: 3", "Due now: $12.50 USD", "New recurring total: $70.00/month"],
  );
});
test("deleting needs the workspace's name", () => {
  const change = deletion("org", "Acme", { retainedResources: 1, nativeChats: 2, teammates: 3, pendingInvitations: 1, activeSubscription: true }, "key");
  assert.deepEqual([confirmed(change, "acme"), confirmed(change, " Acme ")], [false, true]);
  assert.match(change.details[0]!, /1 cloud computer and 2 workspace chats/);
  assert.match(change.details[1]!, /3 teammates will lose access and 1 pending invitation will be cancelled/);
  assert.match(change.details[1]!, /personal AI subscriptions are not affected/);
  assert.match(change.details[2]!, /active workspace subscription will be cancelled/);
  assert.equal(change.body.confirmWorkspaceId, "org");
});
test("transport failures become something to act on", () => {
  assert.match(friendly("Cloud service is unavailable (503)"), /didn't answer/);
  assert.equal(friendly(" Keep at least one owner in this workspace. "), "Keep at least one owner in this workspace.");
});
test("monograms", () => {
  assert.deepEqual(["Ada Lovelace", "acme", "", "grace@x.com"].map(initials), ["AL", "AC", "?", "GX"]);
  assert.equal(hue("org"), hue("org"));
});
