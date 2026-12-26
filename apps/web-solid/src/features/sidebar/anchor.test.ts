import { test } from "node:test";
import assert from "node:assert/strict";
import { anchorShift } from "./anchor";

type Entry = { key: string; size: number };
const entry = (key: string, size: number): Entry => ({ key, size });
const is = (key: string) => (item: Entry) => item.key === key;

test("a zone added above the row moves the row down by its height", () => {
  const before = [entry("a", 40), entry("b", 40)];
  const after = [entry("pinned", 28), ...before];
  assert.equal(anchorShift(before, after, is("b")), 28);
});

test("a zone added below the row does not move it", () => {
  const before = [entry("a", 40), entry("b", 40)];
  const after = [...before, entry("note", 48)];
  assert.equal(anchorShift(before, after, is("a")), 0);
});

test("removing the zone moves the row back up", () => {
  const before = [entry("pinned", 28), entry("a", 40)];
  const after = [entry("a", 40)];
  assert.equal(anchorShift(before, after, is("a")), -28);
});

test("a row missing from one list gives no shift", () => {
  const before = [entry("a", 40)];
  const after = [entry("pinned", 28)];
  assert.equal(anchorShift(before, after, is("a")), 0);
  assert.equal(anchorShift(after, before, is("a")), 0);
});

test("a first row's own gap counts: it grows once a section appears above it", () => {
  const before = [{ size: 50, top: 0, id: "a" }];
  const after = [{ size: 28, top: 0, id: "pinned" }, { size: 60, top: 10, id: "a" }];
  assert.equal(anchorShift(before, after, (item) => item.id === "a"), 38);
});
