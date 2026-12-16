import assert from "node:assert/strict";
import { test } from "node:test";
import type { Zapper, ZapperConfig } from "@/core/zapper-types";
import type { Offer } from "@/features/composer/cloudLaunch";
import { computerStatus, coordinatorFor, createBody, defaultModel, launchModels, launchRefusal, mergeZappers, needsCount, overviewStatus, type ComputerRow } from "./cloud-model";

const config: ZapperConfig = { name: " Release ", purpose: "", homeDeviceId: "", workerDeviceId: "", repositories: [], coordinatorModel: { harness: "codex", model: null }, maxConcurrentWorkers: 32, maxFollowups: 3 };
const zapper = (revision: number, over: Partial<Zapper> = {}): Zapper => ({ id: "z", revision, activityRevision: 0, config, status: "active", coordinatorChatId: "c", previousCoordinatorChats: [], workers: [], decisions: [], issues: [], ...over });
const computer = (state = "running", desiredState = "running"): ComputerRow => ({ zapperId: "z", workspace: { workspaceId: "w", state, desiredState }, launch: { commandId: "zapper-launch-z", zapperId: "z", expectedRevision: null, action: { type: "create", config } } });
const offers = [
  { id: "zuse:credits", agent: "zuse", name: "Zuse", payer: { kind: "credits" }, models: [{ id: "managed/z-ai/glm-5.3" }] },
  { id: "claude-code:1", agent: "claude-code", name: "Claude Code", payer: { kind: "connection", connectionId: "c1" }, models: [{ id: "haiku" }, { id: "opus", label: "Opus" }], defaultModel: "opus" },
  { id: "codex", agent: "codex", name: "Codex", payer: { kind: "connectRequired" }, models: [{ id: "gpt" }] },
  { id: "grok:legacy", agent: "grok", name: "Grok", payer: { kind: "connection", connectionId: null }, models: [{ id: "grok-4" }], defaultModel: "grok-4" },
] as unknown as Offer[];
const issue = (status: string) => ({ id: status, number: 1, createdAt: 0, updatedAt: 0, threads: [], pullRequests: [], activity: [], details: { title: "", description: "", status, priority: "normal", assigned: false, dueDate: null, labels: [], relations: [] } }) as Zapper["issues"][number];

test("reads a computer's state the way desktop does", () => {
  assert.equal(computerStatus({ state: "running", desiredState: "deleted" }), null);
  assert.equal(computerStatus({ state: "archiving", desiredState: "running" }), null);
  assert.equal(computerStatus({ state: "failed", desiredState: "running" }), "failed");
  assert.equal(computerStatus({ state: "pausing", desiredState: "running" }), "asleep");
  assert.equal(computerStatus({ state: "ready", desiredState: "running" }), "running");
  assert.equal(computerStatus({ state: "allocating", desiredState: "running" }), "starting");
});

test("shows the launch until the computer publishes, then only moves forward", () => {
  const waiting = mergeZappers([], [computer("allocating")], { w: [] });
  assert.equal(waiting[0]!.placeholder, true);
  assert.equal(waiting[0]!.zapper.coordinatorChatId, "");
  const live = mergeZappers(waiting, [computer()], { w: [{ zapper: zapper(4), threads: { t: { workspaceId: "w2", sessionId: "s" } } }] });
  assert.equal(live[0]!.placeholder, false);
  assert.equal(live[0]!.threads.t!.workspaceId, "w2");
  assert.equal(mergeZappers(live, [computer()], { w: [{ zapper: zapper(3) }] })[0]!.zapper.revision, 4);
  const unread = mergeZappers(live, [computer("paused")], { w: null });
  assert.deepEqual([unread[0]!.zapper.revision, unread[0]!.status], [4, "asleep"]);
  assert.deepEqual(mergeZappers(live, [computer("deleting", "deleted")], {}), []);
  assert.deepEqual(mergeZappers(live, [], {}), []);
});

test("names the harness that runs the computer's model", () => {
  assert.deepEqual(coordinatorFor("claude", "opus"), { harness: "claude-code", model: "opus" });
  assert.deepEqual(coordinatorFor("codex", "chatgpt/gpt-5.5"), { harness: "zuse", model: "chatgpt/gpt-5.5" });
  assert.deepEqual(coordinatorFor("grok", "supergrok/4"), { harness: "zuse", model: "supergrok/4" });
  assert.deepEqual(coordinatorFor("zuse", "managed/z-ai/glm-5.3"), { harness: "zuse", model: "managed/z-ai/glm-5.3" });
});

test("never defaults to credits or an unconnected agent", () => {
  const rows = launchModels(offers);
  assert.deepEqual(rows.map(r => r.model), ["managed/z-ai/glm-5.3", "haiku", "opus"]);
  assert.equal(defaultModel(rows)!.model, "opus");
  assert.equal(defaultModel(launchModels(offers.slice(0, 1))), null);
  assert.match(launchRefusal(offers.slice(0, 1), null)!, /^Choose a credit model/);
  assert.match(launchRefusal(offers.slice(2), null)!, /^Connect Claude or Codex/);
});

test("seals the Zapper into its computer's launch", () => {
  const body = createBody("z", { ...config, autoMemory: true, weeklyReview: false }, { projectId: "p", providerId: "old", defaultBranch: "trunk" }, "boxd", defaultModel(launchModels(offers))!);
  assert.deepEqual(body, {
    projectId: "p", providerId: "boxd", baseRef: "trunk", agent: "claude-code", model: "opus", agentConnectionId: "c1", runtimeMode: "approval-required",
    initialMessageDelivery: "server-admitted-v2", idempotencyKey: "zapper:z", firstMessage: null, purpose: "zapper",
    zapper: { commandId: "zapper-launch-z", zapperId: "z", expectedRevision: null, action: { type: "create", config: { ...config, name: "Release", coordinatorModel: { harness: "claude-code", model: "opus" } } } },
  });
  const credit = createBody("z", { ...config, autoMemory: false, weeklyReview: true }, { projectId: "p", providerId: "old" }, null, launchModels(offers)[0]!);
  assert.equal("agentConnectionId" in credit, false);
  assert.equal(credit.providerId, "old");
  const sealed = (credit.zapper as { action: { config: ZapperConfig } }).action.config;
  assert.deepEqual([sealed.autoMemory, sealed.weeklyReview], [false, true]);
});

test("puts the computer on the status line", () => {
  assert.deepEqual(overviewStatus(zapper(1), 0, "Active", null), { text: "Active", danger: false });
  assert.deepEqual(overviewStatus(zapper(1), 0, "Active", "failed"), { text: "Computer failed to start", danger: true });
  assert.equal(overviewStatus(zapper(1, { status: "paused" }), 2, "Paused", "asleep").text, "Paused · Computer asleep");
  assert.equal(overviewStatus(zapper(1, { issues: [issue("done"), issue("todo"), issue("canceled")] }), 1, "Active", "running").text, "1 thread working · Computer running · 1 of 2 done");
});

test("counts what waits for the person", () => {
  assert.equal(needsCount(zapper(1, { decisions: [{ id: "a", workerChatId: null, question: "", answer: null }, { id: "b", workerChatId: null, question: "", answer: "yes" }], issues: [issue("needsYou")] })), 2);
});
