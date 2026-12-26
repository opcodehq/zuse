import assert from "node:assert/strict";
import test from "node:test";
import { codeWords, contentOf, notice, onItsWay, queuedRecords, type Receipt, type Refusal, type RunSelection } from "./contract";
import { Outbox, TIMING, type Port, type Row } from "./outbox";

const selection: RunSelection = { harness: "codex", model: "m", reasoning: "high", modelOptions: {}, sandbox: "workspace-write", plan: false };
const settle = async () => { for (let i = 0; i < 200; i++) await Promise.resolve(); };
const HANG = new Promise<never>(() => {});
const ok = (body: unknown) => ({ status: 200, body });
const no = (body: Refusal) => ({ status: 409, body });

/**
 * A server that keeps records the way the contract says, a browser's storage, and a clock. An attempt never times out
 * by itself; the pauses between attempts pass at once, `patience` of them.
 */
type Stored = Record<string, unknown> & { messageId: string; revision: number; state: string };
function world(storage: { rows: Row[] } = { rows: [] }, server = { records: [] as Stored[], revision: 0, settings: selection }) {
  const w = {
    storage, server, asleep: false, online: true, patience: 30, page: 200, id: 0,
    submits: [] as string[], acts: [] as { messageId: string; bytes: string }[], reads: [] as (number | null)[], uploads: [] as string[], backs: [] as { text: string; why: string }[], handed: [] as Row[],
    /** What happens to the next submits: "lost" applies it and drops the reply. */
    faults: [] as ("lost" | "down" | "hang" | Refusal)[],
    kept: null as string | null, refuse: null as Refusal | null, gone: null as Refusal | null, back: () => {},
    receipt(record: Stored): Receipt { return { messageId: record.messageId, state: record.state as Receipt["state"], heldReason: record.heldReason as string | undefined, attempt: 1, revision: record.revision, ...(record.settingsKept ? { settingsKept: record.settingsKept as string } : {}) }; },
    put(messageId: string, change: Record<string, unknown>) {
      const old = server.records.find(item => item.messageId === messageId);
      const next = { messageId, sessionId: "s", attempt: 1, waitingForPerson: false, noticeOpen: false, canRetry: false, acceptedAt: server.revision, input: { text: messageId, attachments: [] }, ...old, ...change, revision: ++server.revision } as Stored;
      server.records = [...server.records.filter(item => item !== old), next];
      return next;
    },
    accept(bytes: string): Receipt {
      const { messageId, content, settings = null, intent } = JSON.parse(bytes);
      const known = server.records.find(item => item.messageId === messageId);
      if (known) return w.receipt(known);
      const taken = w.kept ? null : settings;
      if (taken) server.settings = taken;
      const state = w.asleep ? { state: "held", heldReason: "computer-asleep" } : intent === "queue" ? { state: "held", heldReason: "turn-running", position: server.revision } : { state: "accepted" };
      return w.receipt(w.put(messageId, { ...state, origin: "app", intent: intent === "queue" ? "queue" : "run", input: { ...content, ...(taken ? { runSelection: taken } : {}) }, ...(w.kept ? { settingsKept: w.kept } : {}) }));
    },
  };
  const port: Port = {
    online: () => w.online, whenOnline: () => new Promise(resolve => { w.back = () => { w.online = true; resolve(); }; }),
    submit: async (_, bytes) => {
      w.submits.push(bytes);
      const fault = w.faults.shift();
      if (fault === "hang") return HANG;
      if (fault === "down") throw new Error("502");
      if (fault && fault !== "lost") return no(fault);
      const receipt = w.accept(bytes);
      if (fault === "lost") throw new Error("connection closed");
      return ok(receipt);
    },
    act: async (_, messageId, bytes) => {
      w.acts.push({ messageId, bytes });
      if (w.refuse) return no(w.refuse);
      const { verb, ...rest } = JSON.parse(bytes);
      const change: Record<string, unknown> = verb === "cancel" ? { state: "cancelled" } : verb === "retry" ? { state: "accepted", noticeOpen: false, canRetry: false } : verb === "dismiss" ? { noticeOpen: false }
        : verb === "edit" ? { input: rest.content } : verb === "move" ? { position: rest.toIndex - 0.5 } : { state: "accepted", heldReason: undefined };
      return ok(w.receipt(w.put(messageId, change)));
    },
    read: async (_, since) => {
      w.reads.push(since);
      if (w.gone) return no(w.gone);
      const changed = server.records.filter(item => item.revision > (since ?? -1)).sort((a, b) => a.revision - b.revision);
      const records = changed.slice(0, w.page);
      return ok({ records, revision: records.length < changed.length ? records.at(-1)!.revision : server.revision, more: records.length < changed.length, settings: { sessionId: "s", revision: server.revision, settings: server.settings, fixed: [] } });
    },
    upload: async row => { w.uploads.push(...row.files); return row.files.map(name => ({ assetId: `asset-${name}` })); },
    wait: ms => (ms === TIMING.attemptMs || --w.patience < 0 ? HANG : Promise.resolve()),
    load: () => structuredClone(w.storage.rows), save: rows => { w.storage.rows = structuredClone(rows); },
    here: row => !row.conversation.startsWith("elsewhere/"),
    back: (row, why) => { w.backs.push({ text: row.content.text, why }); w.handed.push(row); },
    changed: () => {},
  };
  const box = new Outbox(port);
  const send = (text: string, more: Partial<Row> = {}) => { const messageId = more.messageId ?? `m${++w.id}`; box.send({ messageId, conversation: "s", createdAt: w.id, content: contentOf(text), settings: selection, intent: "run", draft: { text }, files: [], ...more }); return messageId; };
  return Object.assign(w, { port, box, send, view: () => box.view("s") });
}

test("a long chat keeps every record and the message just sent, thinking, while its computer sleeps", async () => {
  const w = world();
  for (let i = 0; i < 230; i++) w.put(`old-${i}`, { state: "finished" });
  w.put("lost", { state: "interrupted", noticeOpen: true, canRetry: true });
  w.page = 100;
  w.asleep = true;
  await w.box.read("s");
  assert.equal(w.view().records.length, 231);
  const id = w.send("Wake up");
  assert.deepEqual(w.view().sending.map(row => row.content.text), ["Wake up"], "shown before anything is answered");
  await settle();
  for (let i = 0; i < 3; i++) await w.box.read("s");
  const { records, sending } = w.view();
  assert.equal(records.length, 232);
  assert.deepEqual(sending, []);
  assert.deepEqual(records.filter(onItsWay).map(record => [record.messageId, record.heldReason]), [[id, "computer-asleep"]]);
  assert.equal(notice(records)?.messageId, "lost");
  assert.deepEqual(w.reads.slice(0, 4), [null, 100, 200, 231], "a long read goes on from where it stopped");
  assert.equal(w.submits.length, 1);
});

test("a reply dropped after the server took the message: the same bytes again, one record", async () => {
  const w = world();
  w.faults = ["lost", "down"];
  w.send("Hi");
  await settle();
  assert.equal(w.submits.length, 3);
  assert.equal(new Set(w.submits).size, 1, "every attempt is the same bytes");
  assert.equal(w.server.records.length, 1);
  assert.deepEqual(w.view().sending, []);
  assert.deepEqual(w.backs, []);
});

test("only its own answer ends a send: a read that shows the record changes nothing of that", async () => {
  const w = world();
  w.faults = ["lost", "hang"];
  const id = w.send("Hi");
  await settle();
  await w.box.read("s");
  assert.deepEqual([w.view().sending.map(row => row.messageId), w.view().records.map(record => record.messageId)], [[id], [id]]);
  assert.equal(w.submits.length, 2);
});

test("the tab closes mid-send and opens again: sent once", async () => {
  const first = world();
  first.faults = ["hang"];
  first.send("Hi");
  await settle();
  assert.equal(first.storage.rows.length, 1, "saved before it was sent");
  // A new page over the same storage and the same server.
  const second = world(first.storage, first.server);
  await settle();
  assert.deepEqual(second.submits, first.submits, "the same bytes as before the page closed");
  assert.equal(second.server.records.length, 1);
  assert.deepEqual(second.storage.rows, []);
  // Closed before anything left: the row alone is enough.
  const third = world({ rows: [{ messageId: "m9", conversation: "s", createdAt: 1, content: contentOf("Later"), settings: selection, intent: "run", draft: null, pick: null, files: [] }] });
  await settle();
  assert.deepEqual(third.server.records.map(record => record.messageId), ["m9"]);
});

test("a refusal gives the text back with the reason, and the next message still goes", async () => {
  const w = world();
  w.faults = [{ reason: "model-not-offered", code: "cloud_task_model_not_installed" }];
  w.send("One");
  w.send("Two");
  await settle();
  assert.deepEqual(w.backs, [{ text: "One", why: "The chosen model is not available on this computer. (model-not-offered)" }]);
  assert.deepEqual(w.server.records.map(record => record.input), [{ ...contentOf("Two"), runSelection: selection }]);
  assert.deepEqual(w.storage.rows, []);
});

test("no answer never gives the text back, however long it lasts", async () => {
  const w = world();
  w.faults = Array.from({ length: 100 }, () => "down" as const);
  w.send("Hi");
  await settle();
  assert.ok(w.submits.length > 20);
  assert.equal(new Set(w.submits).size, 1);
  assert.deepEqual(w.backs, []);
  assert.equal(w.view().sending.length, 1);
});

test("a draft handed back is never sent again, even when the page died in between", async () => {
  const w = world({ rows: [{ messageId: "m1", conversation: "s", createdAt: 1, content: contentOf("Hi"), settings: selection, intent: "run", draft: null, pick: null, files: [], bytes: "{}", back: "Refused." }] });
  await settle();
  assert.deepEqual(w.backs, [{ text: "Hi", why: "Refused." }]);
  assert.deepEqual([w.submits, w.storage.rows], [[], []]);
});

test("a conversation's messages are answered in the order they were written", async () => {
  const w = world();
  w.faults = ["hang"];
  w.send("One");
  w.send("Two");
  await settle();
  assert.deepEqual(w.submits.map(bytes => JSON.parse(bytes).content.text), ["One"], "the second waits for the first's answer");
  const again = world(w.storage, w.server);
  await settle();
  assert.deepEqual(again.server.records.map(record => record.messageId), ["m1", "m2"]);
});

test("offline it waits as long as it takes, then goes as the same message", async () => {
  const w = world();
  w.online = false;
  w.send("Hi");
  await settle();
  assert.equal(w.submits.length, 0);
  w.back();
  await settle();
  assert.equal(w.server.records.length, 1);
});

test("files go up before the request is fixed, and never twice", async () => {
  const w = world();
  w.faults = ["lost"];
  w.send("See this", { files: ["shot.png"] });
  await settle();
  assert.deepEqual(w.uploads, ["shot.png"]);
  assert.deepEqual(JSON.parse(w.submits[0]!).content.attachments, [{ assetId: "asset-shot.png" }]);
  assert.equal(new Set(w.submits).size, 1);
  const gone = world();
  gone.port.upload = async () => { throw no({ reason: "file-missing", code: "local" }); };
  gone.send("See this", { files: ["shot.png"] });
  await settle();
  assert.deepEqual([gone.backs.map(back => back.why), gone.submits], [["An attached file is no longer available. Attach it again. (file-missing)"], []]);
});

test("a queued message is edited, moved, sent now, cancelled, retried and dismissed by acts", async () => {
  const w = world();
  w.send("One", { intent: "queue" });
  w.send("Two", { intent: "queue" });
  await settle();
  await w.box.read("s");
  assert.deepEqual(queuedRecords(w.view().records).map(record => record.input.text), ["One", "Two"]);
  const revision = (id: string) => w.view().records.find(record => record.messageId === id)!.revision;
  const two = revision("m2");
  await w.box.act("s", "m2", { verb: "edit", content: contentOf("Two, changed") });
  await w.box.act("s", "m2", { verb: "move", toIndex: 0 });
  await settle();
  assert.deepEqual(queuedRecords(w.view().records).map(record => record.input.text), ["Two, changed", "One"]);
  await w.box.act("s", "m2", { verb: "send-now" });
  await w.box.act("s", "m1", { verb: "cancel" });
  w.put("m2", { state: "interrupted", noticeOpen: true, canRetry: true });
  await w.box.act("s", "m2", { verb: "retry" });
  w.put("m2", { state: "failed", noticeOpen: true });
  await w.box.act("s", "m2", { verb: "dismiss" });
  await settle();
  assert.deepEqual(w.acts.map(act => JSON.parse(act.bytes)), [
    { verb: "edit", content: contentOf("Two, changed"), revision: two }, { verb: "move", toIndex: 0, revision: two + 1 },
    { verb: "send-now" }, { verb: "cancel" }, { verb: "retry" }, { verb: "dismiss" },
  ]);
  assert.deepEqual(w.view().records.map(record => [record.messageId, record.state, record.noticeOpen]), [["m1", "cancelled", false], ["m2", "failed", false]]);
  assert.deepEqual(w.backs, [{ text: "One", why: "" }], "cancelled, its text is the person's draft again");
  w.send("Three", { intent: "queue" });
  await settle();
  await w.box.read("s");
  await w.box.act("s", "m3", { verb: "cancel" }, undefined, true);
  assert.deepEqual([w.server.records.find(record => record.messageId === "m3")!.state, w.backs.length], ["cancelled", 1], "removed, it is gone: nothing goes back to the composer");
  w.refuse = { reason: "message-changed", code: "cloud_task_queue_changed" };
  await assert.rejects(w.box.act("s", "m2", { verb: "move", toIndex: 1 }), /changed elsewhere.*\(message-changed\)/);
});

test("cancelling a message that is still being sent gives it back, once", async () => {
  const w = world();
  w.faults = ["hang"];
  const id = w.send("Hi");
  await settle();
  await w.box.act("s", id, { verb: "cancel" });
  await settle();
  assert.deepEqual(w.backs, [{ text: "Hi", why: "" }]);
  assert.deepEqual(w.storage.rows, []);
  assert.deepEqual(w.server.records.map(record => record.state), ["cancelled"]);
});

test("a model pick is the draft's until a message carries it", async () => {
  const w = world();
  await w.box.read("s");
  const pick = { model: { harness: "codex", model: "mini", modelOptions: {} } };
  w.box.pick("s", pick);
  w.box.pick("s", { plan: true });
  assert.deepEqual(w.view().pick, { ...pick, plan: true });
  await settle();
  assert.deepEqual([w.submits, w.acts, w.reads], [[], [], [null]], "picking asks the server nothing");
  const picked = { ...selection, model: "mini", plan: true };
  w.faults = ["hang"];
  w.send("Hi", { settings: picked });
  assert.equal(w.view().pick, null);
  assert.deepEqual(w.view().sending[0]!.settings, picked);
  const again = world(w.storage, w.server);
  await settle();
  assert.deepEqual(JSON.parse(again.submits[0]!).settings, picked);
  assert.deepEqual(again.view().settings?.settings, picked, "an accepted message's settings are the conversation's");
  // Refused, the pick is the draft's again.
  const refused = world();
  refused.box.pick("s", pick);
  refused.faults = [{ reason: "model-not-offered", code: "c" }];
  refused.send("Hi", { settings: picked });
  await settle();
  assert.deepEqual(refused.view().pick, pick);
});

test("a message that ran on the chat's own model leaves the chat's settings as they were", async () => {
  const w = world();
  await w.box.read("s");
  const before = w.view().settings;
  w.box.pick("s", { model: { harness: "codex", model: "gone", modelOptions: {} } });
  w.kept = "model-not-offered";
  // The read that follows never answers: the receipt alone says enough.
  w.gone = { reason: "other", code: "c" };
  const id = w.send("Hi", { intent: "join-turn", settings: { ...selection, model: "gone" } });
  await settle();
  const record = w.view().records.find(item => item.messageId === id)!;
  assert.deepEqual([record.settingsKept, record.input.runSelection], ["model-not-offered", undefined]);
  assert.deepEqual([w.view().settings, w.view().pick], [before, null]);
});

test("a message of another workspace is sent from here; its draft and its files wait for its own page", async () => {
  const row = (messageId: string, more: Partial<Row>): Row => ({ messageId, conversation: "elsewhere/s", createdAt: 1, content: contentOf(messageId), settings: selection, intent: "run", draft: null, pick: null, files: [], ...more });
  const w = world({ rows: [row("sent", { conversation: "elsewhere/a" }), row("refused", { conversation: "elsewhere/b", back: "Refused." }), row("filed", { conversation: "elsewhere/c", files: ["shot.png"] }), row("after", { conversation: "elsewhere/c" })] });
  await settle();
  assert.deepEqual(w.server.records.map(record => record.messageId), ["sent"]);
  assert.deepEqual([w.backs, w.uploads], [[], []]);
  assert.deepEqual(w.storage.rows.map(item => item.messageId), ["refused", "filed", "after"], "kept, in order, for their own page");
});

test("a message removed while it is still being sent is deleted by its cancelled answer, also after a reload", async () => {
  const w = world();
  w.faults = ["hang"];
  const id = w.send("Hi");
  await settle();
  w.port.act = async () => HANG;
  void w.box.act("s", id, { verb: "cancel" }, undefined, true);
  await settle();
  assert.equal(w.storage.rows[0]!.discard, true, "saved before the cancel is answered");
  // The page dies; the cancel reached the server. The next page's send is answered `cancelled`.
  w.server.records = [{ messageId: id, sessionId: "s", state: "cancelled", attempt: 1, revision: 1 }];
  const again = world(w.storage, w.server);
  await settle();
  assert.deepEqual([again.storage.rows, again.backs, w.backs], [[], [], []]);
});

test("a cancelled message's draft keeps the files the server holds: sending it uploads nothing", async () => {
  const w = world();
  const first = w.send("With a file", { files: ["f1"], intent: "queue" });
  await settle();
  await w.box.act("s", first, { verb: "cancel" });
  assert.deepEqual([w.handed[0]!.content.attachments, w.handed[0]!.files], [[{ assetId: "asset-f1" }], []]);
  // The draft is sent as a new message that names the same file.
  w.send("With a file, reworded", { content: { ...w.handed[0]!.content, text: "With a file, reworded" }, files: w.handed[0]!.files });
  await settle();
  assert.deepEqual(w.uploads, ["f1"]);
  assert.deepEqual(JSON.parse(w.submits.at(-1)!).content.attachments, [{ assetId: "asset-f1" }]);
  assert.deepEqual(w.storage.rows, []);
});

test("a conversation the server does not know says so, with its code, and never reads as empty", async () => {
  const w = world();
  w.gone = { reason: "conversation-unavailable", code: "cloud_task_session_not_registered", reference: "0123ABCD" };
  await w.box.read("s");
  assert.equal(w.view().unavailable, codeWords("conversation-unavailable"));
  assert.match(w.view().unavailable!, /\(conversation-unavailable\)$/);
  // Once the server knows it, the sentence goes.
  w.gone = null;
  await w.box.read("s");
  assert.equal(w.view().unavailable, null);
});

test("a message taken back never holds up the next one, though its own attempt or upload is still unanswered", async () => {
  for (const discard of [false, true]) for (const files of [[], ["shot.png"]]) {
    const w = world();
    if (files.length) w.port.upload = () => HANG;
    else w.faults = ["hang"];
    const first = w.send("First", { files });
    await settle();
    await w.box.act("s", first, { verb: "cancel" }, undefined, discard);
    await settle();
    const second = w.send("Second");
    await settle();
    assert.deepEqual(w.submits.map(bytes => JSON.parse(bytes).messageId), files.length ? [second] : [first, second]);
    assert.deepEqual(w.backs.map(back => back.text), discard ? [] : ["First"]);
    assert.deepEqual(w.storage.rows, []);
  }
});
