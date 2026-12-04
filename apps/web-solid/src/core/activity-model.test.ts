import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { ActivityTracker, EXIT_GRACE_MS, activeRank, activitySignal, activitySignals, pinDropReopens, quietShelf, shelfFor, type Signal } from "./activity-model";

const RUN: Signal = { running: true, urgent: false };
const DONE: Signal = { running: false, urgent: false };
const ASK: Signal = { running: false, urgent: true };

describe("activity model (mirrors crates/protocol/src/activity.rs)", () => {
  test("explicit quiet beats pins, pins beat automatic Working", () => {
    assert.equal(shelfFor({ mode: "settled" }, true, true), "settled");
    assert.equal(shelfFor({ mode: "snoozed", until: 1 }, true, true), "snoozed");
    assert.equal(shelfFor({ mode: "active" }, true, true), "pinned");
    assert.equal(shelfFor({ mode: "active" }, false, true), "working");
    assert.equal(shelfFor({ mode: "active" }, false, false), "active");
    assert.ok(quietShelf("working") && quietShelf("settled") && !quietShelf("active") && !quietShelf("pinned"));
  });

  test("the exit grace starts at the first observed stop and keeps its deadline", () => {
    const t = new ActivityTracker();
    assert.equal(t.observe("a", RUN, 0).working, true);
    assert.equal(t.nextWake(0), null, "running entries never schedule a wake");
    assert.equal(t.observe("a", DONE, 10_000).working, true, "observed late: a full grace from here");
    assert.equal(t.nextWake(10_000), 10_000 + EXIT_GRACE_MS);
    assert.equal(t.observe("a", DONE, 11_999).working, true);
    assert.equal(t.nextWake(11_999), 12_000, "repeated reads keep the same deadline");
    const back = t.observe("a", DONE, 12_000);
    assert.deepEqual(back, { working: false, returnedAt: 12_000 });
    assert.equal(t.nextWake(12_000), null);
    assert.equal(t.observe("a", DONE, 20_000).returnedAt, 12_000, "survives later observations");
    assert.ok(activeRank(0, back.returnedAt) > activeRank(11_000, null));
  });

  test("a continuation inside the grace cancels it", () => {
    const t = new ActivityTracker();
    t.observe("a", RUN, 0);
    assert.equal(t.observe("a", DONE, 100).working, true);
    assert.equal(t.observe("a", RUN, 1_000).working, true);
    assert.equal(t.nextWake(1_000), null);
    t.observe("a", DONE, 3_000);
    assert.equal(t.observe("a", DONE, 4_999).working, true);
    assert.equal(t.observe("a", DONE, 5_000).working, false);
  });

  test("questions and failures return at once and never sit in Working", () => {
    const t = new ActivityTracker();
    t.observe("a", RUN, 0);
    assert.deepEqual(t.observe("a", ASK, 100), { working: false, returnedAt: 100 });
    t.observe("a", RUN, 200);
    assert.equal(t.observe("a", DONE, 300).working, true);
    assert.deepEqual(t.observe("a", ASK, 400), { working: false, returnedAt: 400 }, "urgency bypasses the grace");
    assert.equal(t.observe("b", { running: true, urgent: true }, 0).working, false);
    assert.equal(t.observe("c", ASK, 0).returnedAt, null, "never ran: plain activity order");
  });

  test("scope reset and retain forget state", () => {
    const t = new ActivityTracker();
    t.observe("a", RUN, 0);
    t.observe("b", RUN, 0);
    t.retain(id => id === "a");
    assert.equal(t.observe("b", DONE, 10).working, false);
    t.reset();
    assert.equal(t.observe("a", DONE, 10).working, false);
    assert.equal(t.nextWake(10), null);
  });

  test("a thread the project filter hides keeps its grace and return order", () => {
    const t = new ActivityTracker();
    // Both are candidates; the filter lists only "other" while "a" runs and then finishes.
    t.observeAll(["a", "other"], new Map([["a", RUN]]), 0);
    t.observeAll(["a", "other"], new Map(), 5_000);
    assert.equal(t.nextWake(5_000), 5_000 + EXIT_GRACE_MS, "the stop is seen while hidden");
    const back = t.observeAll(["a", "other"], new Map(), 8_000).get("a");
    assert.deepEqual(back, { working: false, returnedAt: 7_000 }, "returns at its own grace deadline");
    assert.ok(activeRank(0, back!.returnedAt) > activeRank(6_000, null), "ranks above older activity");
    // Restoring the filter later still shows that return; leaving the candidates forgets it.
    assert.equal(t.observeAll(["a"], new Map(), 60_000).get("a")?.returnedAt, 7_000);
    assert.equal(t.observeAll(["other"], new Map(), 61_000).has("a"), false);
    assert.equal(t.observeAll(["a"], new Map(), 62_000).get("a")?.returnedAt, null);
  });

  test("only a new pin wakes a quiet thread; reordering existing pins doesn't", () => {
    assert.equal(pinDropReopens(["x"], "q", true), true, "first pin of a quiet thread");
    assert.equal(pinDropReopens(["x", "q"], "q", true), false, "reorder of a quiet pin");
    assert.equal(pinDropReopens([], "q", false), false, "already active");
  });

  test("signals aggregate tabs and children; stale rows count nothing (mirrors activity_signal)", () => {
    const now = 100_000;
    const chats = Object.fromEntries([
      { id: "root" }, { id: "tab", threadId: "root" }, { id: "side", parentChatId: "tab" },
    ].map((c) => [c.id, c]));
    const live = new Date(now - 1_000).toISOString();
    const stale = new Date(now - 60_000).toISOString();
    const sig = (sessions: Record<string, object>, id = "root") => activitySignals(chats, sessions, now).get(id)!;
    assert.equal(sig({ tab: { status: "working", updatedAt: live } }).running, true, "a sibling tab");
    assert.equal(sig({ tab: { status: "working", updatedAt: stale } }).running, false, "stale rows");
    assert.equal(sig({ side: { status: "awaitingInput", updatedAt: live } }).urgent, false, "a child's question is its own");
    assert.equal(sig({ side: { status: "working", updatedAt: live } }).running, true, "child work it waits on");
    assert.deepEqual(sig({ root: { status: "working", updatedAt: live }, tab: { status: "awaitingInput", updatedAt: live } }), { running: true, urgent: true });
    assert.equal(sig({ root: { status: "idle", updatedAt: live, runningSubagents: 1 } }).running, true);
    assert.equal(sig({ root: { status: "idle", updatedAt: stale, runningSubagents: 1 } }).running, false, "stale background work");
    assert.equal(sig({ root: { status: "idle", updatedAt: stale, backgroundTasks: [{ endedAt: null }] } }).running, false);
  });
});

test("offline hosts cannot hold Working with fresh turn or background rows", () => {
  const now = Date.now();
  const chats = { root: { id: "root" } };
  const sessions = { root: { deviceId: "remote", status: "working", updatedAt: new Date(now).toISOString(), runningSubagents: 1 } };
  assert.equal(activitySignal("root", chats, sessions, now).running, true);
  assert.equal(activitySignal("root", chats, sessions, now, () => false).running, false);
});


test("batch isolates roots, rolls up ancestors and bounds broken ancestry", () => {
  const now = 100_000;
  const live = new Date(now).toISOString();
  const chats = Object.fromEntries([
    { id: "root" }, { id: "tab", threadId: "root" }, { id: "child", parentChatId: "tab" },
    { id: "other" },
    { id: "cycle-a", threadId: "cycle-b", parentChatId: "cycle-b" },
    { id: "cycle-b", threadId: "cycle-a", parentChatId: "cycle-a" },
  ].map(c => [c.id, c]));
  const signals = activitySignals(chats, {
    tab: { status: "awaitingInput", updatedAt: live },
    child: { status: "idle", updatedAt: live, runningSubagents: 1 },
    other: { status: "working", updatedAt: live, deviceId: "offline" },
    "cycle-a": { status: "working", updatedAt: live },
  }, now, id => id !== "offline");
  assert.deepEqual(signals.get("root"), { running: true, urgent: true });
  assert.deepEqual(signals.get("other"), DONE);
  assert.equal(signals.get("cycle-b")?.running, true);
});

test("batch keeps unseen tab errors local", () => {
  const now = 100_000;
  const chats = { root: { id: "root" }, tab: { id: "tab", threadId: "root", lastMessageAt: new Date(now).toISOString() }, child: { id: "child", parentChatId: "root", lastMessageAt: new Date(now).toISOString() } };
  const sessions = { tab: { status: "errored" }, child: { status: "errored" } };
  const signals = activitySignals(chats, sessions, now);
  assert.equal(signals.get("root")?.urgent, true);
  const seen = activitySignals({ ...chats, tab: { ...chats.tab, lastSeenAt: new Date(now).toISOString() } }, sessions, now);
  assert.equal(seen.get("root")?.urgent, false, "child failures do not become own-tab urgency");
});

 test("an unknown catalog preserves the original grace deadline and return rank; known empty forgets", () => {
  const tracker = new ActivityTracker();
  const signals = new Map([["a", RUN]]);
  tracker.observeAll(["a"], signals, 10);
  tracker.observeAll(["a"], new Map(), 20);
  assert.equal(tracker.nextWake(20), 20 + EXIT_GRACE_MS);
  assert.equal(tracker.observeAll(null, new Map(), 30).size, 0);
  assert.equal(tracker.nextWake(30), 20 + EXIT_GRACE_MS);
  assert.deepEqual(tracker.observeAll(["a"], new Map(), 20 + EXIT_GRACE_MS).get("a"), { working: false, returnedAt: 20 + EXIT_GRACE_MS });
  tracker.observeAll(null, new Map(), 5000);
  assert.equal(tracker.observeAll(["a"], new Map(), 6000).get("a")!.returnedAt, 20 + EXIT_GRACE_MS);
  tracker.observeAll([], new Map(), 7000);
  assert.deepEqual(tracker.observeAll(["a"], new Map(), 8000).get("a"), { working: false, returnedAt: null });
});


test("partial reconnect catalogs keep hidden coordinator tracks while observing regular work", () => {
  const tracker = new ActivityTracker();
  tracker.observeAll(["coordinator", "regular"], new Map([["coordinator", RUN], ["regular", RUN]]), 10);
  const partial = tracker.observeAll(["regular"], new Map(), 20, false);
  assert.equal(partial.get("regular")?.working, true);
  const restored = tracker.observeAll(["coordinator", "regular"], new Map(), 30);
  assert.equal(restored.get("coordinator")?.working, true, "A temporarily hidden coordinator keeps its Working grace");
  tracker.observeAll(["regular"], new Map(), 40);
  assert.deepEqual(tracker.observeAll(["coordinator", "regular"], new Map(), 50).get("coordinator"), { working: false, returnedAt: null }, "Authoritative catalogs still prune removed rows");
});
