import assert from "node:assert/strict";
import test from "node:test";
import type { SessionMessageEntry } from "@/core/protocol";
import type { MessageRecord } from "./contract";
import { notice } from "./contract";
import { endedWords, placed, settled, unrun } from "./unrun";

const record = (messageId: string, state: string, more: Partial<MessageRecord> = {}) =>
  ({ messageId, sessionId: "s", state, attempt: 1, waitingForPerson: false, noticeOpen: false, canRetry: false, revision: 1, acceptedAt: 1, intent: "run", input: { text: messageId, attachments: [] }, ...more }) as MessageRecord;
const entry = (id: string, createdAt: number) => ({ id, role: "user", createdAt, deviceId: "", parts: [] }) as unknown as SessionMessageEntry;
const ids = (rows: readonly { messageId?: string; id?: string }[]) => rows.map(row => row.messageId ?? row.id);

test("a message that ended without starting is never settled, whoever dealt with its notice", () => {
  for (const state of ["failed", "interrupted"]) {
    assert.equal(settled(record("a", state)), false);
    assert.equal(settled(record("a", state, { startedAt: 5, noticeOpen: true })), false);
    assert.equal(settled(record("a", state, { startedAt: 5 })), true);
  }
  for (const state of ["finished", "cancelled"]) assert.equal(settled(record("a", state)), true);
  for (const state of ["accepted", "held", "delivered", "started"]) assert.equal(settled(record("a", state)), false);
});

test("every message that ended without a transcript row is shown, and none that has one", () => {
  const records = [
    record("second", "failed", { acceptedAt: 20 }), record("first", "interrupted", { noticeOpen: true, acceptedAt: 10 }),
    record("in the transcript", "interrupted", { noticeOpen: true }), record("ran", "failed", { startedAt: 5 }),
    record("done", "finished"), record("waits", "held"), record("runs", "started"),
  ];
  assert.deepEqual(ids(unrun(records, new Set(["in the transcript"]))), ["first", "second"]);
});

test("it stands where it was sent, between the turns around it", () => {
  const entries = [entry("a", 10), entry("reply", 12), entry("b", 30)];
  assert.deepEqual(ids(placed(entries, [entry("lost", 20), entry("lost too", 21), entry("last", 40)])), ["a", "reply", "lost", "lost too", "b", "last"]);
  assert.deepEqual(ids(placed(entries, [entry("before", 1)])), ["before", "a", "reply", "b"]);
  assert.deepEqual(ids(placed([], [entry("only", 1)])), ["only"]);
});

test("why it ended is said in its own words, and Retry only where the server takes one", () => {
  assert.equal(endedWords(record("a", "interrupted", { outcomeCode: "runtime_lost", canRetry: true })).title, "Computer lost this turn");
  assert.match(endedWords(record("a", "failed", { outcomeCode: "a-new-word", canRetry: true })).next, /Retry/);
  for (const outcomeCode of [undefined, "not_started"]) assert.doesNotMatch(endedWords(record("a", "failed", { outcomeCode })).next, /Retry/);
});

test("a message stopped before the agent read it says so, and is nowhere called failed", () => {
  const stopped = record("a", "interrupted", { outcomeCode: "stopped", canRetry: true, noticeOpen: true });
  assert.deepEqual(ids(unrun([stopped], new Set())), ["a"]);
  assert.deepEqual(endedWords(stopped), { title: "Message stopped", next: "It was stopped before the agent read it. Retry to send it again." });
  assert.deepEqual(endedWords({ ...stopped, canRetry: false }), { title: "Message stopped", next: "Send it as a new message." });
  // The same words above the composer, when the transcript has the message.
  const above = notice([stopped])!;
  assert.deepEqual([above.title, above.failed, above.retry], ["Message stopped", false, true]);
});
