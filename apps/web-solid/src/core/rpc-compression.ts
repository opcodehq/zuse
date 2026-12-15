// Streaming deflate-stream-v1 and legacy gzip-v1 frame decoding over WebSockets.
// Matches crates/serve/src/browser_io.rs and crates/serve/src/managed.rs.

export const RPC_COMPRESSION = "deflate-stream-v1";
export const MAX_RPC_FRAME_BYTES = 16 * 1024 * 1024;

export function supportsRpcCompression(): boolean {
  try {
    new DecompressionStream("deflate");
    return true;
  } catch {
    return false;
  }
}

export function withRpcCompression(url: string): string {
  if (!supportsRpcCompression() || url.includes("rpcCompression=")) return url;
  return `${url}${url.includes("?") ? "&" : "?"}rpcCompression=${RPC_COMPRESSION}`;
}

export interface RpcStreamDecoder {
  decode(bytes: Uint8Array, maxBytes?: number): Promise<string>;
  close(): void;
}

export function createRpcStreamDecoder({ timeoutMs = 15_000 } = {}): RpcStreamDecoder {
  let reader: ReadableStreamDefaultReader<Uint8Array> | undefined;
  let writer: WritableStreamDefaultWriter<BufferSource> | undefined;
  let failed = false;

  const close = () => {
    if (failed) return;
    failed = true;
    void reader?.cancel().catch(() => {});
    void writer?.abort().catch(() => {});
  };

  return {
    close,
    async decode(bytes: Uint8Array, maxBytes = MAX_RPC_FRAME_BYTES): Promise<string> {
      if (failed) throw new Error("Engine compression stream is closed");
      if (bytes.length < 7 || bytes[0] !== 0x5a || bytes[1] !== 0x44) {
        throw new Error("Unexpected compressed engine frame");
      }
      const expected = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getUint32(2, true);
      if (expected === 0 || expected > maxBytes) {
        close();
        throw new Error("Decoded engine frame exceeds the message limit");
      }
      if (!reader || !writer) {
        const stream = new DecompressionStream("deflate");
        reader = stream.readable.getReader();
        writer = stream.writable.getWriter();
      }
      const activeReader = reader;
      const activeWriter = writer;
      // Drain while writing: native TransformStream backpressure otherwise
      // deadlocks on large snapshots. Calls are serialized by the receiver.
      const write = activeWriter.write(bytes.subarray(6) as BufferSource);
      write.catch(() => {});
      const decoder = new TextDecoder("utf-8", { fatal: true });
      const chunks: string[] = [];
      let total = 0;
      const deadline = setTimeout(close, timeoutMs);
      try {
        while (total < expected) {
          const { value, done } = await activeReader.read();
          if (done || !value) throw new Error("Truncated engine compression stream");
          total += value.byteLength;
          if (total > expected) throw new Error("Decoded engine frame exceeds the message limit");
          chunks.push(decoder.decode(value, { stream: true }));
        }
        await write;
        chunks.push(decoder.decode());
        return chunks.join("");
      } catch (error) {
        close();
        throw error;
      } finally {
        clearTimeout(deadline);
      }
    },
  };
}

async function decodeGzipFrame(bytes: Uint8Array, maxBytes: number): Promise<string> {
  const stream = new DecompressionStream("gzip");
  const reader = stream.readable.getReader();
  const writer = stream.writable.getWriter();
  const write = writer.write(bytes.slice()).then(() => writer.close());
  write.catch(() => {});
  const decoder = new TextDecoder("utf-8", { fatal: true });
  const chunks: string[] = [];
  let total = 0;
  try {
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > maxBytes) {
        await reader.cancel();
        throw new Error("Decoded engine frame exceeds the message limit");
      }
      chunks.push(decoder.decode(value, { stream: true }));
    }
    await write;
    chunks.push(decoder.decode());
    return chunks.join("");
  } finally {
    reader.releaseLock();
  }
}

export async function decodeRpcBinaryFrame(
  bytes: Uint8Array,
  streamDecoder: RpcStreamDecoder,
  maxBytes = MAX_RPC_FRAME_BYTES,
): Promise<string> {
  if (bytes.length >= 2 && bytes[0] === 0x5a && bytes[1] === 0x44) {
    return streamDecoder.decode(bytes, maxBytes);
  }
  if (bytes.length >= 2 && bytes[0] === 0x1f && bytes[1] === 0x8b) {
    return decodeGzipFrame(bytes, maxBytes);
  }
  throw new Error("Unexpected compressed engine frame");
}

/**
 * Preserves strict WebSocket arrival order across synchronous text frames and
 * asynchronous DecompressionStream binary frames so deltas never overtake snapshots.
 */
export function createOrderedFrameReceiver(options: {
  onText: (text: string) => void;
  onError: (error: Error) => void;
  maxBytes?: number;
  timeoutMs?: number;
}) {
  const maxBytes = options.maxBytes ?? MAX_RPC_FRAME_BYTES;
  const decoder = createRpcStreamDecoder({ timeoutMs: options.timeoutMs });
  let pending: Promise<void> | null = null;
  let closed = false;

  const close = () => {
    if (closed) return;
    closed = true;
    decoder.close();
  };

  const enqueue = (task: () => Promise<void>) => {
    const current: Promise<void> = (pending ?? Promise.resolve())
      .then(async () => {
        if (closed) return;
        await task();
      })
      .catch((error: unknown) => {
        if (closed) return;
        close();
        options.onError(error instanceof Error ? error : new Error(String(error)));
      })
      .finally(() => {
        if (pending === current) pending = null;
      });
    pending = current;
  };

  const push = (data: unknown) => {
    if (closed) return;
    if (typeof data === "string") {
      if (pending === null) {
        options.onText(data);
        return;
      }
      enqueue(async () => {
        options.onText(data);
      });
      return;
    }
    if (
      data instanceof ArrayBuffer ||
      ArrayBuffer.isView(data) ||
      (typeof Blob !== "undefined" && data instanceof Blob)
    ) {
      enqueue(async () => {
        let bytes: Uint8Array;
        if (data instanceof ArrayBuffer) {
          bytes = new Uint8Array(data);
        } else if (ArrayBuffer.isView(data)) {
          bytes = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
        } else {
          bytes = new Uint8Array(await (data as Blob).arrayBuffer());
        }
        const text = await decodeRpcBinaryFrame(bytes, decoder, maxBytes);
        if (!closed) options.onText(text);
      });
      return;
    }
    close();
    options.onError(new Error("Unexpected transport frame"));
  };

  return { push, close };
}
