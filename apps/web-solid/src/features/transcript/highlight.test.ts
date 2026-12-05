import { test } from "node:test";
import assert from "node:assert/strict";
import { widestLine } from "./highlight";

test("widestLine measures the longest line in columns", () => {
  assert.equal(widestLine(""), 0);
  assert.equal(widestLine("ab\nabcdef\nabc"), 6);
});

test("widestLine expands tabs to 4 stops and counts wide characters twice", () => {
  assert.equal(widestLine("\tab"), 6);
  assert.equal(widestLine("a\tb"), 5);
  assert.equal(widestLine("日本"), 4);
});
