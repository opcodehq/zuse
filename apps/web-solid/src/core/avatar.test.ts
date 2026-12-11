import { afterEach, beforeEach, describe, test } from "node:test";
import assert from "node:assert/strict";
import { rpc } from "./connection";
import { MAX_IDLE_AVATARS, acquireAvatar, clearAvatars, releaseAvatar } from "./avatar";

// One pixel; the engine sends base64 of the file bytes.
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

const realCall = rpc.call;
const realTimeout = globalThis.setTimeout;
const realCreate = URL.createObjectURL;
const realRevoke = URL.revokeObjectURL;
let asked: string[] = [];
let missing = new Set<string>();
let timers: (() => void)[] = [];
let revoked: string[] = [];
let made = 0;

beforeEach(() => {
  clearAvatars();
  asked = [];
  missing = new Set();
  timers = [];
  revoked = [];
  made = 0;
  Object.assign(rpc, {
    call: async (_method: string, params: { login: string }) => {
      asked.push(params.login);
      return missing.has(params.login) ? null : { mimeType: "image/png", data: PNG };
    },
  });
  globalThis.setTimeout = ((fn: () => void) => (timers.push(fn), 0)) as unknown as typeof setTimeout;
  URL.createObjectURL = () => `blob:test/${++made}`;
  URL.revokeObjectURL = (url: string) => void revoked.push(url);
});

afterEach(() => {
  Object.assign(rpc, { call: realCall });
  globalThis.setTimeout = realTimeout;
  URL.createObjectURL = realCreate;
  URL.revokeObjectURL = realRevoke;
});

const account = (login: string) => ({ host: "github.com", login });
const show = async (login: string) => {
  const entry = acquireAvatar(account(login));
  return { entry, url: await entry.image };
};

describe("avatar cache", () => {
  test("one request serves every place that shows the account, whatever its case", async () => {
    const a = await show("Octocat");
    const b = await show("octocat");
    assert.equal(asked.length, 1);
    assert.equal(a.url, b.url);
    releaseAvatar(a.entry);
    releaseAvatar(b.entry);
  });

  test("an account without an image is asked about again once the wait is over", async () => {
    missing.add("ghost");
    const first = await show("ghost");
    assert.equal(first.url, null);
    releaseAvatar(first.entry);
    assert.equal((await show("ghost")).url, null);
    assert.equal(asked.length, 1, "inside the wait the answer is reused");
    assert.equal(timers.length, 1);
    timers[0]?.();
    missing.delete("ghost");
    const again = await show("ghost");
    assert.equal(asked.length, 2);
    assert.match(again.url ?? "", /^blob:/);
    releaseAvatar(again.entry);
  });

  test("a failed request is not kept", async () => {
    Object.assign(rpc, { call: async () => { throw new Error("offline"); } });
    assert.equal((await show("flaky")).url, null);
    Object.assign(rpc, { call: async (_m: string, p: { login: string }) => (asked.push(p.login), { mimeType: "image/png", data: PNG }) });
    const retry = await show("flaky");
    assert.match(retry.url ?? "", /^blob:/);
    releaseAvatar(retry.entry);
  });

  test("images nobody shows are released oldest first, and shown ones stay", async () => {
    const kept = await show("kept");
    const keptUrl = kept.url;
    for (let i = 0; i < MAX_IDLE_AVATARS + 3; i++) releaseAvatar((await show(`idle${i}`)).entry);
    assert.equal(revoked.length, 3);
    assert.ok(!revoked.includes(keptUrl!), "an image still on screen is never revoked");
    const before = asked.length;
    releaseAvatar((await show("idle0")).entry);
    assert.equal(asked.length, before + 1, "a released account is looked up again");
    releaseAvatar(kept.entry);
  });
});
