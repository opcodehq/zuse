import assert from "node:assert/strict";
import test from "node:test";
import { describeAccess } from "./commandSandboxText";

test("each access level says what holds commands back", () => {
  assert.equal(describeAccess("workspace-write", "zuse", { enabled: true }), "Asks first. Commands are sandboxed.");
  assert.equal(describeAccess("auto", "codex", undefined), "Reviews actions. Sandboxed.");
  assert.equal(describeAccess("danger-full-access", "zuse", { enabled: true }), "No approvals, no sandbox.");
});

test("a sandbox that is off, missing or unknown is never claimed", () => {
  assert.equal(describeAccess("workspace-write", "zuse", { enabled: false }), "Asks first. Sandbox is off.");
  assert.equal(describeAccess("workspace-write", "zuse", { enabled: true, unavailable: "No Landlock." }), "Asks first. Sandbox unavailable.");
  assert.equal(describeAccess("workspace-write", "zuse", undefined), undefined);
  // This computer's setting says nothing about another agent's commands.
  assert.equal(describeAccess("workspace-write", "claude-code", { enabled: true }), "Asks first. No sandbox.");
});
