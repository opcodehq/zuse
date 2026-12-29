import assert from "node:assert/strict";
import { test } from "node:test";
import { edition, keyTarget, swipe } from "./model";

test("the edition turns over in late December, as in the engine", () => {
  assert.deepEqual(edition(new Date(2026, 11, 19)), { year: 2025, announced: false });
  assert.deepEqual(edition(new Date(2026, 11, 20)), { year: 2026, announced: true });
  assert.deepEqual(edition(new Date(2027, 0, 15)), { year: 2026, announced: true });
  assert.deepEqual(edition(new Date(2027, 0, 16)), { year: 2026, announced: false });
});

test("keys stay inside the story", () => {
  assert.equal(keyTarget("ArrowRight", 0, 3), 1);
  assert.equal(keyTarget(" ", 2, 3), 2);
  assert.equal(keyTarget("ArrowLeft", 0, 3), 0);
  assert.equal(keyTarget("End", 0, 3), 2);
  assert.equal(keyTarget("ArrowRight", 0, 0), 0);
  assert.equal(keyTarget("a", 0, 3), null);
});

test("only a clear sideways movement turns a card", () => {
  assert.equal(swipe(-80, 10), 1);
  assert.equal(swipe(80, -10), -1);
  assert.equal(swipe(-20, 0), 0);
  assert.equal(swipe(-80, 90), 0);
});
