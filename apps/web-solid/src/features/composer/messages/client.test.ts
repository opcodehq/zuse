import assert from "node:assert/strict";
import test from "node:test";
import { applyPick, Conversation, SendError, type Failure, type Outgoing, type Port } from "./client";
import { inputOf, readSettings, type Request, type RunSelection, type SettingsPick, type SettingsView } from "./contract";
import { heldLabel, notice, pendingMessages, queuedRecords, responseStarted } from "./shown";

const selection = { harness: "codex", model: "m", reasoning: "high", modelOptions: {}, sandbox: "danger-full-access", plan: true };
const input = (text: string, files: string[] = []) => inputOf(text, selection, [], files);
const settle = async () => { for (let i = 0; i < 40; i++) await Promise.resolve(); };

/** A server and a clock. Waits pass at once, moving the clock, except the one that ends an attempt. */
function world(page: Record<string, unknown> = { messageRecordVersion: 1, messages: [] }) {
  const w = {
    page, requests: [] as Request[], picks: [] as SettingsPick[], refused: [] as string[], saved: [] as Outgoing[], clock: 0, ids: 0, online: true, selection: null as RunSelection | null,
    answer: (() => ({ durablyAdmitted: true })) as (request: Request) => unknown, pick: (() => null) as (pick: SettingsPick) => SettingsView | null, back: () => {},
  };
  const port: Port = {
    online: () => w.online, whenOnline: () => new Promise(resolve => { w.back = () => { w.online = true; resolve(); }; }),
    history: async () => structuredClone(w.page),
    command: async request => { w.requests.push(structuredClone(request)); return w.answer(request); },
    pick: async pick => { w.picks.push(pick); return w.pick(pick); },
    now: () => w.clock, wait: ms => (ms === 20_000 ? new Promise(() => {}) : new Promise(resolve => { w.clock += ms; resolve(); })),
    id: () => `id-${++w.ids}`, selection: () => w.selection, load: () => w.saved, save: messages => { w.saved = structuredClone(messages); },
    refused: (_, reason) => { w.refused.push(reason); }, pickRefused: reason => { w.refused.push(reason); }, changed: () => {},
  };
  return Object.assign(w, { port, chat: new Conversation("s", port) });
}
const fail = (failure: Failure) => { throw new SendError(failure); };
const refused = (code: string, message = code): Failure => ({ kind: "refused", refusal: { reason: code === "cloud_task_queue_changed" ? "message-changed" : "other", code }, message });
const record = (messageId: string, state: string, more = {}) => ({ messageId, sessionId: "s", state, attempt: 1, revision: 1, acceptedAt: 1, input: { text: messageId, attachments: [] }, ...more });
const type = (request: Request) => request.action.type;

test("a send is taken at once and stays on screen until the server has it", async () => {
  const w = world();
  w.chat.send(input("Hi"), "run", "m1");
  assert.deepEqual(pendingMessages(w.chat.view(), new Set()).map(row => row.text), ["Hi"]);
  await settle();
  assert.equal(type(w.requests[0]!), "queue");
  assert.equal(w.requests[0]!.commandId, "m1");
  assert.deepEqual(w.chat.view().outgoing, []);
  assert.deepEqual(w.saved, []);
});

test("offline it waits as long as it takes, then goes as the same message", async () => {
  const w = world();
  w.online = false;
  w.chat.send(input("Hi"), "run", "m1");
  w.clock += 3_600_000;
  await settle();
  assert.equal(w.requests.length, 0);
  assert.equal(w.chat.view().outgoing[0]!.state, "sending");
  w.back();
  await settle();
  assert.deepEqual(w.requests.map(request => request.commandId), ["m1"]);
});

test("no answer repeats one request, then shows as not sent; Retry keeps the id", async () => {
  const w = world();
  w.answer = () => fail({ kind: "no-answer" });
  w.chat.send(input("Hi"), "run", "m1");
  await settle();
  await settle();
  assert.ok(w.requests.length > 5);
  assert.equal(new Set(w.requests.map(request => JSON.stringify(request))).size, 1);
  assert.deepEqual(notice(w.chat.view(), () => false), { messageId: "m1", title: "Not sent", subtitle: "“Hi”", retry: true, dismiss: "Discard", from: "device" });
  // The server's half was switched off meanwhile: still the same request.
  w.page = {};
  w.answer = () => ({});
  w.chat.sendAgain("m1");
  await settle();
  assert.deepEqual(w.requests.at(-1), w.requests[0]);
  assert.equal(w.chat.view().outgoing.length, 0);
});

test("a message whose answer was lost is not sent again once a read shows it", async () => {
  const w = world();
  let tries = 0;
  w.answer = () => { tries++; w.page = { messageRecordVersion: 1, messages: [record("m1", "started")] }; void w.chat.refresh(); return fail({ kind: "no-answer" }); };
  w.chat.send(input("Hi"), "run", "m1");
  await settle();
  assert.equal(tries, 1);
  assert.equal(w.chat.view().outgoing.length, 0);
  assert.equal(w.chat.view().records.length, 1);
});

test("a refusal gives the text back, and later messages still go", async () => {
  const w = world();
  w.answer = request => (request.commandId === "m1" ? fail(refused("workspace_plan_required", "Needs a plan")) : {});
  w.chat.send(input("One"), "run", "m1");
  w.chat.send(input("Two"), "queue", "m2");
  await settle();
  assert.deepEqual(w.refused, ["Needs a plan"]);
  assert.deepEqual(w.requests.map(request => request.commandId), ["m1", "m2"]);
});

test("a reload sends what was not confirmed, unchanged", async () => {
  const w = world();
  w.online = false;
  w.chat.send(input("Hi"), "run", "m1");
  await settle();
  const request = { commandId: "m1", sessionId: "s", wake: "explicit-resume" as const, action: { type: "submit" } };
  w.saved = [{ ...w.saved[0]!, request }];
  w.online = true;
  new Conversation("s", w.port);
  await settle();
  assert.deepEqual(w.requests, [request]);
});

test("what is held for a computer looks sent; what waits for a turn or a person is in the queue", async () => {
  const w = world({ messageRecordVersion: 1, messages: [
    record("asleep", "held", { heldReason: "computer-asleep" }), record("later", "held", { heldReason: "turn-running", position: 2, queueId: "q" }),
    record("money", "held", { heldReason: "plan-or-credits-needed", position: 1 }), record("done", "finished"), record("shown", "started"), record("new", "held", { heldReason: "solar-flare", position: 3 }),
  ] });
  await w.chat.refresh();
  assert.deepEqual(pendingMessages(w.chat.view(), new Set(["shown"])).map(row => row.messageId), ["asleep"]);
  assert.deepEqual(queuedRecords(w.chat.view()).map(row => row.messageId), ["money", "later", "new"]);
  assert.match(heldLabel("plan-or-credits-needed")!, /plan or credits/);
  assert.equal(notice(w.chat.view(), () => false), null, "held is never a failure");
});

test("an interrupted message shows only once the server stopped retrying it", async () => {
  const w = world({ messageRecordVersion: 1, messages: [record("m1", "interrupted", { attempt: 2 })] });
  await w.chat.refresh();
  assert.equal(notice(w.chat.view(), () => false), null);
  w.page = { messageRecordVersion: 1, messages: [record("m1", "interrupted", { attempt: 4, noticeOpen: true, canRetry: true, outcomeCode: "runtime_lost" })] };
  await w.chat.refresh();
  assert.deepEqual([notice(w.chat.view(), () => true)?.title, notice(w.chat.view(), () => true)?.retry], ["Computer lost this turn", true]);
  await w.chat.act("m1", { verb: "retry" });
  assert.deepEqual([type(w.requests[0]!), w.requests[0]!.action.messageId], ["retry", "m1"]);
});

test("a queue change made on a stale row goes again on the current one, an edit never does", async () => {
  const w = world({ messageRecordVersion: 1, messages: [record("m1", "held", { heldReason: "turn-running", position: 1, revision: 3 })] });
  await w.chat.refresh();
  w.answer = request => { if (request.action.revision !== 3) return {}; w.page = { messageRecordVersion: 1, messages: [record("m1", "held", { heldReason: "turn-running", position: 1, revision: 4 })] }; return fail(refused("cloud_task_queue_changed")); };
  await w.chat.act("m1", { verb: "remove" });
  assert.deepEqual(w.requests.map(request => request.action.revision), [3, 4]);
  w.answer = () => fail(refused("cloud_task_queue_changed"));
  w.requests = [];
  await assert.rejects(w.chat.act("m1", { verb: "edit", input: input("x") }));
  assert.equal(w.requests.length, 1);
});

// ---- settings

const settings = (revision: number, more = {}) => ({ conversationSettingsVersion: 1, conversationSettings: { sessionId: "s", settings: { ...selection, ...more }, revision } });
const settingsView = (revision: number, more = {}) => readSettings(settings(revision, more).conversationSettings)!;

test("a pick shows at once, is saved for everyone, and an older view never undoes it", async () => {
  const w = world({ messageRecordVersion: 1, messages: [], ...settings(5) });
  await w.chat.refresh();
  w.pick = pick => settingsView(6, { sandbox: pick.access });
  w.chat.pick({ access: "auto" });
  assert.equal(applyPick(w.chat.view().settings!.settings!, w.chat.view().pick).sandbox, "auto");
  await settle();
  assert.deepEqual(w.picks, [{ access: "auto" }]);
  assert.deepEqual([w.chat.view().pick, w.chat.view().settings!.revision], [null, 6]);
  await w.chat.refresh();
  assert.equal(w.chat.view().settings!.revision, 6, "the page still says 5");
});

test("a server that doesn't keep settings gets the pick with the next message", async () => {
  const w = world();
  await w.chat.refresh();
  w.chat.pick({ plan: true });
  w.chat.pick({ access: "auto" });
  await settle();
  assert.equal(w.picks.length, 0);
  assert.deepEqual(w.chat.view().pick, { plan: true, access: "auto" });
  // Kept until the chat itself runs with it.
  w.chat.send(input("Hi"), "run", "m1");
  await settle();
  assert.deepEqual(w.chat.view().pick, { plan: true, access: "auto" });
  w.page = { messageRecordVersion: 1, messages: [], ...settings(1) };
  await w.chat.refresh();
  await settle();
  assert.deepEqual(w.picks, [{ plan: true, access: "auto" }], "the part was switched on");
});

test("a refused pick goes back to what the chat runs with", async () => {
  const w = world({ ...settings(1) });
  await w.chat.refresh();
  w.pick = () => fail(refused("cloud_task_model_not_installed", "Not offered"));
  w.chat.pick({ access: "auto" });
  await settle();
  assert.deepEqual([w.chat.view().pick, w.refused], [null, ["Not offered"]]);
});

// ---- servers without message records

const admission = (commandId: string, executionState: string, more = {}) => ({ commandId, messageId: `m-${commandId}`, text: commandId, attachments: [], createdAt: 1, executionState, ...more });

test("an older server gets the commands it knows", async () => {
  const w = world({});
  w.chat.send(input("Look", ["/data/uploads/1-a.png"]), "run", "m1");
  w.chat.send(input("Also"), "join-turn", "m2");
  w.chat.send(input("Later"), "queue", "m3");
  await settle();
  const [run, steer, queue] = w.requests as unknown as { commandId: string; wake: string; action: { type: string; messageId: string; holdForTurnEnd?: boolean; input: { runSelection: object }; payload: { kind: string; prompt: string; request: Record<string, unknown> } } }[];
  assert.deepEqual([run!.action.type, run!.action.payload.kind, run!.wake], ["submit", "run", "explicit-resume"]);
  const request = run!.action.payload.request;
  assert.deepEqual([request.cwd, request.resume, request.autoApprove, request.attachments, "plan" in request], [".", null, true, ["/data/uploads/1-a.png"], false]);
  assert.match(String(request.prompt), /^Look\n\nAttached images/);
  assert.deepEqual([steer!.action.payload.kind, steer!.action.payload.prompt, steer!.wake], ["steer", "Also", "preserve-sleep"]);
  assert.deepEqual([queue!.action.type, queue!.action.holdForTurnEnd, "plan" in queue!.action.input.runSelection], ["queue", true, false]);
});

test("a steer an older server refuses waits for the turn", async () => {
  const w = world({});
  w.answer = request => (type(request) === "submit" ? fail(refused("cloud_task_turn_ended")) : {});
  w.chat.send(input("Also"), "join-turn", "m1");
  await settle();
  assert.deepEqual(w.requests.map(request => [request.commandId, type(request)]), [["m1", "submit"], ["m1:queued", "queue"]]);
  assert.deepEqual(w.refused, []);
});

test("a lost message never blocks the next one on an older server", async () => {
  const w = world({ commandAdmissions: [admission("lost", "outcome-unknown"), admission("seen", "outcome-unknown", { unknownReviewed: true })] });
  let reviewed = false;
  w.answer = request => { if (type(request) === "review-unknown") reviewed = true; else if (!reviewed) return fail({ kind: "review" }); return {}; };
  w.chat.send(input("Hi"), "run", "m1");
  await settle();
  assert.deepEqual(w.requests.map(type), ["submit", "review-unknown", "submit"]);
  assert.equal(w.requests[1]!.action.interruptedCommandId, "lost");
  // It never ran, and nobody has said they don't want it: it stays, with Retry.
  w.page = { commandAdmissions: [admission("lost", "outcome-unknown", { unknownReviewed: true, runSelection: selection }), admission("m1", "completed", { createdAt: 2 })] };
  await w.chat.refresh();
  assert.deepEqual([notice(w.chat.view(), () => false)?.messageId, notice(w.chat.view(), () => false)?.retry], ["m-lost", true]);
  assert.equal(notice(w.chat.view(), () => true), null, "it was answered after all");
  await w.chat.act("m-lost", { verb: "retry" });
  await settle();
  assert.deepEqual([type(w.requests.at(-1)!), w.requests.at(-1)!.action.messageId === "m-lost"], ["submit", false]);
  assert.equal(notice(w.chat.view(), () => false), null);
});

test("Dismiss on an older server hands back a message that never ran", async () => {
  const lost = { commandAdmissions: [admission("lost", "outcome-unknown")] };
  const w = world(lost);
  await w.chat.refresh();
  assert.equal(await w.chat.act("m-lost", { verb: "dismiss" }), "lost");
  const kept = world({ messageRecordVersion: 1, messages: [record("m1", "interrupted", { noticeOpen: true, canRetry: true })] });
  await kept.chat.refresh();
  assert.equal(await kept.chat.act("m1", { verb: "dismiss" }), null, "a server with records keeps it in the chat");
});

test("Retry after a reload carries the chat's settings, and asks for them before anything is reviewed", async () => {
  const w = world({ commandAdmissions: [admission("lost", "outcome-unknown")] });
  await w.chat.refresh();
  await assert.rejects(w.chat.act("m-lost", { verb: "retry" }), /model/);
  assert.equal(w.requests.length, 0);
  w.selection = selection;
  await w.chat.act("m-lost", { verb: "retry" });
  await settle();
  assert.deepEqual(w.requests.map(type), ["review-unknown", "submit"]);
  assert.equal((w.requests[1]!.action.payload as { request: { model: string } }).request.model, "m");
});

test("a read that says nothing of messages changes nothing", async () => {
  const w = world({ queuePaused: false, messageRecordVersion: 1, messages: [record("m1", "held", { heldReason: "computer-asleep" })], ...settings(3) });
  await w.chat.refresh();
  w.page = { head: {}, commandAdmissions: null, queuePaused: null };
  await w.chat.refresh();
  assert.deepEqual([w.chat.view().recordsKept, w.chat.view().records.length, w.chat.view().settings?.revision], [true, 1, 3]);
  // Switched off, the server still says what it always did.
  w.page = { queuePaused: false, registeredConversations: [] };
  await w.chat.refresh();
  assert.deepEqual([w.chat.view().recordsKept, w.chat.view().records.length, w.chat.view().settings], [false, 0, null]);
});

test("Retry on an older server reviews the lost message and sends a new one, once", async () => {
  const w = world({ commandAdmissions: [admission("lost", "outcome-unknown", { runSelection: selection })] });
  await w.chat.refresh();
  assert.equal(notice(w.chat.view(), () => false)?.retry, true);
  assert.equal(notice(w.chat.view(), () => true)?.retry, false, "it may have run");
  await w.chat.act("m-lost", { verb: "retry" });
  await settle();
  assert.deepEqual(w.requests.map(type), ["review-unknown", "submit"]);
  assert.notEqual(w.requests[1]!.action.messageId, "m-lost");
  assert.equal(notice(w.chat.view(), () => false), null, "a read from before can't bring it back");
});

test("only the newest message's failure is named, and only for a known reason", async () => {
  const failed = admission("a", "failed", { failureClass: "model_capacity" });
  const titles = async (rows: object[]) => { const w = world({ commandAdmissions: rows }); await w.chat.refresh(); return notice(w.chat.view(), () => false)?.title; };
  assert.equal(await titles([failed]), "Model at capacity");
  assert.equal(await titles([failed, admission("b", "completed", { createdAt: 2 })]), undefined);
  assert.equal(await titles([{ ...failed, failureClass: "unknown" }]), undefined);
});

test("a reply counts only after that message and before the next one", () => {
  const entry = (id: string, role: "user" | "assistant", text = "x") => ({ id, role, parts: [{ kind: "text" as const, id: "t", text }], createdAt: 0, deviceId: "d" });
  assert.equal(responseStarted([entry("m", "user"), entry("r", "assistant")], "m"), true);
  assert.equal(responseStarted([entry("m", "user"), entry("r", "assistant", " ")], "m"), false);
  assert.equal(responseStarted([entry("m", "user"), entry("n", "user"), entry("r", "assistant")], "m"), false);
});
