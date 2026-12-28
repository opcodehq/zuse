import { test } from "node:test";
import assert from "node:assert/strict";
import { allowedCount, allowedSummary, contextCatalogs, keysOf, keySubtitle, limitRows, modelGroups, moveKey, parseMinutes, policyChanged, routingProblem, shownGroups, toggleAll, unlisted, withOverride, type KeyRow } from "./routing";

const context = {
  agentCatalog: { providers: [{ id: "claude-code", name: "Claude Code", models: [{ id: "claude-opus-5", label: "Opus 5" }] }] },
  providerAgentCatalogs: { boxd: { providers: [
    { id: "claude-code", name: "Claude Code", models: [{ id: "claude-opus-5", label: "Opus 5" }, { id: "claude-haiku-5", label: "" }] },
    { id: "codex", name: "Codex", models: [{ id: "gpt-5.5", label: "GPT-5.5" }] }, { id: "grok", name: "Grok", models: [] }] } },
};
test("the picker lists each provider's models once", () => {
  const groups = modelGroups(contextCatalogs(context));
  assert.deepEqual(groups.map(group => [group.provider, group.models.length]), [["claude-code", 2], ["codex", 1]]);
  assert.equal(allowedSummary(groups, []), "Every model");
  assert.equal(allowedSummary(groups, ["claude-opus-5", "gpt-5.5", "custom"]), "Opus 5, GPT-5.5 +1");
  assert.deepEqual(unlisted(groups, ["gpt-5.5", "custom"]), ["custom"]);
  assert.deepEqual(modelGroups([null, undefined, { providers: null }]), []);
});
test("the picker searches providers and models, and a heading toggles its whole group", () => {
  const groups = modelGroups(contextCatalogs(context));
  const found = (query: string, allowed: string[] = []) => shownGroups(groups, allowed, query).map(group => [group.name, group.models.length]);
  assert.deepEqual(found("opus"), [["Claude Code", 1]]);
  assert.deepEqual(found(" CODEX "), [["Codex", 1]]);
  assert.deepEqual(found("", ["custom"]).at(-1), ["Other", 1]);
  assert.deepEqual(toggleAll(["gpt-5.5", "b"], ["a", "b"]), ["gpt-5.5", "b", "a"]);
  assert.deepEqual(toggleAll(["gpt-5.5", "b", "a"], ["a", "b"]), ["gpt-5.5"]);
  assert.equal(allowedCount(groups, []), "All models allowed");
  assert.equal(allowedCount(groups, ["gpt-5.5", "custom"]), "2 of 4 allowed");
});
test("a policy is unsaved only when its models or keys differ", () => {
  const saved = { revision: 3, allowPersonalKeys: true, allowedModels: ["a", "b"] };
  assert.equal(policyChanged(saved, true, ["b", "a"]), false);
  assert.equal(policyChanged(saved, true, ["a"]), true);
  assert.equal(policyChanged(saved, false, ["a", "b"]), true);
});
const key = (connectionId: string, owner: KeyRow["owner"], priority: number, rest: Partial<KeyRow> = {}): KeyRow => ({ connectionId, agent: "claude", owner, priority, allowedModels: [], endpoint: null, protocol: null, ...rest });
test("moving a key rewrites priorities in its own scope", () => {
  const rows = [key("p1", "personal", 0), key("w1", "workspace", 0), key("w2", "workspace", 1, { allowedModels: ["gpt-x"] })];
  const moved = moveKey(rows, "workspace", 1, true)!;
  assert.deepEqual(keysOf(moved.rows, "workspace").map(row => row.connectionId), ["w2", "w1"]);
  assert.deepEqual(moved.writes[0], { connectionId: "w2", scope: "workspace", priority: 0, allowedModels: ["gpt-x"], endpoint: null, protocol: null });
  assert.equal(moved.writes.length, 2);
  assert.equal(moveKey(rows, "personal", 0, true), null);
  // Keys never ordered before all have priority 0; only the second has to be written.
  assert.deepEqual(moveKey([key("a", "workspace", 0), key("b", "workspace", 0)], "workspace", 0, false)!.writes.map(write => [write.connectionId, write.priority]), [["a", 1]]);
});
test("what a key serves", () => {
  assert.equal(keySubtitle(key("a", "workspace", 0)), "Anthropic API key · Every model");
  assert.equal(keySubtitle(key("a", "workspace", 0, { agent: "codex", endpoint: "https://gw.example/v1", allowedModels: ["a", "b", "c"] })), "OpenAI via gw.example · 3 models");
  assert.deepEqual([routingProblem("", ""), routingProblem("https://x", "messages")], [null, null]);
  assert.match(routingProblem("https://x", "")!, /protocol/);
  assert.match(routingProblem("", "messages")!, /gateway URL/);
});
test("limits: an override wins, and people who left stay visible", () => {
  assert.deepEqual([" 8,000 ", "", "-1", "1.5", "10000001"].map(parseMinutes), [8000, null, undefined, undefined, undefined]);
  const limits = { revision: 1, defaultMachineMinutes: 600, overrides: [{ membershipId: "b", machineMinutes: null }, { membershipId: "gone", machineMinutes: 0 }], usage: [{ membershipId: "a", usedMachineMinutes: 600, limited: true }] };
  const rows = limitRows(limits, [{ id: "a", name: "Ada" }, { id: "b", name: "Bo" }]);
  assert.deepEqual(rows.map(row => [row.name, row.limit, row.custom, row.limited]), [["Ada", 600, false, true], ["Bo", null, true, false], ["Former member", 0, true, true]]);
  assert.deepEqual(withOverride(limits, "b", undefined), [{ membershipId: "gone", machineMinutes: 0 }]);
  assert.deepEqual(withOverride(limits, "b", 5).at(-1), { membershipId: "b", machineMinutes: 5 });
});
