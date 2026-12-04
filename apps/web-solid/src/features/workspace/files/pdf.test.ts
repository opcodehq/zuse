import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { readFileBytes, readPdf, type FileChunk, PDF_LIMIT } from "./pdf";
const chunk = (data: string, extra: Partial<FileChunk> = {}): FileChunk => ({ checkoutId: "checkout", contentHash: "version", mimeType: "application/pdf", data: btoa(data), nextOffset: data.length, size: data.length, done: true, ...extra });

describe("PDF host reads", () => {
  test("pins subsequent chunks to the first host snapshot", async () => {
    const calls: unknown[] = [];
    const bytes = await readPdf(async (offset, checkout, hash) => {
      calls.push([offset, checkout, hash]);
      return offset === 0 ? chunk("%PDF-", { size: 8, done: false }) : chunk("end", { size: 8, nextOffset: 8 });
    }, null, null, () => false);
    assert.equal(new TextDecoder().decode(bytes), "%PDF-end");
    assert.deepEqual(calls, [[0, null, null], [5, "checkout", "version"]]);
  });

  test("refuses changed identities, malformed offsets and oversized documents", async () => {
    for (const changed of [{ checkoutId: "other" }, { contentHash: "other" }, { size: PDF_LIMIT + 1 }, { nextOffset: 2 }, { done: false }, { mimeType: "text/html" }]) {
      await assert.rejects(readPdf(async () => chunk("PDF", changed), "checkout", "version", () => false));
    }
    let reads = 0;
    await assert.rejects(readPdf(async () => ++reads === 1 ? chunk("%PDF-", { size: 8, done: false }) : chunk("end", { size: 8, nextOffset: 8, contentHash: "new" }), null, null, () => false), /changed/);
  });

  test("stops after a pending read is cancelled without fetching another chunk", async () => {
    let cancelled = false;
    let reads = 0;
    await assert.rejects(readPdf(async () => { reads++; cancelled = true; return chunk("PDF"); }, null, null, () => cancelled), /cancelled/);
    assert.equal(reads, 1);
  });
});

test("downloads retain arbitrary binary and empty files without requiring PDF MIME", async () => {
  const binary = "\x00\xff\x01\x80";
  const bytes = await readFileBytes(async () => chunk(binary, { mimeType: "application/octet-stream" }), null, null, () => false);
  assert.deepEqual(Array.from(bytes), [0, 255, 1, 128]);
  const empty = await readFileBytes(async () => chunk("", { mimeType: "text/plain" }), null, null, () => false);
  assert.equal(empty.length, 0);
});
