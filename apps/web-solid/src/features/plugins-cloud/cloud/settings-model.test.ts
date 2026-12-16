import { test } from "node:test";
import assert from "node:assert/strict";
import { accountName, accountStatus, authError, renewBlocked, shared } from "./agent-model";
import { manageAccessUrl, nextStep, setupStatus } from "./repository-setup";

const account = { connectionId: "c", agent: "codex", method: "device-code", state: "connected" };

test("accounts", () => {
  assert.equal(accountName({ ...account, accountLabel: " ada@acme.dev " }), "ada@acme.dev");
  assert.equal(accountName({ ...account, method: "api-key" }), "API key");
  assert.equal(accountName(account), "Signed in");
  assert.equal(accountStatus(account).label, "Connected");
  assert.equal(accountStatus({ ...account, credentialUpdate: { state: "authorizing" } }).label, "Verifying");
  assert.equal(accountStatus({ ...account, state: "reconnect-required" }).label, "Signed out");
  assert.equal(accountStatus({ ...account, state: "error" }).label, "Failed");
  assert.equal(shared(account), false);
  assert.equal(shared({ ...account, ownerScope: "workspace" }), true);
  assert.equal(renewBlocked(account, { device: true, credential: false }), null);
  assert.match(renewBlocked({ ...account, method: "api-key" }, { device: true, credential: false })!, /replace/);
  assert.equal(authError("unknown_code"), "Sign-in failed.");
});
test("repository setup", () => {
  assert.equal(setupStatus("connected").action, "Set up with agent");
  assert.equal(setupStatus("failed").action, "Fix with agent");
  assert.equal(setupStatus("ready").action, "Edit setup");
  assert.equal(nextStep(null, false, null), null);
  assert.equal(nextStep(false, false, null), null);
  assert.equal(nextStep(true, true, "acme/api")!.title, "Setup failed for acme/api");
  assert.equal(nextStep(true, true, null)!.title, "Setup failed for your base computer");
  assert.equal(nextStep(true, false, null)!.action, "Set up with agent");
  assert.equal(manageAccessUrl({ installationId: 4, accountLogin: "acme", accountType: "Organization" }), "https://github.com/organizations/acme/settings/installations/4");
  assert.equal(manageAccessUrl({ installationId: 4, accountLogin: "ada", accountType: "User" }), "https://github.com/settings/installations/4");
});
