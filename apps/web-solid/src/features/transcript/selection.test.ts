import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { selectionWindow } from "./selection";

describe("chat selection window", () => {
  test("keeps the anchor mounted while dragging down or up without gaps", () => {
    assert.deepEqual(selectionWindow([8, 9, 10], [3, 5], 20), [3, 4, 5, 6, 7, 8, 9, 10]);
    assert.deepEqual(selectionWindow([1, 2, 3], [9, 6], 20), [1, 2, 3, 4, 5, 6, 7, 8, 9]);
  });
  test("releases offscreen rows after clearing selection and bounds stale anchors", () => {
    assert.deepEqual(selectionWindow([8, 9], null, 20), [8, 9]);
    assert.deepEqual(selectionWindow([1, 2], [8], 4), [1, 2, 3]);
  });
});
