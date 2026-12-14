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

test("attachment sizes use binary units and three significant digits", () => {
  const kb = 1024, mb = kb * kb;
  assert.equal(attachmentSize(0), "0 B");
  assert.equal(attachmentSize(512), "512 B");
  assert.equal(attachmentSize(kb), "1 KB");
  assert.equal(attachmentSize(251 * kb), "251 KB");
  assert.equal(attachmentSize(1.5 * mb), "1.5 MB");
  assert.equal(attachmentSize(12345678), "11.8 MB");
  assert.equal(attachmentSize(32 * mb), "32 MB");
  assert.equal(attachmentSize(1024 * mb), "1 GB");
});
