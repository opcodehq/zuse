import assert from "node:assert/strict";
import test from "node:test";
import type { SessionMessageEntry } from "@/core/protocol";
import type { MessageRecord } from "./contract";
import { toStop } from "./stop";

const record = (messageId: string, state: string, acceptedAt = 1, more: Partial<MessageRecord> = {}) =>
  ({ messageId, sessionId: "s", state, attempt: 1, waitingForPerson: false, noticeOpen: false, canRetry: false, revision: 1, acceptedAt, intent: "run", input: { text: messageId, attachments: [] }, ...more }) as MessageRecord;
const entry = (id: string, role: string, status?: string) => ({ id, role, createdAt: 1, deviceId: "", parts: [], status }) as unknown as SessionMessageEntry;

test("a Stop names the message whose turn runs, not one sent to wait behind it", () => {
  const behind = record("behind", "held", 9, { intent: "queue", heldReason: "turn-running" });
  for (const state of ["accepted", "delivered", "started"]) assert.equal(toStop([record("runs", state), behind], []), "runs", state);
  assert.equal(toStop([record("runs", "started"), record("sent since", "accepted", 5)], []), "runs");
  assert.equal(toStop([record("waits for its computer", "held", 1, { heldReason: "computer-asleep" })], []), "waits for its computer");
});

test("a message that is over is never named: its Stop would end nothing", () => {
  const over = ["interrupted", "finished", "cancelled", "failed"].map((state, at) => record(state, state, at));
  assert.equal(toStop(over, []), null);
  assert.equal(toStop([...over, record("next", "accepted", 9)], []), "next");
  // Its record was read before the turn ended, and the transcript has the end.
  const turn = (status: string) => [entry("a", "user"), entry("r1", "assistant", "complete"), entry("r2", "assistant", status)];
  for (const status of ["complete", "aborted"]) assert.equal(toStop([record("a", "started")], turn(status)), null, status);
  assert.equal(toStop([record("a", "started")], turn("streaming")), "a", "an earlier part of the reply says nothing");
});

test("an Intern's own turn has no message to name", () => {
  assert.equal(toStop([], [entry("own", "assistant", "streaming")]), null);
  assert.equal(toStop([record("asks", "held", 1, { heldReason: "needs-credits" })], []), null);
});
