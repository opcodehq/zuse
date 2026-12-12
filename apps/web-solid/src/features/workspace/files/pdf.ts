// Read a pinned document snapshot through the owning engine, never this browser's disk.
export interface FileChunk {
  checkoutId: string;
  contentHash: string;
  mimeType: string;
  data: string;
  nextOffset: number;
  size: number;
  done: boolean;
}
export const FILE_TRANSFER_LIMIT = 32 * 1024 * 1024;
export const PDF_LIMIT = FILE_TRANSFER_LIMIT;
const CHUNK_LIMIT = 45 * 1024;
export const isPdf = (path: string) => /\.pdf$/i.test(path);

export async function readFileBytes(
  read: (offset: number, checkout: string | null, hash: string | null) => Promise<FileChunk>,
  checkout: string | null,
  hash: string | null,
  cancelled: () => boolean,
  requiredMime?: string,
  progress?: (received: number, size: number) => void,
): Promise<Uint8Array> {
  let bytes: Uint8Array | undefined;
  let offset = 0;
  while (!cancelled()) {
    const chunk = await read(offset, checkout, hash);
    if (cancelled()) throw new Error("File transfer cancelled.");
    if (!Number.isSafeInteger(chunk.size) || chunk.size < 0 || chunk.size > PDF_LIMIT) throw new Error("This file exceeds the 32 MiB transfer limit.");
    if (!chunk.contentHash || (checkout !== null && checkout !== chunk.checkoutId) || (hash !== null && hash !== chunk.contentHash)
      || (bytes && bytes.length !== chunk.size) || (requiredMime !== undefined && chunk.mimeType !== requiredMime)) throw new Error("The file changed. Reopen its preview.");
    if (chunk.data.length > Math.ceil(CHUNK_LIMIT / 3) * 4) throw new Error("Invalid file chunk size.");
    const decoded = atob(chunk.data);
    if ((!decoded.length && !(offset === 0 && chunk.size === 0 && chunk.done)) || decoded.length > CHUNK_LIMIT || chunk.nextOffset !== offset + decoded.length || chunk.nextOffset > chunk.size
      || chunk.done !== (chunk.nextOffset === chunk.size)) throw new Error("Invalid file chunk offset.");
    bytes ??= new Uint8Array(chunk.size);
    for (let i = 0; i < decoded.length; i++) bytes[offset + i] = decoded.charCodeAt(i);
    checkout = chunk.checkoutId;
    hash = chunk.contentHash;
    offset = chunk.nextOffset;
    progress?.(offset, chunk.size);
    if (chunk.done) return bytes;
  }
  throw new Error("File transfer cancelled.");
}

export function readPdf(
  read: (offset: number, checkout: string | null, hash: string | null) => Promise<FileChunk>,
  checkout: string | null,
  hash: string | null,
  cancelled: () => boolean,
): Promise<Uint8Array> {
  return readFileBytes(read, checkout, hash, cancelled, "application/pdf");
}
