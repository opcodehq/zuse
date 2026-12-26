import assert from "node:assert/strict";
import { test } from "node:test";
import { M } from "./methods";
import { RpcClient } from "./rpc";
import type { Transport } from "./transport";

/** Answers when the test says so. */
class Line implements Transport {
  onMessage: Transport["onMessage"] = null;
  onClose: Transport["onClose"] = null;
  readonly asked: { id: number; method: string }[] = [];
  async open() {}
  close() {}
  send(text: string) { this.asked.push(JSON.parse(text)); }
  tell(index: number, reply: object) { this.onMessage?.(JSON.stringify({ id: this.asked[index]!.id, ...reply })); }
}
const line = () => { const rpc = new RpcClient(); const wire = new Line(); rpc.attach(wire); return { rpc, wire }; };

test("the page and its chats asking for one list at the same moment send one request", async () => {
  const { rpc, wire } = line();
  const first = rpc.call<{ rows: number[] }>(M.CLOUD_WORKSPACES, { a: 1 });
  const second = rpc.call<{ rows: number[] }>(M.CLOUD_WORKSPACES, { a: 1 });
  const chat = new Promise<unknown>(done => rpc.relay(M.CLOUD_WORKSPACES, { a: 1 }, done));
  void rpc.call(M.CLOUD_WORKSPACES, { a: 2 }).catch(() => {});
  assert.equal(wire.asked.length, 2);
  wire.tell(0, { ok: { rows: [1] } });
  (await first).rows.push(2);
  assert.deepEqual([await second, await chat], [{ rows: [1] }, { ok: { rows: [1] } }]);
  assert.deepEqual(await rpc.call(M.CLOUD_WORKSPACES, { a: 1 }), { rows: [1] });
  assert.equal(wire.asked.length, 2);
});

test("a change, or word of one, has the next reader ask again", async () => {
  const { rpc, wire } = line();
  const read = async () => { const answer = rpc.call(M.CLOUD_WORKSPACES); wire.tell(wire.asked.length - 1, { ok: [] }); await answer; };
  const reads = () => wire.asked.filter(row => row.method === M.CLOUD_WORKSPACES).length;
  rpc.subscribe(M.CLOUD_EVENTS, {}, () => {});
  await read();
  wire.tell(0, { item: {} });
  await read();
  assert.equal(reads(), 2);
  // Read while the change was under way: it may show the state before it.
  const change = rpc.call(M.CLOUD_ARCHIVE);
  const sent = wire.asked.length - 1;
  await read();
  wire.tell(sent, { ok: {} });
  await change;
  await read();
  assert.equal(reads(), 4);
});

test("a failed read is not kept, and one lost with its connection fails", async () => {
  const { rpc, wire } = line();
  const failed = rpc.call(M.CLOUD_WORKSPACES);
  wire.tell(0, { err: "No" });
  await assert.rejects(failed, /No/);
  const lost = rpc.call(M.CLOUD_WORKSPACES);
  assert.equal(wire.asked.length, 2);
  rpc.detach("Gone");
  await assert.rejects(lost, /Gone/);
});
