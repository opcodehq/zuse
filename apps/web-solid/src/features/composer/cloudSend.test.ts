import assert from "node:assert/strict";
import test from "node:test";
import type { Model } from "./catalog";
import { goalPill, queueHeader, rowRevision, runSelection, sendIntent, steersInto } from "./cloudSend";

const models: Model[] = [{ id: "m", label: "M", reasoningLevels: ["low", "high"], options: [{ id: "serviceTier", label: "Tier", defaultChoice: "standard", choices: [{ id: "standard", label: "Standard" }, { id: "fast", label: "Fast" }] }] }];
const selection = { harness: "codex", model: "m", reasoning: "high", modelOptions: {}, sandbox: "danger-full-access" };

test("settings name only what the cloud computer offers", () => {
  const config = { harness: "claude-code", model: "m", sandbox: "read-only", modelOptions: { zuseAgentAccount: "a", zuseClaudeConnection: "direct", serviceTier: "fast", gone: "x" } };
  assert.deepEqual(runSelection(config, models[0])?.modelOptions, { serviceTier: "fast" });
  assert.equal(runSelection(config)?.sandbox, "workspace-write");
  assert.equal(runSelection({ harness: "codex", model: " " }), null);
});

test("mid-turn text steers unless files or other settings need their own turn", () => {
  assert.equal(sendIntent(false, 1, true), "run");
  assert.equal(sendIntent(true, 0, false), "join-turn");
  assert.equal(sendIntent(true, 1, false), "queue");
  assert.equal(sendIntent(true, 0, true), "queue");
  const running = { ...selection, reasoning: null };
  assert.equal(steersInto(selection, running, models), true, "an omitted reasoning is the default");
  assert.equal(steersInto({ ...selection, modelOptions: { serviceTier: "standard" } }, running, models), true);
  assert.equal(steersInto({ ...selection, modelOptions: { serviceTier: "fast" } }, running, models), false);
  assert.equal(steersInto({ ...selection, sandbox: "auto" }, running, models), true, "access applies to the next run");
  assert.equal(steersInto({ ...selection, reasoning: "low" }, running, models), false);
});

test("queue rows carry the revision they were read at", () => {
  assert.deepEqual(rowRevision({ revision: 4 }), { revision: 4 });
  assert.deepEqual(rowRevision({}), {});
  assert.deepEqual(rowRevision(undefined), {});
});

test("the queue says what it waits for", () => {
  assert.equal(queueHeader({ degraded: false, paused: false, error: "workspace_plan_required" }), "Waiting: this workspace needs a paid plan");
  assert.equal(queueHeader({ degraded: false, paused: false, error: "cloud_task_queue_computer_asleep" }), "Queued", "a sleeping computer wakes for it");
  assert.equal(queueHeader({ degraded: false, paused: true, error: "workspace_plan_required" }), "Queue paused");
  assert.equal(queueHeader({ degraded: true, paused: true, error: null }), "Waiting for connection");
  assert.equal(queueHeader({ degraded: false, paused: false, error: "other" }), "Queued");
});

test("a goal shows until it is complete", () => {
  assert.deepEqual(goalPill({ objective: " Ship ", status: "active" }), { title: "Goal", objective: "Ship" });
  assert.equal(goalPill({ objective: "Ship", status: "usageLimited" })?.title, "Goal · usage limit");
  assert.equal(goalPill({ objective: "Ship", status: "complete" }), null);
  assert.equal(goalPill(null), null);
});
