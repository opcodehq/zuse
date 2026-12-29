// @ts-expect-error The project has no types for bun:test; `bun test` provides the module.
import { expect, test } from "bun:test";
import { withinHunk } from "./placement";

test("a comment cannot reach past the hunk it began in", () => {
  const hunks = [
    { additionStart: 1, additionCount: 4, deletionStart: 1, deletionCount: 2 },
    { additionStart: 20, additionCount: 3, deletionStart: 18, deletionCount: 3 },
  ];
  expect(withinHunk(hunks, "new", 2, 4)).toEqual({ startLine: 2, line: 4 });
  expect(withinHunk(hunks, "new", 3, 21)).toEqual({ startLine: 3, line: 4 });
  expect(withinHunk(hunks, "new", 21, 2)).toEqual({ startLine: 20, line: 21 });
  expect(withinHunk(hunks, "old", 19, 1)).toEqual({ startLine: 18, line: 19 });
});
