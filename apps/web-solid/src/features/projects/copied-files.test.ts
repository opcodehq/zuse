import { test } from "node:test";
import assert from "node:assert/strict";
import { copiedFiles } from "./copied-files";

test("copied and skipped files make one line", () => {
  const skipped = { path: ".env.local", skipped: "not found in the project" };
  assert.equal(copiedFiles([]), "");
  assert.equal(copiedFiles([{ path: ".env" }]), "Copied .env");
  assert.equal(copiedFiles([{ path: ".env" }, skipped]), "Copied .env. Skipped .env.local: not found in the project");
  assert.equal(copiedFiles([{ path: "a" }, { path: "b" }, skipped, skipped]), "Copied 2 files. Skipped 2 files");
});
