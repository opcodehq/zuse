import assert from "node:assert/strict";
import test from "node:test";
import type { Model } from "./catalog";
import { goalPill, queueHeader, queueParams, readSendError, rowRevision, runParams, runSelection, sendKind, steerParams, steersInto, taskCommandRequest } from "./cloudSend";

const models: Model[] = [{ id: "m", label: "M", reasoningLevels: ["low", "high"], options: [{ id: "serviceTier", label: "Tier", defaultChoice: "standard", choices: [{ id: "standard", label: "Standard" }, { id: "fast", label: "Fast" }] }] }];
const id = { chatId: "chat", commandId: "command", messageId: "message" };
const selection = { harness: "codex", model: "m", reasoning: "high", modelOptions: {}, sandbox: "danger-full-access" };

test("a follow-up runs in the task, never at the computer's absolute path", () => {
  const request = runParams(id, "next", selection).command.request;
  assert.equal(request.cwd, ".");
  assert.equal(request.resume, null);
  assert.equal(request.autoApprove, true);
  assert.equal("plan" in request, false);
  assert.equal(runParams(id, "next", selection).wake, "explicit-resume");
});

test("a queued message keeps the settings picked for it, under one identity", () => {
  const params = queueParams(id, "later", selection, ["/data/uploads/1-a.png"]);
  assert.deepEqual(params.runSelection, selection);
  assert.equal(params.queueId, params.commandId);
  assert.equal(params.holdForTurnEnd, true);
  assert.deepEqual(steerParams(id, "also").command, { kind: "steer", prompt: "also", messageId: "message" });
});

test("settings name only what the cloud computer offers", () => {
  const config = { harness: "claude-code", model: "m", sandbox: "read-only", modelOptions: { zuseAgentAccount: "a", zuseClaudeConnection: "direct", serviceTier: "fast", gone: "x" } };
  assert.deepEqual(runSelection(config, models[0])?.modelOptions, { serviceTier: "fast" });
  assert.equal(runSelection(config)?.sandbox, "workspace-write");
  assert.equal(runSelection({ harness: "codex", model: " " }), null);
});

test("mid-turn text steers unless files or other settings need their own turn", () => {
  assert.equal(sendKind(false, 1, true), "run");
  assert.equal(sendKind(true, 0, false), "steer");
  assert.equal(sendKind(true, 1, false), "queue");
  assert.equal(sendKind(true, 0, true), "queue");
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
  assert.equal(queueHeader({ degraded: false, paused: false, error: "cloud_task_queue_computer_asleep" }), "Waiting: sends when the computer wakes");
  assert.equal(queueHeader({ degraded: false, paused: true, error: "workspace_plan_required" }), "Queue paused");
  assert.equal(queueHeader({ degraded: true, paused: true, error: null }), "Waiting for connection");
  assert.equal(queueHeader({ degraded: false, paused: false, error: "other" }), "Queued");
  assert.equal(queueHeader({ degraded: false, paused: false, error: null, overBudget: true }), "Waiting: budget reached");
  assert.equal(queueHeader({ degraded: false, paused: true, error: null, overBudget: true }), "Queue paused");
});

test("server refusals lose their machine prefixes", () => {
  assert.deepEqual(readSendError("capability error: cloud_task_rejected:Pick another model."), { kind: "rejected", message: "Pick another model." });
  assert.equal(readSendError("capability error: cloud_task_unknown_outcome:review-required").kind, "review");
  assert.equal(readSendError("capability error: cloud_task_unreachable").kind, "unreachable");
  assert.equal(readSendError("Reconnected.", true).kind, "unreachable");
  assert.deepEqual(readSendError("Nope"), { kind: "other", message: "Nope" });
});

test("a goal shows until it is complete", () => {
  assert.deepEqual(goalPill({ objective: " Ship ", status: "active" }), { title: "Goal", objective: "Ship" });
  assert.equal(goalPill({ objective: "Ship", status: "usageLimited" })?.title, "Goal · usage limit");
  assert.equal(goalPill({ objective: "Ship", status: "complete" }), null);
  assert.equal(goalPill(null), null);
});

test("typed taskCommandRequest builds direct server-admitted run, steer, and queue payloads", () => {
  const asset = { assetId: "asset-1", originalName: "pic.png" };
  const encoded = Buffer.from(JSON.stringify(asset)).toString("base64url");
  const refs = [`cloud-asset://${encoded}/pic.png`, "/data/uploads/1-a.png"];

  type RunReq = {
    commandId: string;
    sessionId: string;
    wake: string;
    action: {
      type: string;
      attachments: unknown[];
      payload: { request: { attachments: string[] } };
    };
  };
  const run = taskCommandRequest(id, "run", "hi", "hi", selection, refs) as unknown as RunReq;
  assert.equal(run.commandId, "command");
  assert.equal(run.sessionId, "chat");
  assert.equal(run.wake, "explicit-resume");
  assert.equal(run.action.type, "submit");
  assert.deepEqual(run.action.attachments, [asset]);
  assert.deepEqual(run.action.payload.request.attachments, ["/data/uploads/1-a.png"]);

  type QueueReq = {
    wake: string;
    action: {
      type: string;
      input: {
        runSelection: typeof selection;
        attachments: unknown[];
        computerFiles: string[];
      };
    };
  };
  const queued = taskCommandRequest(id, "queue", "later", "later", selection, refs) as unknown as QueueReq;
  assert.equal(queued.wake, "preserve-sleep");
  assert.equal(queued.action.type, "queue");
  assert.deepEqual(queued.action.input.runSelection, selection);
  assert.deepEqual(queued.action.input.attachments, [asset]);
  assert.deepEqual(queued.action.input.computerFiles, ["/data/uploads/1-a.png"]);

  type SteerReq = {
    action: {
      type: string;
      payload: { kind: string; prompt: string; messageId: string };
    };
  };
  const steer = taskCommandRequest(id, "steer", "nudge", "nudge", selection, []) as unknown as SteerReq;
  assert.equal(steer.action.type, "submit");
  assert.deepEqual(steer.action.payload, { kind: "steer", prompt: "nudge", messageId: "message" });
});
