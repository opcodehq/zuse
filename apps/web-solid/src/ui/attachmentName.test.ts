import { test } from "node:test";
import assert from "node:assert/strict";
import { attachmentName, attachmentSize } from "./attachmentName";

test("attachment labels separate stems from extensions without losing meaningful dots", () => {
  assert.deepEqual(attachmentName("资源与解压说明.pdf"), { stem: "资源与解压说明", type: "PDF" });
  assert.deepEqual(attachmentName("report.final.PDF"), { stem: "report.final", type: "PDF" });
  assert.deepEqual(attachmentName("archive.tar.gz"), { stem: "archive", type: "TAR.GZ" });
  assert.deepEqual(attachmentName(".env"), { stem: ".env", type: "FILE" });
  assert.deepEqual(attachmentName("README"), { stem: "README", type: "FILE" });
});

test("attachment sizes omit redundant decimal zeroes", () => {
  assert.equal(attachmentSize(33 * 1024 * 1024), "33 MB");
  assert.equal(attachmentSize(1.5 * 1024 * 1024), "1.5 MB");
});
