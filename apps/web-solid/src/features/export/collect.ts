// What an export reads from the engine: the whole transcript, full tool output, and attachment bytes.
import { chatRequest } from "@/core/chat";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import type { SessionMessageEntry, TranscriptUpdate } from "@/core/protocol";

const LOAD_TIMEOUT_MS = 30_000;
const BLOB_PAGE = 65_536;
/** Tool output past this is cut, as in the transcript. */
const BLOB_MAX = 512 * 1024;
/** The engine refuses uploads above this, so no attachment is larger. */
export const ATTACHMENT_MAX = 32 * 1024 * 1024;

/** Every entry of a chat. The first frame of the watch is the whole transcript, so one frame is all it takes. */
export function fetchTranscript(chatId: string): Promise<SessionMessageEntry[]> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      sub.cancel();
      reject(new Error("The chat took too long to load."));
    }, LOAD_TIMEOUT_MS);
    const sub = rpc.subscribe<TranscriptUpdate>(
      M.WATCH_DOC_MESSAGES,
      chatRequest(chatId),
      (update) => {
        if (!("reset" in update)) return;
        clearTimeout(timer);
        sub.cancel();
        resolve(update.reset);
      },
      (error) => {
        clearTimeout(timer);
        reject(error ?? new Error("The chat closed before it loaded."));
      },
    );
  });
}

interface BlobPage {
  text: string;
  nextOffset: number;
  totalBytes: number;
  done: boolean;
}

/** One tool's full output, or undefined when it cannot be read: the stored summary is the fallback. */
async function fetchOutput(ref: string, device: string | null): Promise<string | undefined> {
  try {
    let text = "";
    let offset = 0;
    for (;;) {
      const page = await rpc.call<BlobPage>(M.FETCH_TOOL_BLOB, { blobRef: ref, offset, limit: BLOB_PAGE, targetDeviceId: device });
      if (page.nextOffset < offset || page.nextOffset > page.totalBytes) return undefined;
      text += page.text;
      if (page.done || page.nextOffset === offset) return text;
      if (page.nextOffset >= BLOB_MAX) return `${text}\n… output cut at ${BLOB_MAX / 1024} KB of ${Math.ceil(page.totalBytes / 1024)} KB`;
      offset = page.nextOffset;
    }
  } catch {
    return undefined;
  }
}

/** Run `work` over `items`, a few at a time. */
async function pool<T>(items: readonly T[], width: number, work: (item: T) => Promise<void>) {
  let next = 0;
  await Promise.all(
    Array.from({ length: Math.min(width, items.length) }, async () => {
      while (next < items.length) await work(items[next++]!);
    }),
  );
}

export async function fetchOutputs(refs: readonly string[], device: string | null): Promise<Map<string, string>> {
  const outputs = new Map<string, string>();
  await pool(refs, 4, async (ref) => {
    const text = await fetchOutput(ref, device);
    if (text !== undefined) outputs.set(ref, text);
  });
  return outputs;
}

interface AttachmentChunk {
  data: string;
  nextOffset: number;
  done: boolean;
}

/** How long one chunk read may take. The engine's own read goes on after this; the export does not wait for it. */
const CHUNK_TIMEOUT_MS = 30_000;

function withDeadline<T>(work: Promise<T>, ms: number): Promise<T> {
  let timer: ReturnType<typeof setTimeout>;
  const deadline = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error("The file read timed out.")), ms);
  });
  return Promise.race([work, deadline]).finally(() => clearTimeout(timer));
}

/** An attachment's bytes, read in chunks from the device that owns it. */
export async function fetchAttachment(path: string, device: string | null): Promise<Uint8Array> {
  const chunks: Uint8Array[] = [];
  let offset = 0;
  for (;;) {
    const chunk = await withDeadline(rpc.call<AttachmentChunk>(M.READ_ATTACHMENT_CHUNK, { path, offset, targetDeviceId: device }), CHUNK_TIMEOUT_MS);
    const binary = atob(chunk.data);
    if (chunk.nextOffset !== offset + binary.length || (!chunk.done && !binary.length)) throw new Error("The file read did not advance.");
    if (chunk.nextOffset > ATTACHMENT_MAX) throw new Error("The file is too large.");
    chunks.push(Uint8Array.from(binary, (c) => c.charCodeAt(0)));
    offset = chunk.nextOffset;
    if (chunk.done) break;
  }
  const bytes = new Uint8Array(offset);
  let at = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, at);
    at += chunk.length;
  }
  return bytes;
}

/** Read each path. Files that cannot be read are returned by name, never thrown. */
export async function fetchAttachments(paths: readonly string[], device: string | null) {
  const bytes = new Map<string, Uint8Array>();
  const failed: string[] = [];
  await pool(paths, 3, async (path) => {
    try {
      bytes.set(path, await fetchAttachment(path, device));
    } catch {
      failed.push(path);
    }
  });
  return { bytes, failed };
}
