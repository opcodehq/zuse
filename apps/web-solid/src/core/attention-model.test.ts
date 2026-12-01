import { describe, test } from "node:test";
import assert from "node:assert/strict";
import type { Chat } from "./protocol";
import type { Zapper } from "./zapper-types";
import {
  compactDeadline, ChangeQueue, MAX_TIMER_DELAY_MS, NotificationBaselines, alertGate, alerts, isQuiet, label, matchesFilter, nextDeadline, policyState, quietSource,
  sidebarRow, toPolicy, snoozeError, stateOf, takeSearchFilter, targetFor as resolveTarget, threadRoot, timerDelay, tomorrowMorning, undoRequest,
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
const view = (all: Record<string, Chat>, entries: AttentionEntry[], zappers = [captain], bindings: ZapperBinding[] = []): AttentionView => ({
  chats: all, zappers, entries, bindings,
});
const targetFor = (id: string, all: Record<string, Chat>, zappers: Zapper[]) => resolveTarget(view(all, [], zappers), id);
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
    const v = view(all, [{ target: { kind: "thread", threadId: "root" }, policy: settled() }]);
    assert.deepEqual(quietSource(v, "tab", 0), { kind: "thread", threadId: "root" });
    assert.notEqual(quietSource(v, "side", 0), null, "side chats inherit their parent's quiet state");
    assert.equal(quietSource(v, "a", 0), null);
  });

  test("the captain target is stable across fresh conversations and silences members", () => {
    const all = chats(chat("zapper-z-1"), chat("zapper-z-2"), chat("captain-tab", "zapper-z-1"), chat("zapper-worker-a"), chat("worker-tab", "zapper-worker-a"), chat("finished"), chat("plain"));
    for (const id of ["zapper-z-1", "zapper-z-2", "captain-tab"]) assert.deepEqual(targetFor(id, all, [captain]), captainTarget, id);
    const v = view(all, [{ target: captainTarget, policy: settled() }]);
    for (const id of ["zapper-z-2", "captain-tab", "zapper-worker-a", "worker-tab", "finished"]) assert.deepEqual(quietSource(v, id, 0), captainTarget, id);
    assert.equal(quietSource(v, "plain", 0), null);
    const perWorker = view(all, [{ target: { kind: "thread", threadId: "zapper-worker-a" }, policy: settled() }]);
    assert.notEqual(quietSource(perWorker, "worker-tab", 0), null);
    assert.equal(quietSource(perWorker, "zapper-z-2", 0), null);
  });

  test("workers keep rows and alerts unless explicitly quiet; side chats never alert (parity with desktop)", () => {
    const all = chats(chat("zapper-z-2"), chat("zapper-worker-a"), chat("worker-tab", "zapper-worker-a"), chat("plain"), chat("side", undefined, "plain"), chat("voice-orchestrator-x"));
    const plain = view(all, []);
    assert.equal(sidebarRow(plain, "zapper-worker-a", 0), true);
    assert.equal(alerts(plain, "zapper-worker-a", 0), true);
    assert.equal(alerts(plain, "worker-tab", 0), true);
    {
      const v = plain;
      assert.equal(alerts(v, "zapper-z-2", 0), true);
      assert.equal(alerts(v, "plain", 0), true);
      assert.equal(alerts(v, "side", 0), false);
      assert.equal(alerts(v, "voice-orchestrator-x", 0), false);
      assert.equal(alerts(v, "missing", 0), false);
    }
    const quietCaptain = view(all, [{ target: captainTarget, policy: settled() }]);
    assert.equal(alerts(quietCaptain, "zapper-worker-a", 0), false);
  });

  test("a new question, approval or failure wakes a snooze; one pending when snoozed stays parked", () => {
    const all = chats(chat("root"), chat("tab", "root"), chat("other"), chat("zapper-z-2"), chat("zapper-worker-a"));
    const t0 = Date.parse("2026-12-01T00:00:00Z");
    // A legacy snooze (client-clock `since`, no host markers).
    const snooze: AttentionPolicy = { mode: "snoozed", until: new Date(t0 + 3_600_000).toISOString(), since: new Date(t0).toISOString(), changeId: "s" };
    const rootTarget: AttentionTarget = { kind: "thread", threadId: "root" };
    const entries: AttentionEntry[] = [{ target: rootTarget, policy: snooze }, { target: captainTarget, policy: snooze }];
    const at = (offset: number) => new Date(t0 + offset).toISOString();
    const withSessions = (sessions: Record<string, { lastUrgentAt: string }>) => ({ ...view(all, entries), sessions });
    const now = t0 + 60_000;
    assert.equal(quietSource(withSessions({ tab: { lastUrgentAt: at(-1_000) } }), "root", now) !== null, true, "already pending: parked");
    assert.equal(quietSource(withSessions({ other: { lastUrgentAt: at(5_000) } }), "root", now) !== null, true, "another thread");
    const woke = withSessions({ tab: { lastUrgentAt: at(5_000) } });
    assert.equal(quietSource(woke, "root", now), null);
    assert.deepEqual(policyState(woke, rootTarget, snooze, now), { mode: "active" });
    assert.equal(alertGate(woke, "root", now).since, t0 + 5_000 - 1, "the waking event may cue");
    assert.equal(quietSource(withSessions({ "zapper-worker-a": { lastUrgentAt: at(5_000) } }), "zapper-z-2", now), null, "a worker wakes its captain");
    const legacy: AttentionEntry[] = [{ target: rootTarget, policy: { mode: "snoozed", until: at(3_600_000), changeId: "o" } }];
    assert.notEqual(quietSource({ ...view(all, legacy), sessions: { tab: { lastUrgentAt: at(5_000) } } }, "root", now), null, "older snoozes end at their deadline");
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
    assert.equal(alerts(view(all, []), "old", 0), false);
    assert.equal(alerts(view(all, []), "old-tab", 0), false, "a tab of an archived root");
    const quiet: AttentionEntry[] = [{ target: captainTarget, policy: settled() }];
    const bindings: ZapperBinding[] = [{ chatId: "bound-worker", homeDeviceId: "home", zapperId: "z", role: "worker" }];
    // No catalog: the stored captain policy and the synced binding still resolve.
    const offline = view(all, quiet, [], bindings);
    assert.deepEqual(resolveTarget(offline, "zapper-z-1"), captainTarget);
    assert.equal(alerts(offline, "zapper-z-1", 0), false);
    assert.equal(sidebarRow(offline, "bound-worker", 0), false);
    assert.equal(alerts(offline, "bound-worker", 0), false);
    assert.equal(sidebarRow(view(all, [], [], bindings), "bound-worker", 0), true, "bound workers keep rows without a quiet captain");
    // An unidentifiable coordinator is never repurposed as a thread target.
    assert.equal(resolveTarget(view(all, [], []), "zapper-z-1"), null);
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
      ({ indicator, lastCompletedTurn: turn, fresh: true, automatic: false, completedAt, urgentAt: null, updatedAt });
    const all = chats(chat("zapper-z-1"), chat("zapper-worker-a"));
    const worker: AttentionTarget = { kind: "thread", threadId: "zapper-worker-a" };
    const oldSnooze: AttentionEntry = { target: worker, policy: { mode: "snoozed", until: new Date(100).toISOString(), changeId: "w" } };
    const settledCaptain = view(all, [oldSnooze, { target: captainTarget, policy: settled("c") }]);
    const reopened = view(all, [oldSnooze, { target: captainTarget, policy: { mode: "active", changeId: "r" } }]);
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

  // ---- review repairs: host-ordered wake, wake cutoff, open-gate barrier, urgent-event dating ----

  const iso = (ms: number) => new Date(ms).toISOString();
  const marked = (until: number, seen: Record<string, number | null> | null, since: number | null = null, changeId = "s"): AttentionPolicy => ({
    mode: "snoozed", until: iso(until), changeId,
    ...(since === null ? {} : { since: iso(since) }),
    ...(seen === null ? {} : { seenUrgent: Object.fromEntries(Object.entries(seen).map(([h, at]) => [h, at === null ? null : iso(at)])) }),
  });
  const rootTarget: AttentionTarget = { kind: "thread", threadId: "root" };
  const hostView = (policy: AttentionPolicy, sessions: Record<string, { lastUrgentAt?: string | null; deviceId?: string }>): AttentionView =>
    ({ ...view(chats(chat("root"), chat("tab", "root")), [{ target: rootTarget, policy }]), sessions });

  test("a snooze wakes by per-host markers, never by the choosing client's clock", () => {
    const until = 10_000_000;
    const now = 50_000;
    // Client 60 s ahead: chosen at host time 100 s, stamped 160 s. A question at host time 110 s wakes it.
    const asked = { tab: { lastUrgentAt: iso(110_000), deviceId: "h" } };
    assert.equal(quietSource(hostView(marked(until, { h: 90_000 }, 160_000), asked), "root", now), null);
    assert.notEqual(quietSource(hostView(marked(until, null, 160_000), asked), "root", now), null, "the legacy clock comparison stays parked");
    // Client behind: a question the chooser had seen stays parked, whatever its stamp.
    const pending = { tab: { lastUrgentAt: iso(100_000), deviceId: "h" } };
    assert.notEqual(quietSource(hostView(marked(until, { h: 100_000 }, 40_000), pending), "root", now), null);
    assert.equal(quietSource(hostView(marked(until, null, 40_000), pending), "root", now), null, "legacy wakes for it");
    // Finer precision on the wire is the same event.
    assert.notEqual(quietSource(hostView(marked(until, { h: 100_000 }), { tab: { lastUrgentAt: "1970-01-01T00:01:40.000400Z", deviceId: "h" } }), "root", now), null);
    // A host seen without a marker, or not seen at all (clock far behind the chooser's): any marker wakes.
    assert.equal(quietSource(hostView(marked(until, { h: null }, 9_000_000), { tab: { lastUrgentAt: iso(5_000), deviceId: "h" } }), "root", now), null);
    const unfamiliar = { tab: { lastUrgentAt: iso(3_000), deviceId: "x" } };
    assert.equal(quietSource(hostView(marked(until, { h: 90_000 }, 9_000_000), unfamiliar), "root", now), null);
    assert.equal(quietSource(hostView(marked(until, {}, 9_000_000), unfamiliar), "root", now), null, "an empty record is still the new contract");
    // Neither ordering input: only the deadline ends it.
    assert.notEqual(quietSource(hostView(marked(until, null), asked), "root", now), null);
  });

  test("Undo restores the effective state: a snooze an urgent event woke is Active", () => {
    const until = 10_000_000;
    const now = 50_000;
    const policy = marked(until, { h: 90_000 });
    // Woken by an unseen question: Settle then Undo must not hide it again.
    assert.deepEqual(undoRequest(hostView(policy, { tab: { lastUrgentAt: iso(110_000), deviceId: "h" } }), rootTarget, policy, now), { mode: "active" });
    // Still effective: Undo restores the same snooze.
    assert.deepEqual(undoRequest(hostView(policy, { tab: { lastUrgentAt: iso(90_000), deviceId: "h" } }), rootTarget, policy, now), { mode: "snoozed", until: iso(until) });
    assert.deepEqual(undoRequest(hostView(policy, {}), rootTarget, policy, until + 1), { mode: "active" }, "an expired snooze");
    assert.deepEqual(undoRequest(hostView(settled(), {}), rootTarget, settled(), now), { mode: "settled" });
    assert.deepEqual(undoRequest(hostView(settled(), {}), rootTarget, undefined, now), { mode: "active" });
  });

  test("a captain's members on several hosts are each ordered by their own host", () => {
    const all = chats(chat("zapper-z-2"), chat("zapper-worker-a"), chat("zapper-worker-b"));
    const zappers = [{ ...captain, workers: [{ chatId: "zapper-worker-a" }, { chatId: "zapper-worker-b" }] } as unknown as Zapper];
    const policy = marked(100_000_000, { home: 990_000, w: 8_000 }, 1_000_000);
    const v = (sessions: AttentionView["sessions"]) => ({ ...view(all, [{ target: captainTarget, policy }], zappers), sessions });
    assert.notEqual(quietSource(v({ "zapper-z-2": { lastUrgentAt: iso(990_000), deviceId: "home" }, "zapper-worker-a": { lastUrgentAt: iso(8_000), deviceId: "w" } }), "zapper-worker-b", 2_000_000), null);
    const woke = v({ "zapper-z-2": { lastUrgentAt: iso(990_000), deviceId: "home" }, "zapper-worker-b": { lastUrgentAt: iso(12_000), deviceId: "w" } });
    assert.equal(quietSource(woke, "zapper-z-2", 2_000_000), null);
  });

  test("new choices capture host markers once and carry them unchanged through the queue", () => {
    const sessions = {
      a: { lastUrgentAt: iso(50_000), deviceId: "h" },
      b: { lastUrgentAt: "1970-01-01T00:01:40.000400Z", deviceId: "h" },
      c: { lastUrgentAt: null, deviceId: "quiet-host" },
      d: { lastUrgentAt: iso(70_000), deviceId: "bad host!" },
    };
    const policy = toPolicy({ mode: "snoozed", until: iso(500_000) }, "s", sessions);
    assert.deepEqual(policy, { mode: "snoozed", until: iso(500_000), changeId: "s", seenUrgent: { h: iso(100_000), "quiet-host": null } });
    assert.equal("since" in policy, false, "no client-clock stamp in new choices");
    assert.deepEqual(toPolicy({ mode: "settled" }, "t", sessions), { mode: "settled", changeId: "t" });
    // Lost reply → resend: the identical policy (markers and deadline) goes out again.
    const t: AttentionTarget = { kind: "thread", threadId: "t" };
    const q = new ChangeQueue<null>();
    const sent = q.begin(t, policy, null, [])!;
    q.resolve("s", "lost");
    const [again] = q.reconcile([]);
    assert.ok(again?.kind === "resend");
    assert.deepEqual(again.change, sent);
    // Over the cap, unmarked hosts drop first.
    const many = Object.fromEntries(Array.from({ length: 261 }, (_, i) => [`s${i}`, { deviceId: `h${i}`, lastUrgentAt: i > 4 ? iso(i * 1000) : null }]));
    const capped = (toPolicy({ mode: "snoozed", until: iso(1) }, "c", many) as { seenUrgent: Record<string, string | null> }).seenUrgent;
    assert.equal(Object.keys(capped).length, 256);
    assert.ok(Object.values(capped).every(v => v !== null));
  });

  test("a queued snooze keeps the markers seen when chosen; Undo recaptures once and freezes them", () => {
    // The page builds every choice with toPolicy(request, id, state.sessions) and hands it to the queue.
    const t: AttentionTarget = { kind: "thread", threadId: "root" };
    const stored = (policy: AttentionPolicy): AttentionEntry[] => [{ target: t, policy }];
    const sessionsAt = (at: number) => ({ root: { lastUrgentAt: iso(at), deviceId: "dev" } });
    const q = new ChangeQueue<null>();
    q.begin(t, { mode: "settled", changeId: "a" }, null, []);
    q.resolve("a", "lost");
    // Chosen while `a` is unresolved, having seen a question at 20 s.
    const until = iso(10_800_000);
    const snooze = toPolicy({ mode: "snoozed", until }, "b", sessionsAt(20_000));
    assert.deepEqual(snooze.seenUrgent, { dev: iso(20_000) });
    assert.equal(q.begin(t, snooze, null, []), null);
    // A newer question (30 s) arrives before it goes out; the snapshot proves `a` landed.
    const view30 = { ...view(chats(chat("root")), q.overlay()), sessions: sessionsAt(30_000) };
    assert.equal(quietSource(view30, "root", 0), null, "the unseen question wakes the queued snooze");
    const [decided] = q.reconcile(stored({ mode: "settled", changeId: "a" }));
    assert.ok(decided?.kind === "resolved" && decided.send);
    const sent = decided.send.change;
    assert.deepEqual(sent, { target: t, policy: snooze, expectedChangeId: "a" }, "sent exactly as chosen");
    // Lost again; a snapshot without it re-sends the identical request.
    q.resolve("b", "lost");
    const [again] = q.reconcile(stored({ mode: "settled", changeId: "a" }));
    assert.ok(again?.kind === "resend");
    assert.deepEqual(again.change, sent);
    q.resolve("b", "applied");
    // Reopen lands; Undo restores the snooze (exact deadline) against the Reopen, with markers in view now.
    const reopen: AttentionPolicy = { mode: "active", changeId: "r" };
    const restored = toPolicy({ mode: "snoozed", until }, "u", sessionsAt(40_000));
    const undo = q.beginUndo(t, restored, null, "r", stored(reopen));
    assert.ok(typeof undo === "object");
    assert.deepEqual(undo, { target: t, policy: { mode: "snoozed", until, changeId: "u", seenUrgent: { dev: iso(40_000) } }, expectedChangeId: "r" });
    q.resolve("u", "lost");
    const [resent] = q.reconcile(stored(reopen));
    assert.ok(resent?.kind === "resend");
    assert.deepEqual(resent.change, undo, "frozen through the resend");
  });

  test("an early wake stays the cutoff after the deadline; inherited policies take the latest boundary", () => {
    const v = (until: number, urgentAt: number) => hostView(marked(until, { d: null }), { root: { lastUrgentAt: iso(urgentAt), deviceId: "d" } });
    assert.equal(alertGate(v(200_000, 100_000), "root", 150_000).since, 100_000 - 1);
    assert.equal(alertGate(v(200_000, 100_000), "root", 210_000).since, 100_000 - 1, "first observed after expiry");
    assert.equal(alertGate(v(200_000, 250_000), "root", 260_000).since, 200_000, "an event after the deadline is not a wake");
    // CodeRabbit case: wake 100, completion 150, deadline 200, first frame 210 → the completion cues.
    const b = new NotificationBaselines();
    const row = (indicator: Baseline["indicator"], turn: string | null, completedAt: number | null, urgentAt: number | null, updatedAt: number): Baseline =>
      ({ indicator, lastCompletedTurn: turn, fresh: true, automatic: false, completedAt, urgentAt, updatedAt });
    const parked = hostView(marked(200_000, { d: null }), { root: { lastUrgentAt: null, deviceId: "d" } });
    b.observe("root", row("working", null, null, null, 50_000), alertGate(parked, "root", 50_000), 50_000);
    assert.equal(b.observe("root", row("none", "t", 150_000, 100_000, 205_000), alertGate(v(200_000, 100_000), "root", 210_000), 210_000), "done");
    // Inherited: the worker's own snooze woke at 100; its captain's (which had seen that question) expired at 150.
    const all = chats(chat("zapper-z-2"), chat("zapper-worker-a"));
    const worker: AttentionTarget = { kind: "thread", threadId: "zapper-worker-a" };
    const inherited = (captainUntil: number): AttentionView => ({
      ...view(all, [{ target: worker, policy: marked(200_000, { d: null }) }, { target: captainTarget, policy: marked(captainUntil, { d: 100_000 }) }]),
      sessions: { "zapper-worker-a": { lastUrgentAt: iso(100_000), deviceId: "d" } },
    });
    assert.equal(alertGate(inherited(150_000), "zapper-worker-a", 300_000).since, 150_000);
    assert.equal(alertGate(inherited(50_000), "zapper-worker-a", 300_000).since, 100_000 - 1);
  });

  test("repeated urgent events under one open gate keep cueing", () => {
    const b = new NotificationBaselines();
    const policy = marked(10_000_000, { d: 5_000 });
    const see = (indicator: Baseline["indicator"], urgent: number, at: number) => {
      const v = hostView(policy, { root: { lastUrgentAt: iso(urgent), deviceId: "d" } });
      const r: Baseline = { indicator, lastCompletedTurn: null, fresh: true, automatic: false, completedAt: null, urgentAt: urgent, updatedAt: at };
      return b.observe("root", r, alertGate(v, "root", at), at);
    };
    assert.equal(see("working", 5_000, 50_000), null);
    assert.equal(see("awaitingInput", 100_000, 101_000), "request", "the first new question wakes and cues");
    assert.equal(see("working", 100_000, 111_000), null);
    assert.equal(see("awaitingInput", 120_000, 121_000), "request", "the second moves only the gate's wake time");
    assert.equal(see("working", 120_000, 131_000), null);
    assert.equal(see("errored", 140_000, 141_000), "attention");
  });

  test("questions and failures are dated by their urgent-event time across a Reopen", () => {
    const quietGate = { allowed: false, generation: "q", policies: "q", since: null };
    const open = { allowed: true, generation: "o", policies: "o", since: null };
    const row = (indicator: Baseline["indicator"], urgentAt: number | null, updatedAt: number): Baseline =>
      ({ indicator, lastCompletedTurn: null, fresh: true, automatic: false, completedAt: null, urgentAt, updatedAt });
    const reopened = () => {
      const b = new NotificationBaselines();
      b.observe("c", row("working", null, 50), quietGate, 50);
      b.observe("c", row("working", null, 90), open, 100);
      return b;
    };
    assert.equal(reopened().observe("c", row("awaitingInput", 95, 105), open, 106), null, "asked while quiet, delivered after a heartbeat");
    assert.equal(reopened().observe("c", row("awaitingInput", 102, 105), open, 106), "request", "asked after Reopen");
    assert.equal(reopened().observe("c", row("errored", 97, 108), open, 109), null);
    assert.equal(reopened().observe("c", row("awaitingInput", null, 105), open, 106), "request", "no marker: row time");
    assert.equal(reopened().observe("c", row("awaitingInput", null, 99), open, 106), null);
  });
});

 test("compact deadlines keep wake time short while full labels retain context", () => {
  const now = new Date(2026, 10, 30, 8).getTime();
  const today = new Date(2026, 10, 30, 9).getTime();
  const later = new Date(2099, 5, 1, 9).getTime();
  assert.ok(compactDeadline(today, now).length < 12);
  assert.ok(compactDeadline(later, now).length < 24);
  assert.ok(!compactDeadline(later, now).includes("Snoozed"));
  assert.ok(label({ mode: "snoozed", until: later }, now)?.startsWith("Snoozed until"));
});
