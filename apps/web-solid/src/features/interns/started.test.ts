import assert from "node:assert/strict";
import { test } from "node:test";
import { startLabel } from "./started";

test("a conversation's start reads by day, then date, then year", () => {
  const now = new Date(2026, 0, 1, 18, 0).getTime();
  const at = (...parts: [number, number, number, number, number]) => startLabel(new Date(...parts).getTime(), now).replace(/\s/g, " ");
  assert.equal(at(2026, 0, 1, 12, 37), "Today 12:37 PM");
  assert.equal(at(2025, 11, 31, 9, 5), "Yesterday 9:05 AM");
  assert.equal(at(2025, 11, 3, 16, 10), "Dec 3, 2025, 4:10 PM");
  assert.equal(startLabel(new Date(2026, 2, 3, 16, 10).getTime(), new Date(2026, 5, 1).getTime()).replace(/\s/g, " "), "Mar 3, 4:10 PM");
});
