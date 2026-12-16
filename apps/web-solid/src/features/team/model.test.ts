import { test } from "node:test";
import assert from "node:assert/strict";
import { absorbEmails, canBill, canManage, canRun, expiryLabel, initialWorkspace, roleLabel, validEmail } from "./model";

test("roles", () => {
  assert.deepEqual([canManage("owner"), canManage("admin"), canManage("developer"), canManage(null)], [true, true, false, false]);
  assert.deepEqual([canBill("billing"), canBill("member"), canRun("billing"), canRun("member")], [true, false, false, true]);
  assert.equal(roleLabel("unknown"), "Member");
});
test("pasted lists become chips once, and the last address stays editable", () => {
  assert.deepEqual(absorbEmails([], "a@x.com, b@x.com; A@x.com c", false), { chips: ["a@x.com", "b@x.com"], rest: "c" });
  assert.deepEqual(absorbEmails(["a@x.com"], "Ada <ada@x.com>", true).chips, ["a@x.com", "Ada", "ada@x.com"]);
});
test("addresses", () => {
  assert.deepEqual(["a@x.com", "a@x", "@x.com", "a@.com", "a b@x.com", "a@b@x.com"].map(validEmail), [true, false, false, false, false, false]);
});
test("expiry", () => {
  const now = Date.parse("2026-01-01T00:00:00Z");
  assert.equal(expiryLabel("2026-01-04T00:00:00Z", now), "Expires in 3 days");
  assert.equal(expiryLabel("2026-01-01T00:30:00Z", now), "Expires today");
  assert.equal(expiryLabel("2026-01-02T00:30:00Z", now), "Expires tomorrow");
  assert.equal(expiryLabel("2025-12-31T00:00:00Z", now), null);
  assert.equal(expiryLabel("nonsense", now), null);
});
test("a new session opens the last workspace, then the first team one", () => {
  const rows = [{ id: "personal", legacy: true }, { id: "a" }, { id: "b" }];
  assert.equal(initialWorkspace(rows, "b"), "b");
  assert.equal(initialWorkspace(rows, "gone"), "a");
  assert.equal(initialWorkspace(rows, "personal"), null);
  assert.equal(initialWorkspace([rows[0]!], null), null);
});
