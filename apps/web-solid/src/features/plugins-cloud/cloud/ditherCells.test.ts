import { test } from "node:test";
import assert from "node:assert/strict";
import { stackSpans } from "./ditherCells";

test("stacked model shares keep the final model when rounded columns overflow", () => {
  for (const columns of [1, 17, 139, 171, 240]) {
    const spans = stackSpans([34.81 / 123.14, 88.33 / 123.14], columns);
    assert.equal(spans.reduce((sum, segment) => sum + segment.span, 0), columns);
    assert.ok(spans.every(segment => segment.start + segment.span <= columns));
    if (columns > 1) assert.ok(spans[1]!.span > 0);
  }
  assert.deepEqual(stackSpans([0.656, 0.344], 171), [{ start: 0, span: 113 }, { start: 113, span: 58 }]);
});

test("zero shares and empty bars paint no colored columns", () => {
  assert.deepEqual(stackSpans([0, 1], 10), [{ start: 0, span: 0 }, { start: 0, span: 10 }]);
  assert.deepEqual(stackSpans([0.5, 0.5], 0), [{ start: 0, span: 0 }, { start: 0, span: 0 }]);
  assert.deepEqual(stackSpans([], 10), []);
});
