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

test("attachment sizes use one decimal below ten and switch units at 100", () => {
  const kb = 1024, mb = kb * kb;
  assert.equal(attachmentSize(99), "99 B");
  assert.equal(attachmentSize(100), "0.1 KB");
  assert.equal(attachmentSize(kb), "1.0 KB");
  assert.equal(attachmentSize(9.96 * kb), "10 KB");
  assert.equal(attachmentSize(12.6 * kb), "13 KB");
  assert.equal(attachmentSize(99 * kb), "99 KB");
  assert.equal(attachmentSize(100 * kb), "0.1 MB");
  assert.equal(attachmentSize(1.5 * mb), "1.5 MB");
  assert.equal(attachmentSize(10.6 * mb), "11 MB");
  assert.equal(attachmentSize(33 * mb), "33 MB");
});
