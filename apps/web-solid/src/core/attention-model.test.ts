import { describe, test } from "node:test";
import assert from "node:assert/strict";
import type { Chat } from "./protocol";
import type { Zapper } from "./zapper-types";
import {
  ChangeQueue, MAX_TIMER_DELAY_MS, NotificationBaselines, alertGate, alerts, isQuiet, label, matchesFilter, nextDeadline, quietSource,
  sidebarRow, snoozeError, stateOf, takeSearchFilter, targetFor as resolveTarget, threadRoot, timerDelay, tomorrowMorning,
  type AttentionEntry, type AttentionPolicy, type AttentionTarget, type AttentionView, type Baseline, type ZapperBinding,
} from "./attention-model";

const chat = (id: string, threadId?: string, parentChatId?: string, extra: Partial<Chat> = {}) =>
  ({ id, threadId, parentChatId, deviceId: "home", archived: false, ...extra }) as unknown as Chat;
const chats = (...list: Chat[]) => Object.fromEntries(list.map(c => [c.id, c]));
const captain = {
  id: "z", config: { homeDeviceId: "home" }, coordinatorChatId: "zapper-z-2", previousCoordinatorChats: ["zapper-z-1"],
  workers: [{ chatId: "zapper-worker-a" }], issues: [{ threads: ["finished"] }],
} as unknown as Zapper;
const captainTarget: AttentionTarget = { kind: "zapper", homeDeviceId: "home", zapperId: "z" };
const view = (all: Record<string, Chat>, entries: AttentionEntry[], workerMode: "captainOnly" | "expanded" = "captainOnly", zappers = [captain], bindings: ZapperBinding[] = []): AttentionView => ({
  chats: all, zappers, workerMode, entries, bindings,
});
const targetFor = (id: string, all: Record<string, Chat>, zappers: Zapper[]) => resolveTarget(view(all, [], "captainOnly", zappers), id);
const settled = (changeId = "s"): AttentionPolicy => ({ mode: "settled", changeId });

describe("attention model (mirrors crates/protocol/src/attention.rs)", () => {
  test("expiry is derived from the clock", () => {
    const at = Date.parse("2026-12-01T00:00:00Z");
    const snoozed: AttentionPolicy = { mode: "snoozed", until: "2026-12-01T00:00:00Z", changeId: "c" };
    assert.equal(isQuiet(snoozed, at - 1), true);
    assert.equal(isQuiet(snoozed, at), false);
    assert.deepEqual(stateOf(settled(), Number.MAX_SAFE_INTEGER), { mode: "settled" });
    assert.equal(snoozeError(at, at), "Choose a time in the future.");
    // No arbitrary maximum: years ahead is fine; invalid input is not.
    assert.equal(snoozeError(at + 5 * 366 * 86_400_000, at), null);
    assert.notEqual(snoozeError(Number.NaN, at), null);
    assert.notEqual(snoozeError(new Date("2026-13-45T99:00").getTime(), at), null);
    // Timers are bounded: a 40-day snooze re-arms after a day instead of overflowing setTimeout.
    assert.equal(timerDelay(at + 40 * 86_400_000, at), MAX_TIMER_DELAY_MS);
    assert.ok(MAX_TIMER_DELAY_MS < 2 ** 31 - 1);
    assert.equal(timerDelay(at - 5, at), 0);
    assert.equal(snoozeError(at + 3_600_000, at), null);
    const entries: AttentionEntry[] = [
      { target: { kind: "thread", threadId: "a" }, policy: settled() },
      { target: { kind: "thread", threadId: "b" }, policy: { mode: "snoozed", until: new Date(at + 500).toISOString(), changeId: "b" } },
      { target: { kind: "cloudWorkspace", workspaceId: "w" }, policy: { mode: "snoozed", until: new Date(at + 300).toISOString(), changeId: "w" } },
    ];
    assert.equal(nextDeadline(entries, at), at + 300);
    assert.equal(nextDeadline(entries, at + 600), null);
  });

  test("tabs share the root, parents are followed separately, cycles end", () => {
    const all = chats(chat("root"), chat("self", "self"), chat("tab", "root"), chat("side", undefined, "tab"), chat("a", "b"), chat("b", "a"));
    assert.equal(threadRoot("tab", all), "root");
    assert.equal(threadRoot("self", all), "self");
    assert.equal(threadRoot("side", all), "side");
    assert.equal(threadRoot("a", all), null);
    assert.equal(threadRoot("missing", all), null);
    const v = view(all, [{ target: { kind: "thread", threadId: "root" }, policy: settled() }], "expanded");
    assert.deepEqual(quietSource(v, "tab", 0), { kind: "thread", threadId: "root" });
    assert.notEqual(quietSource(v, "side", 0), null, "side chats inherit their parent's quiet state");
    assert.equal(quietSource(v, "a", 0), null);
  });

  test("the captain target is stable across fresh conversations and silences members", () => {
    const all = chats(chat("zapper-z-1"), chat("zapper-z-2"), chat("captain-tab", "zapper-z-1"), chat("zapper-worker-a"), chat("worker-tab", "zapper-worker-a"), chat("finished"), chat("plain"));
    for (const id of ["zapper-z-1", "zapper-z-2", "captain-tab"]) assert.deepEqual(targetFor(id, all, [captain]), captainTarget, id);
    const v = view(all, [{ target: captainTarget, policy: settled() }], "expanded");
    for (const id of ["zapper-z-2", "captain-tab", "zapper-worker-a", "worker-tab", "finished"]) assert.deepEqual(quietSource(v, id, 0), captainTarget, id);
    assert.equal(quietSource(v, "plain", 0), null);
    const perWorker = view(all, [{ target: { kind: "thread", threadId: "zapper-worker-a" }, policy: settled() }], "expanded");
    assert.notEqual(quietSource(perWorker, "worker-tab", 0), null);
    assert.equal(quietSource(perWorker, "zapper-z-2", 0), null);
  });

  test("captain-only hides worker rows and alerts; side chats never alert (parity with desktop)", () => {
    const all = chats(chat("zapper-z-2"), chat("zapper-worker-a"), chat("worker-tab", "zapper-worker-a"), chat("plain"), chat("side", undefined, "plain"), chat("voice-orchestrator-x"));
    const only = view(all, []);
    const expanded = view(all, [], "expanded");
    assert.equal(sidebarRow(only, "zapper-worker-a", 0), false);
    assert.equal(alerts(only, "worker-tab", 0), false, "tabs of a worker are workers too");
    assert.equal(sidebarRow(expanded, "zapper-worker-a", 0), true);
    assert.equal(alerts(expanded, "zapper-worker-a", 0), true);
    for (const v of [only, expanded]) {
      assert.equal(alerts(v, "zapper-z-2", 0), true);
      assert.equal(alerts(v, "plain", 0), true);
      assert.equal(alerts(v, "side", 0), false);
      assert.equal(alerts(v, "voice-orchestrator-x", 0), false);
      assert.equal(alerts(v, "missing", 0), false);
    }
    const quietCaptain = view(all, [{ target: captainTarget, policy: settled() }], "expanded");
    assert.equal(alerts(quietCaptain, "zapper-worker-a", 0), false);
  });

  test("labels, presets and search filters", () => {
    assert.equal(label({ mode: "settled" }, 0), "Settled");
    assert.equal(label({ mode: "active" }, 0), null);
    assert.match(label({ mode: "snoozed", until: Date.now() + 60_000 }, Date.now()) ?? "", /^Snoozed until/);
    const morning = new Date(tomorrowMorning(new Date(2026, 10, 30, 23, 30)));
    assert.equal(morning.getDate(), 1);
    assert.equal(morning.getHours(), 9);
    assert.deepEqual(takeSearchFilter(["deploy", "is:settled", "fix"]), { filter: "settled", terms: ["deploy", "fix"] });
    assert.deepEqual(takeSearchFilter(["is:nope"]), { filter: null, terms: ["is:nope"] });
    assert.equal(matchesFilter("quiet", { mode: "snoozed", until: 1 }, false), true);
    assert.equal(matchesFilter("active", { mode: "active" }, true), false);
    assert.equal(matchesFilter("archived", { mode: "active" }, true), true);
  });

  test("archived conversations never alert; remote captains and workers resolve without the home catalog", () => {
    const all = chats(chat("zapper-z-1", undefined, undefined, { deviceId: "home" }), chat("bound-worker"), chat("old", undefined, undefined, { archived: true }), chat("old-tab", "old"));
    for (const mode of ["captainOnly", "expanded"] as const) {
      assert.equal(alerts(view(all, [], mode), "old", 0), false);
      assert.equal(alerts(view(all, [], mode), "old-tab", 0), false, "a tab of an archived root");
    }
    const quiet: AttentionEntry[] = [{ target: captainTarget, policy: settled() }];
    const bindings: ZapperBinding[] = [{ chatId: "bound-worker", homeDeviceId: "home", zapperId: "z", role: "worker" }];
    // No catalog: the stored captain policy and the synced binding still resolve.
    const offline = view(all, quiet, "expanded", [], bindings);
    assert.deepEqual(resolveTarget(offline, "zapper-z-1"), captainTarget);
    assert.equal(alerts(offline, "zapper-z-1", 0), false);
    assert.equal(sidebarRow(offline, "bound-worker", 0), false);
    assert.equal(alerts(offline, "bound-worker", 0), false);
    assert.equal(sidebarRow(view(all, [], "captainOnly", [], bindings), "bound-worker", 0), false, "captain-only hides bound workers");
    // An unidentifiable coordinator is never repurposed as a thread target.
    assert.equal(resolveTarget(view(all, [], "expanded", []), "zapper-z-1"), null);
  });

  test("a lost change, a queued newer choice and early or stale snapshots", () => {
    const t: AttentionTarget = { kind: "thread", threadId: "t" };
    const stored = (changeId: string, mode: "active" | "settled" = "active"): AttentionEntry[] => [{ target: t, policy: { mode, changeId } }];
    const q = new ChangeQueue<null>();
    const first = q.begin(t, { mode: "settled", changeId: "a" }, null, stored("v5"))!;
    assert.equal(first.expectedChangeId, "v5");
    assert.deepEqual(q.resolve("a", "lost"), { kind: "idle" });
    assert.equal(q.begin(t, { mode: "active", changeId: "b" }, null, stored("v5")), null);
    // Missing id equal to the base, or a stale different id: neither decides; `a` is re-sent unchanged.
    for (const snapshot of [stored("v5"), stored("v4"), stored("other", "settled")]) {
      q.resolve("a", "lost");
      const decided = q.reconcile(snapshot);
      assert.equal(decided.length, 1);
      assert.equal(decided[0]!.kind, "resend");
      assert.deepEqual(q.overlay().map(e => e.policy.changeId), ["b"], "the latest intent stays shown");
    }
    // The old request lands after all; `b` goes out against it and wins.
    const next = q.resolve("a", "applied");
    assert.ok(next.kind === "resolved" && next.send?.change.expectedChangeId === "a" && next.send.change.policy.changeId === "b");
    q.resolve("b", "applied");
    assert.ok(q.empty);
    assert.deepEqual(q.resolve("a", "applied"), { kind: "idle" }, "stale replies are ignored");
    // Only a definitive conflict drops queued intent.
    q.begin(t, { mode: "settled", changeId: "c" }, null, stored("b"));
    q.begin(t, { mode: "active", changeId: "d" }, null, stored("b"));
    const conflict = q.resolve("c", "conflict");
    assert.ok(conflict.kind === "resolved" && conflict.dropped && !conflict.send && q.empty);
    // Undo replaces exactly what it wrote.
    q.begin(t, { mode: "active", changeId: "e" }, null, stored("b"));
    assert.equal(q.beginUndo(t, { mode: "settled", changeId: "u" }, null, "b", stored("b")), "pending");
    q.resolve("e", "applied");
    assert.equal(q.beginUndo(t, { mode: "settled", changeId: "u" }, null, "b", stored("e")), "superseded");
    assert.equal((q.beginUndo(t, { mode: "settled", changeId: "u" }, null, "e", stored("e")) as { expectedChangeId: string }).expectedChangeId, "e");
  });

  test("notification baselines: late quiet completions stay silent, genuine later ones cue", () => {
    const row = (turn: string | null, completedAt: number | null, updatedAt: number, indicator: Baseline["indicator"] = "none"): Baseline =>
      ({ indicator, lastCompletedTurn: turn, fresh: true, automatic: false, completedAt, updatedAt });
    const all = chats(chat("zapper-z-1"), chat("zapper-worker-a"));
    const worker: AttentionTarget = { kind: "thread", threadId: "zapper-worker-a" };
    const oldSnooze: AttentionEntry = { target: worker, policy: { mode: "snoozed", until: new Date(100).toISOString(), changeId: "w" } };
    const settledCaptain = view(all, [oldSnooze, { target: captainTarget, policy: settled("c") }], "expanded");
    const reopened = view(all, [oldSnooze, { target: captainTarget, policy: { mode: "active", changeId: "r" } }], "expanded");
    const b = new NotificationBaselines();
    const see = (v: AttentionView, r: Baseline, at: number) => b.observe("zapper-worker-a", r, alertGate(v, "zapper-worker-a", at), at);
    assert.equal(see(settledCaptain, row(null, null, 50, "working"), 50), null);
    // Captain reopens; the gate carries the worker's old deadline, which must not backdate the cutoff.
    assert.equal(alertGate(reopened, "zapper-worker-a", 300).since, 100);
    assert.equal(see(reopened, row(null, null, 290, "working"), 300), null);
    assert.equal(see(reopened, row("quiet", 200, 305), 306), null, "completed while the captain was settled");
    assert.equal(see(reopened, row("new", 320, 320), 321), "done");
    // A pure expiry with no observation at the deadline uses the deadline as the cutoff.
    const snoozedOnly = (until: number) => view(chats(chat("plain")), [{ target: { kind: "thread", threadId: "plain" }, policy: { mode: "snoozed", until: new Date(until).toISOString(), changeId: "s" } }]);
    const e = new NotificationBaselines();
    const v = snoozedOnly(1000);
    e.observe("plain", row(null, null, 500, "working"), alertGate(v, "plain", 500), 500);
    assert.equal(e.observe("plain", row("t", 1004, 1004), alertGate(v, "plain", 1005), 1005), "done");
    const f = new NotificationBaselines();
    f.observe("plain", row(null, null, 500, "working"), alertGate(v, "plain", 500), 500);
    assert.equal(f.observe("plain", row("t", 999, 1003), alertGate(v, "plain", 1005), 1005), null);
  });
});
