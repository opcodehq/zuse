import { test } from "node:test";
import assert from "node:assert/strict";
import { createConfigQueue } from "./config-queue";

const setup = (timeoutMs = 200) => {
  const configs: Record<string, string> = { a: "v0", b: "w0" };
  let selected: string | undefined = "a";
  const calls: string[] = [];
  const queue = createConfigQueue({ snapshot: (id) => configs[id]!, selected: () => selected, timeoutMs, pollMs: 5 });
  return { configs, calls, queue, select: (id?: string) => (selected = id) };
};
const later = (ms: number, fn: () => void) => setTimeout(fn, ms);

test("a write waits for the previous save to reach the chat", async () => {
  const { configs, calls, queue } = setup();
  const first = queue("a", async () => { calls.push("first"); later(30, () => { configs.a = "v1"; }); });
  const second = queue("a", async () => { calls.push(`second sees ${configs.a}`); });
  await Promise.all([first, second]);
  assert.deepEqual(calls, ["first", "second sees v1"]);
});

test("a write does not go out with a config that never arrived", async () => {
  const { calls, queue } = setup();
  await queue("a", async () => { calls.push("first"); });
  await assert.rejects(queue("a", async () => { calls.push("second"); }), /hasn't reached/);
  assert.deepEqual(calls, ["first"]);
});

test("a change queued for one chat is not applied after switching chats", async () => {
  const { configs, calls, queue, select } = setup();
  const first = queue("a", async () => { calls.push("first"); later(20, () => { configs.a = "v1"; }); });
  const second = queue("a", async () => { calls.push("second"); });
  await new Promise((resolve) => setTimeout(resolve, 5));
  select("b");
  await first;
  await assert.rejects(second, /switched chats/);
  assert.deepEqual(calls, ["first"]);
});

test("chats queue independently and a failed write does not block the next", async () => {
  const { calls, queue } = setup();
  await assert.rejects(queue("a", async () => { throw new Error("boom"); }), /boom/);
  await queue("a", async () => { calls.push("after failure"); });
  assert.deepEqual(calls, ["after failure"]);
});
