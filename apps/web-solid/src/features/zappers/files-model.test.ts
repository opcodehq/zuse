import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { folderReview, filesUnder } from "./files-model";
import type { ZapperFile } from "@/core/zapper-types";

const file = (path: string, version = 1, deleted = false): ZapperFile => ({ path, version, content: path, ...(deleted ? { deleted } : {}) });

describe("Zapper file tree", () => {
  test("move and delete keep the reviewed identities across refreshes", () => {
    const files = [{ ...file("a/doc"), itemId: "file" }];
    const ids = { a: "root", "a/b": "child", "a/b/c": "empty", ab: "sibling" };
    const folders = Object.keys(ids);
    const deletion = folderReview(files, folders, ids, "a", true);
    const move = folderReview(files, folders, ids, "a", false);
    files[0]!.itemId = "replacement";
    ids.a = "replacement";
    ids["a/b"] = "replacement";
    assert.deepEqual(deletion.snapshot, [
      { path: "a/doc", version: 1, itemId: "file" },
      { path: "a", version: 0, itemId: "root" },
      { path: "a/b", version: 0, itemId: "child" },
      { path: "a/b/c", version: 0, itemId: "empty" },
    ]);
    assert.deepEqual(move.snapshot, deletion.snapshot.slice(0, 2));
    assert.deepEqual(folderReview(files, folders, undefined, "a", true).snapshot, filesUnder(files, "a"));
    assert.equal(deletion.files.length, 1);
  });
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
