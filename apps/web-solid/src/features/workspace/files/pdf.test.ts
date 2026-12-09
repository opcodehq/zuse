import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileBytes, type FileChunk } from "./pdf";
const chunk = (data: string, extra: Partial<FileChunk> = {}): FileChunk => ({ checkoutId: "checkout", contentHash: "version", mimeType: "application/pdf", data: btoa(data), nextOffset: data.length, size: data.length, done: true, ...extra });

test("downloads retain arbitrary binary and empty files without requiring PDF MIME", async () => {
  const binary = "\x00\xff\x01\x80";
  const bytes = await readFileBytes(async () => chunk(binary, { mimeType: "application/octet-stream" }), null, null, () => false);
  assert.deepEqual(Array.from(bytes), [0, 255, 1, 128]);
  const empty = await readFileBytes(async () => chunk("", { mimeType: "text/plain" }), null, null, () => false);
  assert.equal(empty.length, 0);
});
