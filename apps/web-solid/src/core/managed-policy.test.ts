import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { flush } from "solid-js";
import { accessAllowed, agentAllowed, clampAccess, managedOff, type Rules, setManagedPolicy } from "./managed-policy";

const apply = (rules: Rules) => {
  setManagedPolicy({ state: "applied", source: "/etc/zuse/policy.json", rules });
  flush();
};
afterEach(() => { setManagedPolicy(null); flush(); });

test("no policy allows everything", () => {
  assert.equal(agentAllowed("codex"), true);
  assert.equal(clampAccess("danger-full-access"), "danger-full-access");
  assert.equal(managedOff("sharing"), false);
});

test("agents people added count as custom, and the proxy as Claude Code", () => {
  apply({ allowedAgents: ["claude-code"] });
  assert.deepEqual(["claude-code", "cliproxyapi", "codex", "acp-mine"].map(agentAllowed), [true, true, false, false]);
  apply({ allowedAgents: ["custom"] });
  assert.equal(agentAllowed("acp-mine"), true);
});

test("access stops at the highest level allowed", () => {
  apply({ maxAccess: "auto", blocked: ["sharing"] });
  assert.equal(clampAccess("danger-full-access"), "auto");
  assert.equal(clampAccess("workspace-write"), "workspace-write");
  assert.equal(accessAllowed("danger-full-access"), false);
  assert.equal(managedOff("sharing"), true);
});
