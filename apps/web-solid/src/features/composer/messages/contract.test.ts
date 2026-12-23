import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { actOf, applyPick, contentOf, heldKind, notice, onItsWay, queuedRecords, readReceipt, readRecord, readRecords, readRefusal, refusalWords } from "./contract";

// The same files the Rust contract is held to (crates/protocol/tests/message_contract.rs), so the two can't drift.
const protocol = new URL("../../../../../../crates/protocol/", import.meta.url);
const fixture = (name: string) => JSON.parse(readFileSync(new URL(`fixtures/messages/${name}`, protocol), "utf8"));
const rust = readFileSync(new URL("src/messages.rs", protocol), "utf8");
const records = (fixture("history.json").messages as unknown[]).map(item => readRecord(item)!);

test("only a receipt or a refusal is an answer", () => {
  assert.deepEqual(readReceipt({ messageId: "m", state: "held", heldReason: "computer-asleep", attempt: 2, revision: 9, reference: "r" }), { messageId: "m", state: "held", heldReason: "computer-asleep", attempt: 2, revision: 9 });
  assert.equal(readReceipt({ messageId: "m", state: "teleporting", attempt: 1, revision: 1 })?.state, "other", "a newer server's state still reads as taken");
  assert.deepEqual(readRefusal({ reason: "file-missing", code: "cloud_task_asset_missing" }), { reason: "file-missing", code: "cloud_task_asset_missing" });
  for (const body of [null, "", "Bad Gateway", {}, { error: "not_found" }, { messageId: "m" }, { reason: "invalid" }, new Error("timeout")]) assert.equal(readReceipt(body) ?? readRefusal(body), null, JSON.stringify(body));
  assert.match(refusalWords({ reason: "solar-flare", code: "c" }), /didn't take/);
});

test("an act names the version only where the server compares it", () => {
  assert.deepEqual(actOf({ verb: "cancel" }, 4), { verb: "cancel" });
  assert.deepEqual(actOf({ verb: "move", toIndex: 0 }, 4), { verb: "move", toIndex: 0, revision: 4 });
  assert.deepEqual(actOf({ verb: "edit", content: contentOf("x") }, 4), { verb: "edit", content: contentOf("x"), revision: 4 });
});

test("records read as the server wrote them, and say what the chat shows", () => {
  assert.deepEqual(records.map(record => record.state), ["finished", "interrupted", "started", "held"]);
  assert.ok(records[2]!.waitingForPerson);
  assert.deepEqual(records.filter(onItsWay).map(record => record.messageId), ["asking"]);
  assert.deepEqual(queuedRecords(records).map(record => [record.messageId, record.queueId]), [["waiting", "queue-1"]]);
  assert.deepEqual(notice(records), { messageId: "interrupted", title: "Computer lost this turn", subtitle: "The computer restarted while the agent worked. Retry to send your message again.", retry: true, failed: false });
  assert.equal(readRecords({ records: [], revision: 3, more: true, settings: null })?.more, true);
  assert.equal(readRecords({ messages: [] }), null);
});

test("every held reason of the contract is known here", () => {
  const held = [...rust.slice(rust.indexOf("pub mod held"), rust.indexOf("pub const ALL")).matchAll(/&str = "([a-z-]+)"/g)].map(match => match[1]!);
  assert.equal(held.length, 15);
  assert.deepEqual(held.filter(reason => heldKind(reason) === "turn"), ["turn-running", "earlier-message", "paused-by-person", "being-edited"]);
  assert.equal(heldKind("solar-flare"), "turn", "an unknown reason reads as waiting");
});

test("a pick changes only what was picked", () => {
  const base = { harness: "codex", model: "m", reasoning: "high", sandbox: "workspace-write", plan: false };
  assert.deepEqual(applyPick(base, { plan: true }), { ...base, plan: true });
  assert.deepEqual(applyPick(base, { model: { harness: "codex", model: "mini", modelOptions: {} } }), { ...base, payer: undefined, model: "mini", modelOptions: {}, reasoning: null });
  assert.equal(applyPick(base, null).model, "m");
});
