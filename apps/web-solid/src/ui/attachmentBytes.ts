export interface AttachmentChunk { data: string; nextOffset: number; done: boolean }

/** Read through the owning engine, with bounded memory and validated offsets. */
export async function readAttachmentBytes(read: (offset: number) => Promise<AttachmentChunk>, cancelled: () => boolean, maxBytes = 32 * 1024 * 1024): Promise<Uint8Array> {
  const chunks: Uint8Array[] = [];
  let offset = 0;
  while (!cancelled()) {
    const chunk = await read(offset);
    if (cancelled()) throw new Error("Attachment read cancelled.");
    if (chunk.data.length > 128 * 1024) throw new Error("Invalid attachment chunk size.");
    const raw = atob(chunk.data);
    if (chunk.nextOffset !== offset + raw.length || (!chunk.done && !raw.length)) throw new Error("Invalid attachment chunk offset.");
    offset = chunk.nextOffset;
    if (offset > maxBytes) throw new Error(`This preview exceeds the ${maxBytes / 1024} KiB limit. Download the file to open it.`);
    chunks.push(Uint8Array.from(raw, c => c.charCodeAt(0)));
    if (chunk.done) {
      const bytes = new Uint8Array(offset);
      let start = 0;
      for (const part of chunks) { bytes.set(part, start); start += part.length; }
      return bytes;
    }
  }
  throw new Error("Attachment read cancelled.");
}
