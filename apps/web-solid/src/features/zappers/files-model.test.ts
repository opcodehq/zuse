import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { filesUnder } from "./files-model";
import type { ZapperFile } from "@/core/zapper-types";

const file = (path: string, version = 1, deleted = false): ZapperFile => ({ path, version, content: path, ...(deleted ? { deleted } : {}) });

describe("Zapper file tree", () => {
  test("folder confirmations preserve stable Drive identities", () => {
    const remote = { ...file("reports/result.md"), itemId: "drive-item-original" };
    assert.deepEqual(filesUnder([remote], "reports"), [
      { path: "reports/result.md", version: 1, itemId: "drive-item-original" },
    ]);
  });
  test("a folder action names every live file under it, however deep, and nothing beside it", () => {
    const files = [file("a/x.md", 3), file("a/x.md", 4), file("a/deep/y.md"), file("ab.md"), file("a/old.md", 1), file("a/old.md", 2, true)];
    assert.deepEqual(filesUnder(files, "a"), [
      { path: "a/deep/y.md", version: 1 },
      { path: "a/x.md", version: 4 },
    ]);
  });
});
