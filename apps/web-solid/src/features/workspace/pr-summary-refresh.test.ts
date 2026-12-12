import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { refreshPrSummaries, summaryKey, summaryRequests, type PrSummaryRequest } from "./pr-summary-refresh";
import { sumPrCounts } from "./linked-prs";
import type { OwnedPullRequest } from "./types";

function fakeClock() {
  let now = 0, id = 0;
  const timers = new Map<number, { at: number; callback: () => void }>();
  return {
    now: () => now,
    setTimer(callback: () => void, delay: number) { const key = ++id; timers.set(key, { at: now + delay, callback }); return key; },
    clearTimer(key: unknown) { timers.delete(key as number); },
    advance(delta: number) {
      now += delta;
      for (const [key, task] of [...timers]) if (task.at <= now) { timers.delete(key); task.callback(); }
    },
    get pending() { return timers.size; },
  };
}
const settle = async () => { for (let i = 0; i < 4000; i++) await Promise.resolve(); };
const requests = (count: number): PrSummaryRequest[] => Array.from({ length: count }, (_, i) => ({ key: `pr-${i}`, url: `https://github.com/org/repo/pull/${i}`, targetDeviceId: null }));

describe("background PR summaries", () => {
  test("all 500 summaries load with at most four reads and complete totals", async () => {
    const clock = fakeClock();
    let active = 0, maximum = 0;
    const metadata: Record<string, { additions: number; deletions: number }> = {};
    const rows = requests(500);
    const refresh = refreshPrSummaries(rows, async () => {
      active++; maximum = Math.max(maximum, active);
      await Promise.resolve(); active--;
      return { additions: 2, deletions: 1 };
    }, (request, detail) => { metadata[request.url] = detail; }, { clock });
    assert.equal(sumPrCounts(rows, metadata), null);
    await settle();
    assert.equal(maximum, 4);
    assert.equal(Object.keys(metadata).length, 500);
    assert.deepEqual(sumPrCounts(rows, metadata), { additions: 1000, deletions: 500 });
    refresh.cancel(); assert.equal(clock.pending, 0);
  });

  test("reads repeat after a failed attempt or changed credentials without a URL change", async () => {
    const clock = fakeClock();
    let calls = 0;
    const published: number[] = [];
    const refresh = refreshPrSummaries(requests(1), async () => {
      if (++calls === 1) throw new Error("Account changed.");
      return calls;
    }, (_, value) => published.push(value), { clock });
    await settle(); assert.equal(calls, 1);
    clock.advance(60_000); await settle();
    assert.deepEqual(published, [2]);
    clock.advance(60_000); await settle();
    assert.deepEqual(published, [2, 3]);
    refresh.cancel();
  });

  test("cancellation is final and ignores late replies", async () => {
    const clock = fakeClock();
    let resolve!: (value: number) => void;
    let published = 0;
    const refresh = refreshPrSummaries(requests(1), () => new Promise<number>(done => { resolve = done; }), () => published++, { clock });
    await settle(); refresh.cancel(); resolve(1); await settle();
    clock.advance(120_000); await settle();
    assert.equal(published, 0); assert.equal(clock.pending, 0);
  });

  test("immediate cancellation never starts a queued read", async () => {
    const clock = fakeClock();
    let calls = 0;
    const refresh = refreshPrSummaries(requests(5), async () => ++calls, () => {}, { clock });
    refresh.cancel(); await settle();
    assert.equal(calls, 0); assert.equal(clock.pending, 0);
  });

  test("a stalled read cannot prevent other keys loading", async () => {
    const clock = fakeClock();
    const published: string[] = [];
    const refresh = refreshPrSummaries(requests(3), request => request.key === "pr-0" ? new Promise<number>(() => {}) : Promise.resolve(1),
      request => published.push(request.key), { clock, concurrency: 1 });
    await settle(); clock.advance(30_000); await settle();
    assert.deepEqual(published, ["pr-1", "pr-2"]);
    refresh.cancel();
  });

  test("identical URLs on two devices keep independent routing and metadata", () => {
    const url = "https://github.com/org/repo/pull/1";
    const owned = (chat: string, workspaceId?: string): OwnedPullRequest => ({ chatKey: `chat:${chat}`, url, number: 1, repository: "org/repo", title: "PR", state: "open", claimedBy: "created", claimedAt: 1, workspaceId });
    const chats = { a: { deviceId: "remote-a", archived: false }, b: { deviceId: "remote-b", archived: false } };
    const rows = summaryRequests([owned("a"), owned("b"), owned("cloud", "cloud-1")], [{ deviceId: "remote-a", changeRequest: { url } }], chats, "local");
    assert.equal(rows.length, 3);
    assert.deepEqual(new Set(rows.map(row => row.targetDeviceId)), new Set([null, "remote-a", "remote-b"]));
    const metadata = { [summaryKey(url, "remote-a")]: { additions: 900, deletions: 0 } };
    assert.deepEqual(sumPrCounts([{ url, targetDeviceId: "remote-a" }], metadata), { additions: 900, deletions: 0 });
    assert.equal(sumPrCounts([{ url, targetDeviceId: "remote-b" }], metadata), null);
  });
});
