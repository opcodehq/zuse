import assert from "node:assert/strict";
import { test } from "node:test";
import {
  CARD_GAP,
  CARD_WIDTH,
  computeHole,
  createTour,
  currentStep,
  HOLE_PAD,
  isRectOnScreen,
  nextStep,
  placeCard,
  prevStep,
  readTourCompleted,
  startsAfterOnboarding,
  steps,
  storageKey,
  syncVisibleStep,
  TOUR_ANCHORS,
  tourProgress,
  VIEWPORT_MARGIN,
  writeTourCompleted,
  type StorageLike,
  type TourAnchor,
} from "./model";

const allAnchors = new Set<TourAnchor>(TOUR_ANCHORS);

function memoryStorage(): StorageLike {
  const data = new Map<string, string>();
  return {
    getItem: (key) => data.get(key) ?? null,
    setItem: (key, value) => { data.set(key, value); },
  };
}

test("steps include setup chat first when requested and keep desktop copy except local-computer references", () => {
  const plain = steps(false);
  assert.deepEqual(plain.map(s => s.anchor), ["chats", "new-chat", "agent", "workspace", "settings"]);
  assert.equal(plain[0]!.body, "Every chat lives here, grouped by project.");
  assert.equal(plain[2]!.body, "Choose the agent and model for each chat.");
  assert.equal(plain[4]!.body, "Your base computer, plan, agents and plugins live in Settings. Replay this tour from Settings → General.");

  const withSetup = steps(true);
  assert.equal(withSetup.length, 6);
  assert.equal(withSetup[0]!.anchor, "setup-chat");
  assert.equal(withSetup[0]!.title, "Your setup chat");
  assert.match(withSetup[0]!.body, /nothing changes until you press Rebuild/);

  const local = steps(false, false);
  assert.match(local[0]!.body, /on this computer or in the cloud/);
  assert.match(local[2]!.body, /here or on a cloud computer/);
});

test("next and back walk all steps when every target is on screen", () => {
  let tour = createTour(true, allAnchors);
  assert.ok(tour);
  const visited: TourAnchor[] = [currentStep(tour).anchor];
  for (let next = nextStep(tour, allAnchors); next; next = nextStep(next, allAnchors)) {
    visited.push(currentStep(next).anchor);
    tour = next;
  }
  assert.deepEqual(visited, ["setup-chat", "chats", "new-chat", "agent", "workspace", "settings"]);
  assert.equal(nextStep(tour, allAnchors), null);

  const backed = prevStep(tour, allAnchors);
  assert.equal(currentStep(backed).anchor, "workspace");
  const first = createTour(false, allAnchors)!;
  assert.equal(prevStep(first, allAnchors).index, first.index);
});

test("skips targets that are not on screen on start, next, back and progress", () => {
  const visible = new Set<TourAnchor>(["chats", "agent", "settings"]);
  const start = createTour(true, visible);
  assert.ok(start);
  assert.equal(currentStep(start).anchor, "chats");
  assert.deepEqual(tourProgress(start, visible), { index: 0, count: 3, hasBack: false, isLast: false });

  const second = nextStep(start, visible);
  assert.ok(second);
  assert.equal(currentStep(second).anchor, "agent");
  assert.deepEqual(tourProgress(second, visible), { index: 1, count: 3, hasBack: true, isLast: false });

  const third = nextStep(second, visible);
  assert.ok(third);
  assert.equal(currentStep(third).anchor, "settings");
  assert.deepEqual(tourProgress(third, visible), { index: 2, count: 3, hasBack: true, isLast: true });
  assert.equal(nextStep(third, visible), null);

  // Moving back skips off-screen "workspace" and returns to "agent".
  assert.equal(currentStep(prevStep(third, visible)).anchor, "agent");
  // Moving back from "chats" stays put even though "setup-chat" precedes it off screen.
  assert.equal(currentStep(prevStep(start, visible)).anchor, "chats");
});

test("createTour returns null when no targets are on screen", () => {
  assert.equal(createTour(true, new Set()), null);
  assert.equal(createTour(false, new Set()), null);
});

test("syncVisibleStep recovers when the current step's target leaves the screen", () => {
  const tour = createTour(false, allAnchors, { startIndex: 1 })!;
  assert.equal(currentStep(tour).anchor, "new-chat");

  // Narrow window hides sidebar targets, leaving only agent on screen.
  const narrow = new Set<TourAnchor>(["agent"]);
  const synced = syncVisibleStep(tour, narrow);
  assert.ok(synced);
  assert.equal(currentStep(synced).anchor, "agent");
  assert.deepEqual(tourProgress(synced, narrow), { index: 0, count: 1, hasBack: false, isLast: true });

  // When the last step vanishes, fall back to the previous visible step.
  const atEnd = createTour(false, allAnchors, { startIndex: 4 })!;
  const earlier = syncVisibleStep(atEnd, new Set<TourAnchor>(["chats", "agent"]));
  assert.ok(earlier);
  assert.equal(currentStep(earlier).anchor, "agent");

  // When every target disappears, close cleanly.
  assert.equal(syncVisibleStep(atEnd, new Set()), null);
});

test("completion storage is scoped per account and tolerates storage failures", () => {
  assert.equal(startsAfterOnboarding(false), true);
  assert.equal(startsAfterOnboarding(true), false);

  assert.equal(storageKey(""), null);
  assert.equal(storageKey("  "), null);
  assert.equal(storageKey(null), null);
  assert.notEqual(storageKey("acct-1"), storageKey("acct-2"));

  const storage = memoryStorage();
  assert.equal(readTourCompleted("acct-1", storage), false);
  assert.equal(writeTourCompleted("acct-1", storage), true);
  assert.equal(readTourCompleted("acct-1", storage), true);
  assert.equal(readTourCompleted("acct-2", storage), false);

  const broken: StorageLike = {
    getItem: () => { throw new Error("blocked"); },
    setItem: () => { throw new Error("quota"); },
  };
  assert.equal(readTourCompleted("acct-1", broken), false);
  assert.equal(writeTourCompleted("acct-1", broken), false);
});

test("visibility, hole clamping and card placement handle desktop and narrow windows", () => {
  const desktop = { width: 1280, height: 800 };
  assert.equal(isRectOnScreen({ x: 10, y: 10, width: 100, height: 40 }, desktop), true);
  assert.equal(isRectOnScreen({ x: -200, y: 10, width: 100, height: 40 }, desktop), false);
  assert.equal(isRectOnScreen({ x: 10, y: 10, width: 0, height: 40 }, desktop), false);

  const hole = computeHole({ x: 2, y: 100, width: 220, height: 500 }, desktop);
  assert.deepEqual(hole, { x: 0, y: 100 - HOLE_PAD, width: 220 + 2 + HOLE_PAD, height: 500 + HOLE_PAD * 2 });

  // Sidebar target on desktop: card goes to the right.
  const rightCard = placeCard(hole, desktop);
  assert.equal(rightCard.x, Math.round(hole.x + hole.width + CARD_GAP));
  assert.equal(rightCard.width, CARD_WIDTH);

  // Target near the right edge: card goes to the left.
  const rightEdgeHole = computeHole({ x: 1120, y: 650, width: 140, height: 36 }, desktop);
  const leftCard = placeCard(rightEdgeHole, desktop);
  assert.equal(leftCard.x, Math.round(rightEdgeHole.x - CARD_GAP - CARD_WIDTH));

  // Narrow mobile viewport: card shrinks inside margins and goes above a bottom composer target.
  const phone = { width: 320, height: 600 };
  const composerHole = computeHole({ x: 16, y: 520, width: 288, height: 44 }, phone);
  const mobileCard = placeCard(composerHole, phone, { height: 180 });
  assert.equal(mobileCard.width, phone.width - VIEWPORT_MARGIN * 2);
  assert.equal(mobileCard.x, VIEWPORT_MARGIN);
  assert.ok(mobileCard.y >= VIEWPORT_MARGIN);
  assert.ok(mobileCard.y + 180 <= composerHole.y);

  // Centered fallback when no hole is present.
  const centered = placeCard(null, desktop, { height: 180 });
  assert.equal(centered.x, (desktop.width - CARD_WIDTH) / 2);
  assert.equal(centered.y, (desktop.height - 180) / 2);
});
