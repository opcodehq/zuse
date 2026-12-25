import { frameId } from "@/features/connection/multi/model";
// Staged attachments, kept in IndexedDB so a reload does not lose them. A `File` does not fit in the JSON drafts.
// The records mirror the composer's staged attachments: each one is deleted when the user removes it or sends it.
// Storage is best effort; when it is not available (a private window), attachments last for the tab.

/** A record older than this is dropped, so a chat that was never reopened does not keep files forever. */
export const ATTACHMENT_TTL = 7 * 24 * 60 * 60 * 1000;

const NAME = "zuse.web.composer.attachments.v1" + (frameId() ? `:computer:${frameId()}` : "");
const STORE = "attachments";

export interface StoredAttachment {
  id: string;
  /** The draft slot (chat id, or "" for the new-chat canvas) the file belongs to. */
  key: string;
  name: string;
  mime: string;
  size: number;
  file: File;
  /** The engine copy, when the upload finished. A reload then checks it instead of uploading again. */
  uploadId?: string;
  path?: string;
  /** The cloud's own copy, when a message that was taken back had uploaded it. */
  asset?: Record<string, unknown>;
  savedAt: number;
}

export const isExpired = (savedAt: number, now = Date.now()) => !(now - savedAt < ATTACHMENT_TTL);

let opened: Promise<IDBDatabase> | undefined;
function open(): Promise<IDBDatabase> {
  opened ??= new Promise<IDBDatabase>((resolve, reject) => {
    if (typeof indexedDB === "undefined") return reject(new Error("IndexedDB is not available"));
    const request = indexedDB.open(NAME, 1);
    request.onupgradeneeded = () => {
      const store = request.result.createObjectStore(STORE, { keyPath: "id" });
      store.createIndex("key", "key");
      store.createIndex("savedAt", "savedAt");
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
  return opened;
}

async function run<T>(mode: IDBTransactionMode, work: (store: IDBObjectStore) => IDBRequest<T> | void): Promise<T | undefined> {
  try {
    const db = await open();
    return await new Promise<T | undefined>((resolve, reject) => {
      const tx = db.transaction(STORE, mode);
      const request = work(tx.objectStore(STORE));
      tx.oncomplete = () => resolve(request?.result);
      tx.onerror = tx.onabort = () => reject(tx.error);
    });
  } catch {
    // Storage may be refused or full. The file stays staged in memory; only the reload copy is missing.
    return undefined;
  }
}

export const saveAttachment = (record: StoredAttachment) => run("readwrite", (store) => store.put(record)).then(() => undefined);
export const deleteAttachment = (id: string) => run("readwrite", (store) => store.delete(id)).then(() => undefined);

/** Delete every record of one draft slot. */
export const deleteAttachments = (key: string) =>
  run("readwrite", (store) => {
    const request = store.index("key").openKeyCursor(IDBKeyRange.only(key));
    request.onsuccess = () => {
      const cursor = request.result;
      if (!cursor) return;
      store.delete(cursor.primaryKey);
      cursor.continue();
    };
  }).then(() => undefined);

/** Delete the expired records. Runs whenever a file is staged and when the page starts. */
export const pruneAttachments = (now = Date.now()) =>
  run("readwrite", (store) => {
    const request = store.index("savedAt").openKeyCursor(IDBKeyRange.upperBound(now - ATTACHMENT_TTL, true));
    request.onsuccess = () => {
      const cursor = request.result;
      if (!cursor) return;
      store.delete(cursor.primaryKey);
      cursor.continue();
    };
  }).then(() => undefined);

/** The records that have not expired, oldest first. */
export async function loadAttachments(now = Date.now()): Promise<StoredAttachment[]> {
  const all = (await run<StoredAttachment[]>("readonly", (store) => store.getAll())) ?? [];
  return all.filter((record) => !isExpired(record.savedAt, now)).sort((a, b) => a.savedAt - b.savedAt);
}
