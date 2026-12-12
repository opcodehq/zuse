import { test } from "node:test";
import assert from "node:assert/strict";
import { UndoSlot } from "./undo-slot";

test("stays available until it is cleared", () => {
  const slot = new UndoSlot();
  assert.equal(slot.available(), false);
  slot.remember(() => {});
  assert.equal(slot.available(), true);
  slot.clear();
  assert.equal(slot.available(), false);
});

test("take returns the action once and empties the slot", () => {
  const slot = new UndoSlot();
  let ran = 0;
  slot.remember(() => { ran++; });
  slot.take()?.();
  assert.equal(ran, 1);
  assert.equal(slot.take(), null);
});

test("a newer action replaces the older one", () => {
  const slot = new UndoSlot();
  const ran: string[] = [];
  slot.remember(() => ran.push("old"));
  slot.remember(() => ran.push("new"));
  slot.take()?.();
  assert.deepEqual(ran, ["new"]);
});
