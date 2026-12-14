import { test } from "node:test";
import assert from "node:assert/strict";
import { attachmentPreview, attachmentText } from "./attachmentPreviewModel";
import { readAttachmentBytes } from "./attachmentBytes";

test("preview classification keeps unsupported formats download-only", () => {
  for (const [name, kind] of [["notes.txt", "text"], ["README", "text"], ["report.CSV", "text"], ["安全.html", "text"], ["doc.md", "markdown"], ["sound.mp3", "audio"], ["clip.WEBM", "video"]] as const) assert.equal(attachmentPreview(name)?.kind, kind);
  for (const name of ["file.docx", "archive.zip", "opaque.bin"]) assert.equal(attachmentPreview(name), null);
});

test("text previews preserve Unicode and reject binary or invalid encoding", () => {
  assert.equal(attachmentText(new TextEncoder().encode("你好\n<script>alert(1)</script>")), "你好\n<script>alert(1)</script>");
  assert.equal(attachmentText(new Uint8Array([255, 254, 65, 0])), "A");
  assert.throws(() => attachmentText(new Uint8Array([0, 1, 2])), /binary/);
  assert.throws(() => attachmentText(new Uint8Array([255, 255])));
});

test("text preview limits reject content while reading", async () => {
  await assert.rejects(readAttachmentBytes(async () => ({ data: btoa("too big"), nextOffset: 7, done: true }), () => false, 4), /limit/);
});
