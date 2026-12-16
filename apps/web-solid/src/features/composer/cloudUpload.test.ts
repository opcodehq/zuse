import assert from "node:assert/strict";
import test from "node:test";
import { CHUNK_BYTES, describeFiles, mimeFor, pendingAttachments, startProgress, uploadDetail, uploadFiles, UploadFailure, uploadLabel, type UploadFile } from "./cloudUpload";

const blob = (size: number) => new Blob([new Uint8Array(size).fill(7)]);
const quiet = async () => {};
const server = (files: UploadFile[], fail: (method: string, params: Record<string, unknown>) => boolean = () => false) => {
  const calls: [string, Record<string, unknown>][] = [];
  return { calls, call: async (method: string, params: Record<string, unknown>) => {
    calls.push([method, params]);
    if (fail(method, params)) throw new Error("no");
    const file = files.find(row => row.uploadId === params.uploadId)!;
    return method === "UploadCommit" ? { asset: { sizeBytes: file.file.size, sha256: file.sha256 } } : {};
  } };
};

test("files go up in pieces, then commit once", async () => {
  const files = await describeFiles([{ name: "big.png", file: blob(CHUNK_BYTES + 10) }]);
  const { calls, call } = server(files);
  const progress = startProgress(files);
  await uploadFiles(call, files, progress, () => {}, quiet);
  assert.deepEqual(calls.map(([method]) => method).sort(), ["UploadChunk", "UploadChunk", "UploadCommit"]);
  assert.equal(calls[2]![0], "UploadCommit");
  assert.equal(uploadLabel(files, progress), "Uploading big.png · 100%");
  assert.equal(uploadDetail(progress), "0.5 MB of 0.5 MB");
});

test("a failed file names itself after five tries, and a retry skips stored files", async () => {
  const files = await describeFiles([{ name: "a.txt", file: blob(10) }, { name: "b.txt", file: blob(30) }]);
  const bad = files[1]!.uploadId;
  const first = server(files, (_, params) => params.uploadId === bad);
  const progress = startProgress(files);
  await assert.rejects(uploadFiles(first.call, files, progress, () => {}, quiet), (error: UploadFailure) => error.fileName === "b.txt" && error.uploadId === bad);
  assert.equal(first.calls.filter(([, params]) => params.uploadId === bad).length, 5);
  const again = startProgress(files, progress);
  assert.equal(again.sent, 10);
  const second = server(files);
  await uploadFiles(second.call, files, again, () => {}, quiet);
  assert.ok(second.calls.every(([, params]) => params.uploadId === bad));
});

test("a stored file that differs is refused", async () => {
  const files = await describeFiles([{ name: "a.txt", file: blob(3) }]);
  await assert.rejects(uploadFiles(async () => ({ asset: { sizeBytes: 4, sha256: "x" } }), files, startProgress(files), () => {}, quiet), /doesn't match/);
});

test("the create request describes each file", async () => {
  const files = await describeFiles([{ name: "Shot.JPG", file: blob(3) }]);
  const [row] = pendingAttachments(files);
  assert.deepEqual([row!.mimeType, row!.originalName, row!.sizeBytes], ["image/jpeg", "Shot.JPG", 3]);
  assert.match(row!.uploadId, /^[A-Za-z0-9_-]{1,64}$/);
  assert.match(row!.sha256, /^[A-Za-z0-9_-]{43}$/);
  assert.equal(mimeFor("data.bin"), "application/octet-stream");
});
