import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { constants, createDeflate, gzipSync } from "node:zlib";
import {
  createOrderedFrameReceiver,
  createRpcStreamDecoder,
  decodeRpcBinaryFrame,
  supportsRpcCompression,
  withRpcCompression,
} from "./rpc-compression";

function makeZlibStreamEncoder() {
  const deflate = createDeflate({ level: 3 });
  let chunks: Buffer[] = [];
  let queue: Promise<void> = Promise.resolve();
  deflate.on("data", (chunk: Buffer) => {
    chunks.push(chunk);
  });
  return {
    encode(text: string): Promise<Uint8Array> {
      const raw = Buffer.from(text, "utf8");
      const task = queue.then(
        () =>
          new Promise<Uint8Array>((resolve, reject) => {
            chunks = [];
            deflate.write(raw, (err) => {
              if (err) {
                reject(err);
                return;
              }
              deflate.flush(constants.Z_SYNC_FLUSH, () => {
                const payload = Buffer.concat(chunks);
                const out = Buffer.allocUnsafe(6 + payload.length);
                out[0] = 0x5a; // 'Z'
                out[1] = 0x44; // 'D'
                out.writeUInt32LE(raw.length, 2);
                payload.copy(out, 6);
                resolve(new Uint8Array(out));
              });
            });
          }),
      );
      queue = task.then(
        () => undefined,
        () => undefined,
      );
      return task;
    },
    close() {
      deflate.destroy();
    },
  };
}

describe("rpc-compression", () => {
  test("withRpcCompression appends deflate-stream-v1 query idempotently when supported", () => {
    assert.equal(supportsRpcCompression(), true);
    assert.equal(
      withRpcCompression("wss://localhost:3000/api/rpc"),
      "wss://localhost:3000/api/rpc?rpcCompression=deflate-stream-v1",
    );
    assert.equal(
      withRpcCompression("wss://host/api/account-rpc?token=1"),
      "wss://host/api/account-rpc?token=1&rpcCompression=deflate-stream-v1",
    );
    assert.equal(
      withRpcCompression("wss://host/api/rpc?rpcCompression=deflate-stream-v1"),
      "wss://host/api/rpc?rpcCompression=deflate-stream-v1",
    );
  });

  test("decodes multi-frame ZD stateful deflate streams and NDJSON batches with large byte savings", async () => {
    const encoder = makeZlibStreamEncoder();
    const decoder = createRpcStreamDecoder();
    try {
      const frames = [
        JSON.stringify({
          id: 1,
          item: Array.from({ length: 18 }, (_, i) => ({
            id: `chat-${i}`,
            deviceId: "dev-local-1",
            title: `Refactor module ${i}`,
            archived: false,
            config: { harness: "claude-code", model: "claude-opus-4-6", sandbox: "workspace-write" },
          })),
        }),
        JSON.stringify({
          id: 2,
          item: Array.from({ length: 18 }, (_, i) => ({
            chatId: `chat-${i}`,
            deviceId: "dev-local-1",
            status: i % 3 === 0 ? "working" : "idle",
            updatedAt: "2026-12-09T16:00:00Z",
          })),
        }),
        [
          JSON.stringify({
            id: 3,
            item: {
              upsert: [
                {
                  after: null,
                  entry: {
                    id: "msg-1",
                    role: "assistant",
                    createdAt: 1796832000000,
                    deviceId: "dev-local-1",
                    status: "streaming",
                    parts: [{ kind: "text", id: "p1", text: "Inspecting workspace compression pipeline " }],
                  },
                },
              ],
              count: 1,
            },
          }),
          JSON.stringify({
            id: 3,
            item: { append: [{ entry: "msg-1", part: "p1", text: "and verifying wire frames.", len: 68 }], count: 1 },
          }),
        ].join("\n"),
        JSON.stringify({
          id: 3,
          item: { append: [{ entry: "msg-1", part: "p1", text: " Done!", len: 74 }], count: 1 },
        }),
      ];

      let rawBytes = 0;
      let wireBytes = 0;
      for (const expected of frames) {
        const packet = await encoder.encode(expected);
        rawBytes += Buffer.byteLength(expected, "utf8");
        wireBytes += packet.byteLength;
        const decoded = await decodeRpcBinaryFrame(packet, decoder);
        assert.equal(decoded, expected);
      }

      const savedPct = 100 * (1 - wireBytes / rawBytes);
      console.log(`MEASURED_PR9_WS_DEFLATE raw=${rawBytes} wire=${wireBytes} saved=${savedPct.toFixed(1)}%`);
      assert.ok(wireBytes < rawBytes * 0.4, `expected >60% compression, got ${savedPct.toFixed(1)}%`);
    } finally {
      decoder.close();
      encoder.close();
    }
  });

  test("createOrderedFrameReceiver preserves FIFO order across binary and synchronous text frames", async () => {
    const encoder = makeZlibStreamEncoder();
    const received: string[] = [];
    const errors: Error[] = [];
    const receiver = createOrderedFrameReceiver({
      onText: (text) => received.push(text),
      onError: (err) => errors.push(err),
    });
    try {
      const snapshotText = JSON.stringify({
        id: 7,
        item: { reset: [{ id: "e1", role: "assistant", parts: [{ kind: "text", id: "t1", text: "Hello".repeat(80) }] }] },
      });
      const deltaText = JSON.stringify({
        id: 7,
        item: { append: [{ entry: "e1", part: "t1", text: "!", len: 401 }], count: 1 },
      });
      const compressedSnapshot = await encoder.encode(snapshotText);
      const bufferCopy = compressedSnapshot.buffer.slice(
        compressedSnapshot.byteOffset,
        compressedSnapshot.byteOffset + compressedSnapshot.byteLength,
      );

      // Push binary compressed snapshot followed immediately by a plain string delta.
      receiver.push(bufferCopy);
      receiver.push(deltaText);

      // Flush the ordered async queue.
      await new Promise((resolve) => setTimeout(resolve, 30));

      assert.deepEqual(errors, []);
      assert.deepEqual(received, [snapshotText, deltaText]);
    } finally {
      receiver.close();
      encoder.close();
    }
  });

  test("decodes legacy gzip-v1 frames and rejects oversized or corrupt frames", async () => {
    const decoder = createRpcStreamDecoder();
    try {
      const text = JSON.stringify({ id: 9, ok: { hello: "gzip-legacy-compat".repeat(12) } });
      const gz = new Uint8Array(gzipSync(Buffer.from(text, "utf8")));
      const decoded = await decodeRpcBinaryFrame(gz, decoder);
      assert.equal(decoded, text);

      const bogus = new Uint8Array([0x5a, 0x44, 0xff, 0xff, 0xff, 0x7f, 0x78, 0x9c]);
      await assert.rejects(() => decodeRpcBinaryFrame(bogus, decoder, 1024), /message limit/);
      await assert.rejects(() => decodeRpcBinaryFrame(new Uint8Array([0x00, 0x01, 0x02]), decoder), /Unexpected/);
    } finally {
      decoder.close();
    }
  });
});
