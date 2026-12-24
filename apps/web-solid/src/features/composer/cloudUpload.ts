// Files on a new cloud chat's first message (crates/ui/src/composer/cloud/launch_upload.rs). The chat is created with
// what each file will be; the computer starts while the files upload to the server in pieces.
export const CHUNK_BYTES = 512 * 1024;
const ATTEMPTS = 5;
// The controller takes 32 requests at once for the whole page, so uploads leave room for everything else.
const IN_FLIGHT = 6;
const CHUNK_TIMEOUT = 60_000;
const COMMIT_TIMEOUT = 150_000;
/** The server holds the message for a limited time; stop well inside it. */
const UPLOAD_BUDGET = 12 * 60_000;
export const backoff = (attempt: number) => 1000 * 2 ** (attempt - 1);

export interface UploadFile { uploadId: string; name: string; file: Blob; sha256: string }
export interface Progress { sent: number; total: number; retrying: number; committed: Set<string>; stopped: boolean }
export const startProgress = (files: UploadFile[], previous?: Progress): Progress => {
  const committed = new Set(previous?.committed);
  return { committed, retrying: 0, stopped: false, total: files.reduce((sum, file) => sum + file.file.size, 0), sent: files.reduce((sum, file) => sum + (committed.has(file.uploadId) ? file.file.size : 0), 0) };
};

const TYPES: Record<string, string> = {
  png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp", avif: "image/avif",
  pdf: "application/pdf", txt: "text/plain", md: "text/markdown", markdown: "text/markdown", json: "application/json", zip: "application/zip",
};
export const mimeFor = (name: string) => TYPES[name.split(".").pop()!.toLowerCase()] ?? "application/octet-stream";

export async function digest(file: Blob) {
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", await file.arrayBuffer()));
  return btoa(String.fromCharCode(...hash)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}
/** Hashes the files; the server only accepts these exact bytes later. */
export const describeFiles = (files: { name: string; file: Blob }[]): Promise<UploadFile[]> =>
  Promise.all(files.map(async ({ name, file }) => ({ uploadId: crypto.randomUUID().replace(/-/g, ""), name, file, sha256: await digest(file) })));
export const pendingAttachments = (files: UploadFile[]) =>
  files.map(file => ({ uploadId: file.uploadId, mimeType: mimeFor(file.name), originalName: file.name, sizeBytes: file.file.size, sha256: file.sha256 }));

export const percent = (progress: Progress) => (progress.total ? Math.min(100, Math.floor((progress.sent / progress.total) * 100)) : 100);
export function uploadLabel(files: { name: string }[], progress: Progress) {
  const done = percent(progress);
  if (progress.retrying > 0) return `Retrying upload · ${done}%`;
  return files.length === 1 ? `Uploading ${files[0]!.name} · ${done}%` : `Uploading ${files.length} files · ${done}%`;
}
const megabytes = (bytes: number) => (bytes / 1e6).toFixed(1);
export const uploadDetail = (progress: Progress) => `${megabytes(progress.sent)} MB of ${megabytes(progress.total)} MB`;
export const uploadFailed = (name: string) => `Couldn't upload ${name}. Your message is saved here.`;

export class UploadFailure extends Error {
  constructor(readonly uploadId: string, readonly fileName: string, message: string) { super(message); }
}
export type AssetCall = (method: "UploadChunk" | "UploadCommit", params: Record<string, unknown>, timeoutMs: number) => Promise<unknown>;

function base64(bytes: Uint8Array) {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(binary);
}

/** Uploads every file not stored yet. Each request is repeated with growing pauses before the upload gives up. Answers with what the server stored, by upload. */
export async function uploadFiles(call: AssetCall, files: UploadFile[], progress: Progress, changed: () => void, sleep = (ms: number) => new Promise<void>(done => setTimeout(done, ms)), now = Date.now) {
  const stored = new Map<string, Record<string, unknown>>();
  const deadline = now() + UPLOAD_BUDGET;
  const pending = files.filter(file => !progress.committed.has(file.uploadId));
  const send = async (file: UploadFile, method: "UploadChunk" | "UploadCommit", params: Record<string, unknown>, timeout: number) => {
    let waiting = false;
    try {
      for (let attempt = 1; ; attempt++) {
        if (progress.stopped) throw new Error("stopped");
        if (now() > deadline) throw new Error("upload took too long");
        try { return await call(method, params, timeout); } catch (error) {
          if (attempt >= ATTEMPTS || progress.stopped) throw error;
          if (!waiting) { waiting = true; progress.retrying++; changed(); }
          await sleep(backoff(attempt));
        }
      }
    } catch (error) {
      // One failed file ends the upload; the other requests stop at their next step.
      progress.stopped = true;
      throw new UploadFailure(file.uploadId, file.name, error instanceof Error ? error.message : String(error));
    } finally {
      if (waiting) { progress.retrying--; changed(); }
    }
  };
  // All pieces share one window in file order; a file is committed when its last piece lands.
  const pieces = pending.flatMap(file => {
    const count = Math.max(1, Math.ceil(file.file.size / CHUNK_BYTES));
    const left = { value: count };
    return Array.from({ length: count }, (_, seq) => ({ file, seq, left }));
  });
  let next = 0;
  const worker = async () => {
    while (next < pieces.length && !progress.stopped) {
      const { file, seq, left } = pieces[next++]!;
      const bytes = new Uint8Array(await file.file.slice(seq * CHUNK_BYTES, (seq + 1) * CHUNK_BYTES).arrayBuffer());
      await send(file, "UploadChunk", { uploadId: file.uploadId, seq, size: file.file.size, data: base64(bytes) }, CHUNK_TIMEOUT);
      progress.sent += bytes.length;
      changed();
      if (--left.value) continue;
      const reply = await send(file, "UploadCommit", { uploadId: file.uploadId, fileName: file.name }, COMMIT_TIMEOUT) as { asset?: { sizeBytes?: number; sha256?: string } } | null;
      if (reply?.asset?.sizeBytes !== file.file.size || reply.asset.sha256 !== file.sha256) {
        progress.stopped = true;
        throw new UploadFailure(file.uploadId, file.name, "the stored file doesn't match the attached one");
      }
      stored.set(file.uploadId, reply.asset);
      progress.committed.add(file.uploadId);
    }
  };
  await Promise.all(Array.from({ length: Math.min(IN_FLIGHT, pieces.length) }, worker));
  return stored;
}
