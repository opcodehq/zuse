import { test } from "node:test";
import assert from "node:assert/strict";
import { M } from "./methods";
import { RpcClient } from "./rpc";
import type { Transport } from "./transport";

class TestTransport implements Transport {
  onMessage: Transport["onMessage"] = null;
  onClose: Transport["onClose"] = null;
  readonly frames: { id: number; method: string; params: Record<string, unknown> }[] = [];

  constructor(private readonly binding?: string) {}

  async open() {}
  close() {}
  send(text: string) {
    const frame = JSON.parse(text);
    this.frames.push(frame);
    const capabilities = this.binding ? [`workspace-runtime-binding:${this.binding}`] : [];
    queueMicrotask(() => this.onMessage?.(JSON.stringify({ id: frame.id, ok: { capabilities } })));
  }
}

test("native host requests use only the workspace binding for the current connection", async () => {
  const rpc = new RpcClient();
  const first = new TestTransport("workspace-a");
  rpc.attach(first);
  await rpc.bindWorkspaceProfile();
  await rpc.call(M.LIST_REPOS);
  assert.deepEqual(first.frames[0]?.params, {});
  assert.deepEqual(first.frames[1]?.params, { _zuseProfile: "workspace-a" });

  const second = new TestTransport("workspace-b");
  rpc.attach(second);
  await rpc.bindWorkspaceProfile();
  await rpc.call(M.LIST_REPOS);
  assert.deepEqual(second.frames[0]?.params, {});
  assert.deepEqual(second.frames[1]?.params, { _zuseProfile: "workspace-b" });

  const direct = new TestTransport();
  rpc.attach(direct);
  await rpc.bindWorkspaceProfile();
  await rpc.call(M.LIST_REPOS);
  assert.deepEqual(direct.frames[1]?.params, {});
});

test("call rejects and cleans up pending entry on explicit timeoutMs", async () => {
  const rpc = new RpcClient();
  const silent: Transport = {
    onMessage: null,
    onClose: null,
    async open() {},
    close() {},
    send() {},
  };
  rpc.attach(silent);
  await assert.rejects(
    rpc.call(M.LIST_REPOS, {}, { timeoutMs: 25 }),
    (error: unknown) => error instanceof Error && /timed out/i.test(error.message),
  );
  // Pending entry was cleaned up so detach sees no in-flight mutations.
  assert.equal(rpc.detach("closed"), 0);
});
