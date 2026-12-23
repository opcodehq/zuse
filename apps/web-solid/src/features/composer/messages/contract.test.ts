import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { actRequest, heldKind, inputOf, messageRequest, readHistory, readReceipt, readRecord, REFUSAL_TABLE, refusalOf, type Input, type SettingsPick, type Verb } from "./contract";

// The same files the Rust contract is held to (crates/protocol/tests/message_contract.rs), so the two can't drift.
const protocol = new URL("../../../../../../crates/protocol/", import.meta.url);
const fixture = (name: string) => JSON.parse(readFileSync(new URL(`fixtures/messages/${name}`, protocol), "utf8"));
const rust = readFileSync(new URL("src/messages.rs", protocol), "utf8");
const requests = fixture("requests.json");
const input: Input = inputOf("Fix the build", requests.run.action.input.runSelection);
const plain = (value: unknown) => JSON.parse(JSON.stringify(value));

test("a message is one request whatever was asked for", () => {
  for (const intent of ["run", "queue", "join-turn"] as const) assert.deepEqual(plain(messageRequest("session-1", "message-1", input, intent)), requests[intent], intent);
});

test("an act names its message as the server knows it", () => {
  const record = { ...readRecord(fixture("history.json").messages[3])!, messageId: "message-1" };
  const verbs: Record<string, Verb> = {
    retry: { verb: "retry" }, dismiss: { verb: "dismiss" }, remove: { verb: "remove" }, move: { verb: "move", toIndex: 0 },
    "send-now": { verb: "send-now" }, "steer-now": { verb: "join-turn" }, edit: { verb: "edit", input },
  };
  for (const [name, verb] of Object.entries(verbs)) assert.deepEqual(plain(actRequest("click-1", record, verb)), requests[name], name);
  assert.equal(actRequest("c", { ...record, queueId: undefined }, { verb: "remove" }).action.queueId, "message-1");
  assert.deepEqual(Object.keys(requests).sort(), ["run", "queue", "join-turn", ...Object.keys(verbs)].sort(), "every request of the contract is covered");
});

test("a reply reads from every server", () => {
  const replies = fixture("replies.json");
  assert.equal(readReceipt(replies.accepted)?.state, "accepted");
  assert.equal(readReceipt(replies.held)?.heldReason, "computer-updating");
  assert.equal(readReceipt(replies["before-message-records"]), null);
  const newer = readReceipt(replies["from-a-newer-server"])!;
  assert.deepEqual([newer.state, newer.heldReason, newer.attempt], ["other", "solar-flare", 2]);
  assert.equal(heldKind(newer.heldReason), "turn", "an unknown reason reads as waiting");
});

test("a history read carries records and settings, each on its own switch", () => {
  const page = fixture("history.json");
  const { records, settings } = readHistory(page);
  assert.deepEqual(records!.map(record => record.state), ["finished", "interrupted", "started", "held"]);
  assert.ok(records![1]!.canRetry && records![1]!.noticeOpen);
  assert.ok(records![2]!.waitingForPerson);
  assert.deepEqual(plain(settings), page.conversationSettings);
  const without = (field: string) => Object.fromEntries(Object.entries(page).filter(([key]) => key !== field));
  const noRecords = without("messageRecordVersion");
  assert.equal(readHistory(noRecords).records, null);
  assert.equal(readHistory(noRecords).settings?.revision, 41);
  const noSettings = without("conversationSettingsVersion");
  assert.equal(readHistory(noSettings).settingsKept, false);
  assert.equal(readHistory(noSettings).settings, null);
  assert.equal(readHistory(noSettings).records?.length, 4);
});

test("a pick names only what changed", () => {
  const picks = fixture("picks.json");
  const model: SettingsPick = { model: { harness: "claude-code", model: "claude-opus-5-6", reasoning: "high", modelOptions: {}, payer: { kind: "credits" } } };
  assert.deepEqual([model, { access: "auto" }, { plan: true }, {}], [picks.model, picks.access, picks.plan, picks.nothing]);
});

test("every refusal and held reason of the contract is known here", () => {
  const table = rust.slice(rust.indexOf("pub const REFUSALS"), rust.indexOf("// ---", rust.indexOf("pub const REFUSALS")));
  const kebab = (name: string) => name.replace(/(?!^)([A-Z])/g, "-$1").toLowerCase();
  const pairs = [...table.matchAll(/\(\s*(?:"([a-z_]+)"|crate::cloud_handoff::([A-Z_]+)),\s*(\w+),?\s*\)/g)]
    .map(([, code, constant, reason]) => [code ?? { IN_PROGRESS: "cloud_handoff_in_progress", CHAT_MOVED: "cloud_chat_moved" }[constant!]!, kebab(reason!)] as const);
  assert.ok(pairs.length > 30);
  assert.deepEqual(Object.fromEntries(pairs), REFUSAL_TABLE);
  assert.deepEqual(refusalOf("new_code"), { reason: "other", code: "new_code" });
  const held = [...rust.slice(rust.indexOf("pub mod held"), rust.indexOf("pub const ALL")).matchAll(/&str = "([a-z-]+)"/g)].map(match => match[1]!);
  assert.equal(held.length, 15);
  assert.deepEqual(held.filter(reason => heldKind(reason) === "turn"), ["turn-running", "earlier-message", "paused-by-person", "being-edited"]);
});
