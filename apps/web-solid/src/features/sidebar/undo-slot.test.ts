import { test } from "node:test";
import assert from "node:assert/strict";
import { UndoSlot } from "./undo-slot";

test("expires after five seconds by default", () => {
  const slot = new UndoSlot();
  slot.remember(1000, () => {});
  assert.equal(slot.available(5999), true);
  assert.equal(slot.available(6000), false);
});

test("stays available until cleared when it has no expiry", () => {
  const slot = new UndoSlot();
  let ran = 0;
  slot.remember(1000, () => { ran++; }, Infinity);
  assert.equal(slot.available(1_000_000), true);
  slot.take(1_000_000)?.();
  assert.equal(ran, 1);
  assert.equal(slot.available(1_000_001), false);
});
