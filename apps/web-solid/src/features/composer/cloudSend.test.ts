import assert from "node:assert/strict";
import test from "node:test";
import type { Model } from "./catalog";
import { goalElapsedSeconds, goalPill, onAccount, queueHeader, rowRevision, runSelection, sendIntent, steersInto, filesBack, type SavedConfig } from "./cloudSend";

const models: Model[] = [{ id: "m", label: "M", reasoningLevels: ["low", "high"], options: [{ id: "serviceTier", label: "Tier", defaultChoice: "standard", choices: [{ id: "standard", label: "Standard" }, { id: "fast", label: "Fast" }] }] }];
const selection = { harness: "codex", model: "m", reasoning: "high", modelOptions: {}, sandbox: "danger-full-access" };

test("settings name only what the cloud computer offers", () => {
  const config = { harness: "claude-code", model: "m", sandbox: "read-only", modelOptions: { zuseAgentAccount: "a", zuseClaudeConnection: "direct", serviceTier: "fast", gone: "x" } };
  assert.deepEqual(runSelection(config, models[0])?.modelOptions, { serviceTier: "fast" });
  assert.equal(runSelection(config)?.sandbox, "workspace-write");
  assert.equal(runSelection({ harness: "codex", model: " " }), null);
});

test("a message names the connected account it runs on, and a new one never holds it back", () => {
  const config = { harness: "claude-code", model: "m", modelOptions: { zuseAgentAccount: "connection_b" } };
  assert.deepEqual(runSelection(config, models[0])?.modelOptions, { zuseAgentAccount: "connection_b" });
  assert.deepEqual(onAccount(config, "connection_a"), config, "the pick stays");
  assert.deepEqual(onAccount<SavedConfig>({ harness: "claude-code", model: "m" }, "connection_a").modelOptions, { zuseAgentAccount: "connection_a" });
  assert.equal(steersInto({ ...selection, modelOptions: { zuseAgentAccount: "connection_b" } }, selection, models), true, "the account applies to the next run");
});

test("mid-turn text steers unless files or other settings need their own turn", () => {
  assert.equal(sendIntent(false, 1, true), "run");
  assert.equal(sendIntent(true, 0, false), "join-turn");
  assert.equal(sendIntent(true, 1, false), "queue");
  assert.equal(sendIntent(true, 0, true), "queue");
  // An Intern is always steered: a settings difference or a file never sends its message to the queue.
  assert.deepEqual([sendIntent(true, 0, true, true), sendIntent(true, 1, true, true), sendIntent(false, 0, true, true)], ["join-turn", "join-turn", "run"]);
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
  const active = goalPill({ objective: " Ship\n`it` ", status: "active", startedAt: 100_000 });
  assert.deepEqual(active, { objective: "Ship it", status: "active", state: null, tone: "default", startedAt: 100_000, timeUsedSeconds: null });
  assert.equal(goalElapsedSeconds(active!, 225_000), 125);
  const paused = goalPill({ objective: "Ship", status: "paused", startedAt: 100_000, timeUsedSeconds: 90 });
  assert.deepEqual([paused?.state, paused?.tone], ["Paused", "default"]);
  assert.equal(goalElapsedSeconds(paused!, 999_000), 90);
  const limited = goalPill({ objective: "Ship", status: "usageLimited" });
  assert.deepEqual([limited?.state, limited?.tone], ["Usage limit", "warning"]);
  assert.equal(goalPill({ objective: "Ship", status: "complete" }), null);
  assert.equal(goalPill(null), null);
});

test("a message that comes back keeps the files the cloud holds; a file that is gone is uploaded again or marked expired", () => {
  const asset = (name: string, sizeBytes: number) => ({ assetId: `a-${name}`, originalName: name, mimeType: "image/png", sizeBytes, sha256: "s" });
  const mine = { id: "f1", name: "shot.png", mime: "image/png", size: 3, file: new File(["abc"], "shot.png") };
  const held = [asset("shot.png", 3), asset("theirs.png", 9)];
  // Cancelled: both are named again, the one from another device by its name alone.
  const kept = filesBack(held, [mine], "waiting:", null);
  assert.deepEqual(kept.map(file => [file.id, file.asset?.assetId, file.path, file.expired]), [["f1", "a-shot.png", "waiting:", undefined], ["a-theirs.png", "a-theirs.png", "waiting:", undefined]]);
  // Refused because a file is gone: this device's copy goes up again, the other is shown as expired with the reason.
  const gone = filesBack(held, [mine], "waiting:", "That file is no longer available. (file-missing) Reference: 0123ABCD");
  assert.deepEqual(gone.map(file => [file.name, file.asset, file.expired, file.error]), [["shot.png", undefined, undefined, undefined], ["theirs.png", undefined, true, "That file is no longer available. (file-missing) Reference: 0123ABCD"]]);
  assert.notEqual(gone[0]!.id, "f1", "it goes up again as a new file");
  // The refusal names the one that is gone: the other is still named, with nothing uploaded.
  const named = filesBack(held, [mine], "waiting:", "gone", ["a-theirs.png"]);
  assert.deepEqual(named.map(file => [file.id, file.asset?.assetId, file.expired]), [["f1", "a-shot.png", undefined], ["a-theirs.png", undefined, true]]);
});
