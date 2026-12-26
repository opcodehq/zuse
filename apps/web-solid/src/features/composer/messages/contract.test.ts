import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import test from "node:test";
import { CODES } from "./codes";
import { unrun } from "./unrun";
import { listedRecords, queuePlace, type MessageRecord, actOf, applyPick, codeWords, clearsByItself, contentOf, heldLabel, needsPerson, notice, onItsWay, queuedRecords, readReceipt, readRecords, readRefusal, referenceOf, refusalWords, submitOf, type Verb } from "./contract";

// The same files the Rust contract is held to (crates/protocol/tests/message_contract.rs), so the two can't drift.
const protocol = new URL("../../../../../../crates/protocol/", import.meta.url);
// eslint-disable-next-line @typescript-eslint/no-explicit-any -- fixtures are JSON
const fixture = (name: string) => Object.fromEntries(Object.entries(JSON.parse(readFileSync(new URL(`fixtures/messages/${name}`, protocol), "utf8"))).filter(([key]) => !key.startsWith("_"))) as Record<string, any>;
const rust = readFileSync(new URL("src/messages.rs", protocol), "utf8");
const requests = fixture("requests.json");

test("the wire types are the ones the fixtures say", () => {
  execFileSync("node", [new URL("../../../../scripts/gen-messages.mjs", import.meta.url).pathname, "--check"], { stdio: "pipe" });
});

test("a message is written as the contract's submit, whatever was asked for", () => {
  for (const [name, { body }] of Object.entries(requests).filter(([name]) => name.startsWith("submit-")))
    assert.deepEqual(JSON.parse(JSON.stringify(submitOf(body.messageId, contentOf(body.content.text, body.content.computerFiles, body.content.attachments), body.settings ?? null, body.intent))), body, name);
});

test("an act is written as the contract's, and names the version only where the server compares it", () => {
  const { content } = requests["act-edit"].body;
  const verbs: Verb[] = [{ verb: "cancel" }, { verb: "retry" }, { verb: "dismiss" }, { verb: "send-now" }, { verb: "join-turn" }, { verb: "edit", content }, { verb: "move", toIndex: 0 }];
  for (const verb of verbs) assert.deepEqual(actOf(verb, 3), requests[`act-${verb.verb}`].body, verb.verb);
  assert.deepEqual(Object.keys(requests).filter(name => name.startsWith("act-")).sort(), verbs.map(verb => `act-${verb.verb}`).sort(), "every act of the contract is covered");
});

test("every reply reads as the contract says: a receipt, a refusal, or no answer", () => {
  const read = (reply: unknown) => (readReceipt(reply) ? "receipt" : readRefusal(reply) ? "refused" : "none");
  for (const [name, reply] of Object.entries(fixture("replies.json"))) assert.equal(read(reply), reply.answer, name);
  for (const [name, reply] of Object.entries(fixture("refusals.json"))) {
    assert.equal(read(reply), "refused", name);
    assert.ok(refusalWords(reply.body).length > 10, name);
  }
  const known = Object.entries(fixture("refusals.json")).filter(([name]) => name !== "from-a-newer-server").map(([, reply]) => (reply as { body: { reason: string } }).body.reason);
  assert.deepEqual(known.filter(reason => refusalWords({ reason, code: "" }).startsWith("Something went wrong")), [], "every reason of the contract has its own words");
  assert.equal(refusalWords({ reason: "moon-phase", code: "c" }), "Something went wrong. (moon-phase)");
  for (const reply of [null, "", new Error("timeout"), { status: 200 }, { body: { messageId: "m", state: "accepted" } }]) assert.equal(read(reply), "none");
});

test("records read as the server wrote them, and say what the chat shows", () => {
  const pages = fixture("records.json");
  for (const [name, page] of Object.entries(pages)) assert.deepEqual(readRecords({ status: 200, body: page }), { ...page }, name);
  const { records, settings } = readRecords({ status: 200, body: pages.first })!;
  assert.deepEqual(records.map(record => record.state), ["finished", "interrupted", "started", "held"]);
  assert.deepEqual(records.filter(onItsWay).map(record => record.messageId), ["asking"]);
  assert.deepEqual(queuedRecords(records).map(record => [record.messageId, record.queueId]), [["waiting", "queue-1"]]);
  assert.deepEqual(notice(records), { messageId: "interrupted", title: "Computer lost this turn", subtitle: "The computer restarted while the agent worked. Retry to send your message again.", retry: true, failed: false, code: "runtime_lost" });
  assert.deepEqual(settings.fixed, ["access"]);
  assert.equal(pages.more.more, true);
  for (const reply of [{ status: 404, body: pages.first }, { status: 200, body: { messages: [] } }, { status: 200, body: "<html>" }]) assert.equal(readRecords(reply), null);
});

test("every held reason of the contract is known here", () => {
  const held = [...(from => rust.slice(from, rust.indexOf("pub const ALL", from)))(rust.indexOf("pub mod held")).matchAll(/&str = "([a-z-]+)"/g)].map(match => match[1]!);
  assert.ok(held.length >= 15);
  // The shared table's waiting reasons and the two the queue shows pass by themselves; everything else is said.
  assert.deepEqual(held.filter(reason => !clearsByItself(reason)).sort(), held.filter(reason => CODES[reason]!.class !== "waiting" && reason !== "being-edited" && reason !== "paused-by-person").sort());
  assert.ok(["turn-running", "computer-asleep", "computer-starting", "being-edited", "paused-by-person"].every(clearsByItself));
  assert.ok(["plan-or-credits-needed", "computer-needs-attention", "sender-access-changed"].every(reason => !clearsByItself(reason)));
  assert.deepEqual(held.filter(reason => !CODES[reason]), [], "each has its words");
  assert.equal(heldLabel("plan-or-credits-needed"), "A plan or more credits are needed to run this. (plan-or-credits-needed)");
  assert.deepEqual([heldLabel("turn-running"), heldLabel("computer-asleep")], [null, null], "its turn and a sleeping computer need no words");
  assert.equal(codeWords("no-answer"), "The server has not answered yet. Still sending. (no-answer)");
});

test("a pick changes only what was picked", () => {
  const base = { harness: "codex", model: "m", reasoning: "high", sandbox: "workspace-write", plan: false };
  assert.deepEqual(applyPick(base, { plan: true }), { ...base, plan: true });
  assert.deepEqual(applyPick(base, { model: { harness: "codex", model: "mini", modelOptions: {} } }), { ...base, payer: undefined, model: "mini", modelOptions: {}, reasoning: null });
  assert.equal(applyPick(base, null).model, "m");
});

test("a message's reference is the one the server and the computer compute", async () => {
  const vectors = JSON.parse(readFileSync(new URL("../../../../../../crates/message-trace/fixtures/references.json", import.meta.url), "utf8")) as { messageId: string; ref: string }[];
  assert.ok(vectors.length > 0);
  for (const { messageId, ref } of vectors) assert.equal(await referenceOf(messageId), ref);
});

test("the server's placement decides what a held message looks like", () => {
  const held = (messageId: string, intent: string, heldReason: string) => ({ messageId, state: "held", intent, heldReason, acceptedAt: 1, input: { text: messageId } }) as unknown as Parameters<typeof onItsWay>[0];
  const records = [held("asleep", "run", "computer-asleep"), held("credits", "run", "plan-or-credits-needed"), held("next", "queue", "turn-running"), held("files", "queue", "turn-running"), held("blocked", "queue", "computer-needs-attention")];
  // Placed to run: thinking only, never a queue row with Edit and Remove, also while its computer wakes.
  assert.deepEqual(queuedRecords(records).map(record => record.messageId), ["next", "files", "blocked"]);
  assert.deepEqual(records.filter(onItsWay).map(record => record.messageId), ["asleep", "credits"]);
  // Held for a person: the reason is shown with its code, not only the thinking indicator.
  assert.equal(needsPerson(records)?.messageId, "credits");
  assert.equal(needsPerson([records[0]!, records[2]!]), null);
  // A reason this app has never heard of is said too, as the general words and the server's word.
  assert.equal(needsPerson([held("new", "run", "solar-flare")])?.messageId, "new");
  assert.equal(heldLabel("solar-flare"), "Something went wrong. (solar-flare)");
  assert.equal(heldLabel("plan-or-credits-needed"), "A plan or more credits are needed to run this. (plan-or-credits-needed)");
});

test("what an Intern delivers by itself is never the person's: not in the queue, no notice, not shown as written", () => {
  const record = (messageId: string, origin: string | undefined, more: Partial<MessageRecord> = {}) =>
    ({ messageId, sessionId: "s", state: "held", intent: "queue", heldReason: "turn-running", attempt: 1, waitingForPerson: false, noticeOpen: false, canRetry: false, revision: 1, acceptedAt: 1, origin, input: { text: messageId, attachments: [] }, ...more }) as MessageRecord;
  const others = ["app", "chat", "launch", "thread", "automation", "pull-request", "a-new-word", undefined];
  const internal = ["report", "own-thread", "self-started"];
  const waiting = [...internal, ...others].map((origin, position) => record(`${origin}`, origin, { position }));
  assert.deepEqual(listedRecords(waiting).map(item => item.messageId), others.map(String));
  // A move names the server's place, past the hidden ones.
  assert.deepEqual([0, 1].map(index => queuePlace(waiting, index)), [3, 4]);
  for (const origin of [...internal, ...others]) {
    const ended = [record("x", origin, { state: "failed", noticeOpen: true, canRetry: true })];
    assert.equal(notice(ended) !== null, !internal.includes(origin!), `notice for ${origin}`);
    assert.equal(unrun(ended, new Set()).length === 1, !internal.includes(origin!), `shown for ${origin}`);
  }
});
