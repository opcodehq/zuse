import assert from "node:assert/strict";
import test from "node:test";
import { describeAccess } from "./commandSandboxText";

test("each access level says what holds commands back", () => {
  assert.equal(describeAccess("workspace-write", "zuse", { enabled: true }), "Commands run in a sandbox.");
  assert.equal(describeAccess("auto", "codex", undefined), "Reviews actions in a sandbox.");
  assert.equal(describeAccess("danger-full-access", "zuse", { enabled: true }), "No approvals and no sandbox.");
});

test("a sandbox that is off, missing or unknown is never claimed", () => {
  assert.equal(describeAccess("workspace-write", "zuse", { enabled: false }), "The sandbox is off.");
  assert.equal(describeAccess("workspace-write", "zuse", { enabled: true, unavailable: "landlock" }), "No sandbox on this computer.");
  assert.equal(describeAccess("workspace-write", "zuse", { enabled: true, intern: true }), "Interns run without a sandbox.");
  for (const level of ["workspace-write", "danger-full-access"] as const) {
    assert.equal(describeAccess(level, "zuse", undefined), undefined);
    // Zuse knows nothing about the limits other agents keep.
    assert.equal(describeAccess(level, "claude-code", { enabled: true }), undefined);
  }
});
