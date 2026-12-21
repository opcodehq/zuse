import assert from "node:assert/strict";
import { test } from "node:test";
import { accountReply, outputPath, previewSleeping, recipientIds, safeLink, visibilityChangedBy } from "./cloud-outputs";
import type { Publication } from "./types";

const alice = { accountId: "alice", organizationId: "team" };

test("account replies cannot cross an account or organization switch", () => {
  assert.equal(accountReply({ ...alice, data: { publications: [] } }, alice, { accountId: "alice", organizationId: "other" }), null);
  assert.throws(() => accountReply({ accountId: "someone-else", organizationId: "team", data: {} }, alice, alice), /did not match/);
  assert.throws(() => accountReply(alice, alice, alice), /did not match/);
  assert.deepEqual(accountReply({ ...alice, data: { visibility: "public" } }, alice, alice), { visibility: "public" });
});

test("publishing requires an explicit output path and opened links use HTTPS", () => {
  for (const path of ["", ".", "/etc/passwd", "../secret", "dist/../secret", "dist//index.html", "dist\\secret"]) assert.throws(() => outputPath(path));
  assert.equal(outputPath(" reports/quarter one.pdf "), "reports/quarter one.pdf");
  for (const url of ["javascript:alert(1)", "http://site.example", "https://user:password@site.example"]) assert.throws(() => safeLink(url));
  assert.equal(safeLink("https://site.example/report.pdf"), "https://site.example/report.pdf");
});

test("recipient lists are deduplicated account IDs", () => {
  assert.deepEqual(recipientIds("bob, carol, bob"), ["bob", "carol"]);
  assert.deepEqual(recipientIds(""), []);
  assert.throws(() => recipientIds("account@example.com"), /account IDs/);
});

test("sleeping workspace metadata overrides its last running preview snapshot", () => {
  assert.equal(previewSleeping("paused", "ready"), true);
  assert.equal(previewSleeping("running", "sleeping"), true);
  assert.equal(previewSleeping("running", "ready"), false);
});

test("a publication says who made it public or private", () => {
  const row = (visibility: "private" | "public", visibilityChangedBy?: Publication["visibilityChangedBy"]): Publication =>
    ({ id: "p", name: "Site", url: "https://p.example/", visibility, state: "active", revision: 3, visibilityChangedBy });
  assert.equal(visibilityChangedBy(row("private")), null);
  assert.equal(visibilityChangedBy(row("public", { kind: "computer", id: "computer-1", name: "Captain", at: 1 })), "Made public by Captain");
  assert.equal(visibilityChangedBy(row("private", { kind: "computer", id: "computer-1", at: 1 })), "Made private by the agent on its computer");
  assert.equal(visibilityChangedBy(row("public", { kind: "person", id: "user-1", at: 1 })), "Made public by an account admin");
});
