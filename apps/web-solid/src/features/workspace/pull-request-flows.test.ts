import { test } from "node:test";
import assert from "node:assert/strict";
import { afterRestack, canQueue, place, queueStatus, removal, repositoryQueue, stackActions, stackKey, stackNote, stackRows, stackShown, type MergeQueueEntry, type PullRequestFlows, type PullRequestStack, type Restack } from "./pull-request-flows";

const url = (number: number) => `https://github.com/acme/app/pull/${number}`;
const stack = (behind: number[] = [], numbers = [3, 2, 1]): PullRequestStack => ({
  repository: "acme/app",
  base: "main",
  mergeService: "zuse",
  entries: numbers.map((number) => ({ number, title: `Part ${number}`, url: url(number), headRefName: `part-${number}`, baseRefName: "main", isDraft: false, ...(behind.includes(number) ? { needsRestack: `#${number - 1} below it changed` } : {}) })),
});
const entry = (number: number, state: MergeQueueEntry["state"], extra: Partial<MergeQueueEntry> = {}): MergeQueueEntry => ({
  url: url(number), repository: "acme/app", number, title: `Part ${number}`, state, method: "squash", service: "zuse", stack: "s", addedAt: 1, updatedAt: number, ...extra,
});
const restack = (state: Restack["state"], steps: Restack["items"][number]["step"][], extra: Partial<Restack> = {}): Restack => ({
  id: "r", repository: "acme/app", state, items: steps.map((step, i) => ({ number: i + 1, url: url(i + 1), step })), updatedAt: 10, ...extra,
});
const flows = (queue: MergeQueueEntry[] = [], restacks: Restack[] = []): PullRequestFlows => ({ queue, restacks });

test("a stack says which part needs a restack and offers it", () => {
  const value = stack([2]);
  assert.deepEqual(stackRows(value, flows(), url(3)).map((row) => row.status?.label), [undefined, "Needs restack", undefined]);
  // The row and the button say it already.
  assert.equal(stackNote(value, flows(), url(3)), null);
  assert.deepEqual(stackActions(value, flows(), url(3)), { restack: "#1 below it changed", merge: { kind: "merge" } });
});

test("a running restack shows each step and can't be started twice", () => {
  const running = flows([], [restack("running", ["done", "rebasing", "waiting"])]);
  assert.deepEqual(stackRows(stack([2, 3]), running, url(1)).map((row) => row.status?.label), ["Waiting", "Rebasing", "Restacked"]);
  assert.deepEqual(stackActions(stack([2, 3]), running, url(1)), { restack: undefined, merge: { kind: "off" } });
  assert.equal(stackNote(stack([2]), running, url(1)), null);
});

test("the last of a stack shows it until it is restacked", () => {
  const alone = stack([3], [3]);
  const doing = (state: Restack["state"]) => flows([], [{ ...restack(state, []), items: [{ number: 3, url: url(3), step: "waiting" }] }]);
  assert.equal(stackShown(alone, flows(), url(3), true), true);
  assert.equal(stackActions(alone, flows(), url(3)).restack, "#2 below it changed");
  assert.equal(stackShown(stack([], [3]), doing("running"), url(3), true), true);
  assert.equal(stackShown(stack([], [3]), doing("conflict"), url(3), true), true);
  assert.equal(stackShown(stack([], [3]), doing("done"), url(3), true), false);
  // Merged or closed, there is nothing left to restack.
  assert.equal(stackShown(stack([], [3]), doing("conflict"), url(3), false), false);
  assert.equal(stackShown(stack([], [3]), flows(), url(3), true), false);
});

test("a conflict names the chat resolving it", () => {
  const stopped = flows([], [restack("conflict", ["done", "conflict", "skipped"], { message: "Handed over.", chatId: "c" })]);
  assert.deepEqual(stackRows(stack([2, 3]), stopped, url(1)).map((row) => row.status?.label), ["Needs restack", "Conflict", undefined]);
  assert.deepEqual(stackNote(stack([2, 3]), stopped, url(1)), { text: "Handed over.", tone: "muted", chatId: "c", clear: undefined });
  assert.deepEqual(stackActions(stack([2, 3]), stopped, url(1)), { restack: undefined, merge: { kind: "off" } });
  // Nobody took it, or the chat gave up: it can be tried again.
  const left = flows([], [restack("failed", ["done", "conflict", "skipped"], { message: "Stopped.", chatId: "c" })]);
  assert.equal(stackNote(stack([2, 3]), left, url(1))?.tone, "danger");
  assert.equal(stackNote(stack([2, 3]), left, url(1))?.clear, url(2));
  assert.equal(stackActions(stack([2, 3]), left, url(1)).restack, "#1 below it changed");
});

test("a finished restack clears what it did before the stack is read again", () => {
  const after = afterRestack(stack([2, 3]), restack("done", ["done", "done"]));
  assert.deepEqual(after.entries.map((entry) => !!entry.needsRestack), [true, false, false]);
});

test("a pull request below shows a restack that starts above it", () => {
  const above: Restack = { ...restack("conflict", [], { message: "Handed over.", chatId: "c" }), items: [{ number: 3, url: url(3), step: "conflict" }] };
  assert.equal(stackRows(stack([3]), flows([], [above]), url(1))[0]!.status?.label, "Conflict");
  assert.equal(stackNote(stack([3]), flows([], [above]), url(1))?.text, "Handed over.");
  assert.equal(stackActions(stack([3]), flows([], [{ ...above, state: "running" }]), url(1)).restack, undefined);
});

test("merging a stack keeps the merged ones under the open ones", () => {
  const merging = flows([entry(2, "waitingForChecks"), entry(3, "queued", { position: 2 }), entry(1, "merged")]);
  const rows = stackRows(stack([], [3, 2]), merging, url(3));
  assert.deepEqual(rows.map((row) => [row.number, row.state, row.status?.label]), [[3, "OPEN", "2nd in queue"], [2, "OPEN", "Waiting on checks"], [1, "MERGED", "Merged"]]);
  assert.equal(stackNote(stack([], [3, 2]), merging, url(3)), null);
});

test("a stack that is merging lists each pull request once and can't be merged again", () => {
  // The stack was read before the first one merged.
  const merging = flows([entry(2, "updating", { addedAt: 2 }), entry(3, "queued", { addedAt: 3 }), entry(1, "merged")]);
  assert.deepEqual(stackRows(stack(), merging, url(3)).map((row) => [row.number, row.state]), [[3, "OPEN"], [2, "OPEN"], [1, "MERGED"]]);
  // Stopping starts at the lowest one that can still be taken out.
  assert.deepEqual(stackActions(stack(), merging, url(3)), { restack: undefined, merge: { kind: "stop", url: url(2) } });
  assert.deepEqual(stackActions(stack(), flows([entry(2, "merged"), entry(3, "merging")]), url(3)).merge, { kind: "stop", url: undefined });
  // From the merged one, those above it are still there.
  assert.deepEqual(stackRows(stack([], [1]), merging, url(1)).map((row) => row.number), [3, 2, 1]);
});

test("a merged stack keeps its order from each of its pull requests", () => {
  const done = flows([entry(1, "merged", { addedAt: 1, updatedAt: 7 }), entry(2, "merged", { addedAt: 2, updatedAt: 9 }), entry(3, "merged", { addedAt: 3, updatedAt: 8 })]);
  for (const number of [1, 2, 3]) assert.deepEqual(stackRows(stack([], [number]), done, url(number)).map((row) => [row.number, row.state]), [[3, "MERGED"], [2, "MERGED"], [1, "MERGED"]]);
});

test("a stopped stack gives the reason of the first that couldn't merge", () => {
  const stopped = flows([entry(3, "removed", { reason: "#2 below it didn't merge into main" }), entry(2, "removed", { reason: "Check build failed", headRefOid: "a" }), entry(1, "merged")]);
  // Lists say it on that one, until its next commit.
  assert.deepEqual([removal(stopped, url(2), "a"), removal(stopped, url(2), "b"), removal(stopped, url(3), "a"), removal(stopped, url(1), "a")], ["Check build failed", null, null, null]);
  assert.deepEqual(stackNote(stack([], [3, 2]), stopped, url(3)), { text: "Stopped at #2: Check build failed.", tone: "danger", clear: url(2) });
  assert.deepEqual(stackActions(stack([], [3, 2]), stopped, url(3)).merge, { kind: "merge" });
  // Said once, not on every row that left with it.
  assert.deepEqual(stackRows(stack([], [3, 2]), stopped, url(3)).map((row) => row.status?.label), [undefined, undefined, "Merged"]);
});

test("one waiting on its own says so in its properties, not in its stack too", () => {
  const alone = flows([entry(1, "waitingForChecks", { stack: undefined })]);
  assert.equal(stackRows(stack(), alone, url(1))[2]!.status, undefined);
  assert.equal(stackRows(stack(), alone, url(2))[2]!.status?.label, "Waiting on checks");
});

test("a draft is why a stack can't merge", () => {
  const value = stack();
  value.entries[1]!.isDraft = true;
  assert.deepEqual(stackActions(value, flows(), url(1)).merge, { kind: "off", why: "#2 is a draft" });
});

test("a place in the queue reads as an ordinal", () => {
  assert.deepEqual([1, 2, 3, 4, 11, 12, 13, 21, 112].map((n) => place(n).split(" ")[0]), ["1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st", "112th"]);
});

test("one stacked on another queues only after it", () => {
  assert.equal(canQueue(stack(), flows(), url(1)), true);
  assert.equal(canQueue(stack(), flows(), url(2)), false);
  for (const state of ["queued", "merged"] as const) {
    const value = flows([entry(1, state)]);
    assert.deepEqual([1, 2, 3].map((number) => canQueue(stack(), value, url(number))), [false, true, false]);
  }
});

test("the queue lists what is waiting in one repository, and says why one left", () => {
  const value = flows([entry(1, "queued", { position: 1 }), entry(2, "merged"), entry(3, "removed"), entry(9, "queued", { repository: "acme/other" })]);
  assert.deepEqual(repositoryQueue(value, "Acme/App").map((row) => row.number), [1]);
  assert.deepEqual(queueStatus(entry(1, "removed", { reason: "Changed to a draft" })), { label: "Left the queue", tone: "danger", detail: "Changed to a draft" });
});

test("the stack is read again when something merged or a restack ended, not on every step", () => {
  const before = stackKey(flows([entry(1, "updating"), entry(2, "queued")]), url(2), null);
  assert.equal(stackKey(flows([entry(1, "waitingForChecks"), entry(2, "queued")]), url(2), null), before);
  assert.notEqual(stackKey(flows([entry(1, "merged"), entry(2, "queued")]), url(2), null), before);
});
