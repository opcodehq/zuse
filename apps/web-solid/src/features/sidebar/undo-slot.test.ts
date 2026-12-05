import { test } from "node:test";
import assert from "node:assert/strict";
import { UndoSlot } from "./undo-slot";

test("Undo expires at five seconds and is consumed once", () => {
  const slot = new UndoSlot();
  let restored = 0;
  slot.remember(100, () => restored++);
  assert.equal(slot.available(5099), true);
  slot.take(5099)?.();
  slot.take(5099)?.();
  assert.equal(restored, 1);
  slot.remember(100, () => restored++);
  assert.equal(slot.available(5100), false);
  assert.equal(slot.take(5100), undefined);
  assert.equal(restored, 1);
});

test("only the newest action is reversible and clearing a scope removes it", () => {
  const slot = new UndoSlot();
  const restored: string[] = [];
  slot.remember(0, () => restored.push("archive"));
  slot.remember(1, () => restored.push("snooze"));
  slot.take(2)?.();
  assert.deepEqual(restored, ["snooze"]);
  slot.remember(2, () => restored.push("settle"));
  slot.clear();
  assert.equal(slot.take(3), undefined);
});
