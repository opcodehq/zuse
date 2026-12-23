import { test } from "node:test";
import assert from "node:assert/strict";
import { arrangeFiles, type Ranks } from "./order-model";

const rank = (position: number) => ({ position, group: "source", collapsed: false });
const ranks: Ranks = new Map([["a.lock", rank(2)], ["src/b.ts", rank(0)], ["test/b.ts", rank(1)]]);
const files = ["a.lock", "new.ts", "src/b.ts", "test/b.ts"];
const arrange = (known: Ranks | undefined, order: "importance" | "path") => arrangeFiles(files, (path) => path, known, order);

test("files follow the engine's order, with unranked ones after", () => {
  assert.deepEqual(arrange(ranks, "importance"), ["src/b.ts", "test/b.ts", "a.lock", "new.ts"]);
});

test("path order, and an engine without ranks, keep the patch's order", () => {
  assert.deepEqual(arrange(ranks, "path"), files);
  assert.deepEqual(arrange(undefined, "importance"), files);
  assert.deepEqual(files, ["a.lock", "new.ts", "src/b.ts", "test/b.ts"]);
});
