import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { keepSubscribed } from "./live-stream";
import { RpcError } from "./rpc";

function setup() {
  let now = 0;
  let timer: { at: number; callback: () => void } | null = null;
  const waits: number[] = [];
  const streams: { item(value: unknown): void; end(error?: RpcError): void; cancelled: boolean }[] = [];
  const client = {
    connected: true,
    subscribe<T>(_method: string, _params: unknown, onItem: (value: T) => void, onEnd: (error?: RpcError) => void = () => {}) {
      const stream = { item: onItem as (value: unknown) => void, end: onEnd, cancelled: false };
      streams.push(stream);
      return { cancel: () => void (stream.cancelled = true) };
    },
  };
  const clock = {
    now: () => now,
    setTimer(callback: () => void, delay: number): unknown { waits.push(delay); return (timer = { at: now + delay, callback }); },
    clearTimer(target: unknown) { if (timer === target) timer = null; },
  };
  const wait = (ms: number) => { now += ms; if (timer && timer.at <= now) { const due = timer; timer = null; due.callback(); } };
  return { client, clock, streams, waits, wait };
}

describe("keepSubscribed", () => {
  test("a clean end reopens the stream without reporting an error", () => {
    const { client, clock, streams, wait } = setup();
    const seen: unknown[] = [], errors: string[] = [];
    keepSubscribed(client, "Watch", {}, (value) => seen.push(value), (error) => errors.push(error.message), clock);
    streams[0]!.item(1);
    streams[0]!.end();
    wait(250);
    assert.equal(streams.length, 2);
    streams[1]!.item(2);
    streams[1]!.end(new RpcError("Thread not found."));
    assert.deepEqual([seen, errors], [[1, 2], ["Thread not found."]]);
  });

  test("a stream that ends at once is retried ever more slowly, until one settles", () => {
    const { client, clock, streams, waits, wait } = setup();
    keepSubscribed(client, "Watch", {}, () => {}, undefined, clock);
    for (let i = 0; i < 9; i++) { streams.at(-1)!.end(); wait(30_000); }
    assert.deepEqual(waits, [250, 500, 1000, 2000, 4000, 8000, 16_000, 30_000, 30_000]);
    wait(10_000);
    streams.at(-1)!.end();
    assert.equal(waits.at(-1), 250);
  });

  test("nothing reopens after cancel or while disconnected", () => {
    const { client, clock, streams, waits, wait } = setup();
    const sub = keepSubscribed(client, "Watch", {}, () => {}, undefined, clock);
    streams[0]!.end();
    sub.cancel();
    wait(1000);
    assert.equal(streams.length, 1);
    client.connected = false;
    keepSubscribed(client, "Watch", {}, () => {}, undefined, clock);
    streams[1]!.end(new RpcError("The connection closed."));
    assert.equal(waits.length, 1);
  });
});
