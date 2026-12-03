import { describe, test } from "node:test";
import assert from "node:assert/strict";
import type { Chat } from "./protocol";
import type { Zapper } from "./zapper-types";
import {
  compactDeadline, notificationState, MAX_TIMER_DELAY_MS, NotificationBaselines, alertGate, alerts, isQuiet, label, matchesFilter, nextDeadline, policyState, quietSource,
  sidebarRow, toPolicy, snoozeError, stateOf, takeSearchFilter, targetFor as resolveTarget, threadRoot, timerDelay, tomorrowMorning,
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
    assert.equal(alertGate(woke, "root", now).since, t0 + 5_000, "inclusive cutoff; the waking event still cues");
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

  test("toPolicy records the choice time on a snooze and nothing else", () => {
    const now = Date.parse("2026-12-01T00:00:00Z");
    const until = new Date(now + 3_600_000).toISOString();
    assert.deepEqual(toPolicy({ mode: "snoozed", until }, "s", now), { mode: "snoozed", until, changeId: "s", since: new Date(now).toISOString() });
    assert.deepEqual(toPolicy({ mode: "settled" }, "t", now), { mode: "settled", changeId: "t" });
    assert.deepEqual(toPolicy({ mode: "active" }, "a", now), { mode: "active", changeId: "a" });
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

  // ---- notification cueing: wake cutoff, open-gate barrier, urgent-event dating ----

  const iso = (ms: number) => new Date(ms).toISOString();
  const snoozedFrom = (since: number, until = 10_000_000, changeId = "s"): AttentionPolicy => ({ mode: "snoozed", until: iso(until), since: iso(since), changeId });
  const rootTarget: AttentionTarget = { kind: "thread", threadId: "root" };
  const rootView = (policy: AttentionPolicy, sessions: Record<string, { lastUrgentAt?: string | null; deviceId?: string }>): AttentionView =>
    ({ ...view(chats(chat("root"), chat("tab", "root")), [{ target: rootTarget, policy }]), sessions });

  test("repeated urgent events under one open gate keep cueing", () => {
    const b = new NotificationBaselines();
    const policy = snoozedFrom(10_000);
    const see = (indicator: Baseline["indicator"], urgent: number, at: number) => {
      const v = rootView(policy, { root: { lastUrgentAt: iso(urgent), deviceId: "d" } });
      const r: Baseline = { host: "d", indicator, lastCompletedTurn: null, fresh: true, automatic: false, completedAt: null, urgentAt: urgent, updatedAt: at };
      return b.observe("root", r, alertGate(v, "root", at), at);
    };
    assert.equal(see("working", 5_000, 50_000), null, "a question before the choice stays parked");
    assert.equal(see("awaitingInput", 100_000, 101_000), "request", "the first new question wakes and cues");
    assert.equal(see("working", 100_000, 111_000), null);
    assert.equal(see("awaitingInput", 120_000, 121_000), "request", "the second moves only the cutoff");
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

test("real session wake cues keep cueing new questions across a reconnect baseline", () => {
  const all = chats(chat("root"));
  const policy: AttentionPolicy = { mode: "snoozed", until: new Date(500_000).toISOString(), since: new Date(90_000).toISOString(), changeId: "s" };
  const entries: AttentionEntry[] = [{ target: { kind: "thread", threadId: "root" }, policy }];
  // Fresh rows: `now` tracks the marker so visual staleness never masks the live indicator.
  const see = (b: NotificationBaselines, status: string, marker: number, policies = entries) => {
    const now = marker + 1_000;
    const session = { deviceId: "d", status, lastUrgentAt: new Date(marker).toISOString(), updatedAt: new Date(marker).toISOString() };
    const v = { ...view(all, policies, []), sessions: { root: session } };
    return b.observe("root", notificationState(session, now), alertGate(v, "root", now), now);
  };
  const b = new NotificationBaselines();
  assert.equal(see(b, "working", 50_000), null, "a question before the choice stays parked");
  assert.equal(see(b, "awaitingInput", 100_000), "request", "the first new question wakes and cues");
  assert.equal(see(b, "working", 100_000), null);
  assert.equal(see(b, "awaitingInput", 120_000), "request", "a later question cues again");
  assert.equal(see(b, "errored", 130_000), "attention");
  const seed = new NotificationBaselines();
  assert.equal(see(seed, "working", 50_000), null);
  assert.equal(see(seed, "awaitingInput", 140_000), "request", "a fresh baseline still cues a post-wake question");
  // A replaced policy changes the generation: it reseeds, so a stale re-send is silent.
  const replaced: AttentionEntry[] = [{ ...entries[0]!, policy: { ...policy, changeId: "replacement" } }];
  assert.equal(see(b, "awaitingInput", 150_000, replaced), null);
  assert.equal(see(b, "awaitingInput", 150_000, replaced), null);
});

test("real expiry keeps normal completion cutoffs", () => {
  const policy: AttentionPolicy = { mode: "snoozed", until: new Date(100_000).toISOString(), since: new Date(10_000).toISOString(), changeId: "s" };
  const observe = (b: NotificationBaselines, completed: number | null, now: number) => {
    const session = { deviceId: "d", status: "idle", updatedAt: new Date(now).toISOString(), lastCompletedTurn: completed === null ? null : `turn-${completed}`, lastCompletedTurnAt: completed };
    const v = { ...view(chats(chat("root")), [{ target: { kind: "thread" as const, threadId: "root" }, policy }], []), sessions: { root: session } };
    return b.observe("root", notificationState(session, now), alertGate(v, "root", now), now);
  };
  const b = new NotificationBaselines();
  assert.equal(observe(b, null, 50_000), null);
  assert.equal(observe(b, 99_000, 105_000), null);
  assert.equal(observe(b, 110_000, 111_000), "done");
  const delayed = new NotificationBaselines();
  observe(delayed, null, 50_000);
  assert.equal(observe(delayed, 104_000, 105_000), "done");
});
