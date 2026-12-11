import { expect, test } from "bun:test";
import { UndoSlot } from "./undo-slot";

test("expires after five seconds by default", () => {
  const slot = new UndoSlot();
  slot.remember(1000, () => {});
  expect(slot.available(5999)).toBe(true);
  expect(slot.available(6000)).toBe(false);
});

test("stays available until cleared when it has no expiry", () => {
  const slot = new UndoSlot();
  let ran = 0;
  slot.remember(1000, () => { ran++; }, Infinity);
  expect(slot.available(1_000_000)).toBe(true);
  slot.take(1_000_000)?.();
  expect(ran).toBe(1);
  expect(slot.available(1_000_001)).toBe(false);
});
