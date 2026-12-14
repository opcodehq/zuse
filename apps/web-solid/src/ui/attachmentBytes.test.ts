import { test } from "node:test";
import assert from "node:assert/strict";
import { readAttachmentBytes } from "./attachmentBytes";

test("attachment reads join binary chunks and allow empty files", async () => {
  const bytes = await readAttachmentBytes(async offset => offset === 0
    ? { data: btoa("%PDF-"), nextOffset: 5, done: false }
    : { data: btoa("\x00\xff"), nextOffset: 7, done: true }, () => false);
  assert.deepEqual(Array.from(bytes), [37, 80, 68, 70, 45, 0, 255]);
  assert.equal((await readAttachmentBytes(async () => ({ data: "", nextOffset: 0, done: true }), () => false)).length, 0);
});

test("attachment reads reject invalid progress and cancellation", async () => {
  for (const chunk of [{ data: "", nextOffset: 0, done: false }, { data: btoa("x"), nextOffset: 5, done: true }]) {
    await assert.rejects(readAttachmentBytes(async () => chunk, () => false), /offset/);
  }
  let cancelled = false;
  await assert.rejects(readAttachmentBytes(async () => {
    cancelled = true;
    return { data: btoa("x"), nextOffset: 1, done: true };
  }, () => cancelled), /cancelled/);
});
