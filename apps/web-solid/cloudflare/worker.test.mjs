import assert from "node:assert/strict";
import { test } from "node:test";
import worker from "./worker.js";

const origin = "https://browser.example";
const request = () => new Request(`${origin}/api/session/check`, { method: "POST", headers: { origin, cookie: "session=private" } });
test("missing, insecure and recursive upstreams report cloud unavailability", async () => {
  for (const upstream of [undefined, "http://api.example", origin, "https://api.example/path", "https://user:pass@api.example", "https://api.example?key=x"]) {
    const response = await worker.fetch(request(), { ZUSE_CLOUD_BROWSER_UPSTREAM: upstream });
    assert.equal(response.status, 503);
    assert.equal((await response.json()).controllerUnavailable, true);
  }
});
test("session bootstrap and WebSocket responses preserve browser authority", async t => {
  let captured;
  const response = new Response("ok", { headers: { "set-cookie": "__Host-session=opaque; Secure; HttpOnly; Path=/" } });
  t.mock.method(globalThis, "fetch", async (...args) => { captured = args; return response; });
  const actual = await worker.fetch(request(), { ZUSE_CLOUD_BROWSER_UPSTREAM: "https://api.example" });
  assert.equal(actual, response);
  assert.equal(captured[0].url, "https://api.example/api/session/check");
  assert.equal(captured[0].headers.get("origin"), origin);
  assert.equal(captured[0].headers.get("cookie"), "session=private");
  assert.equal(captured[0].method, "POST");
  assert.equal(captured[1].redirect, "manual");
  const socketResponse = { status: 101, webSocket: {} };
  globalThis.fetch = async (req) => { assert.equal(req.headers.get("upgrade"), "websocket"); return socketResponse; };
  assert.equal(await worker.fetch(new Request(`${origin}/api/rpc`, { headers: { upgrade: "websocket", origin } }), { ZUSE_CLOUD_BROWSER_UPSTREAM: "https://api.example" }), socketResponse);
});
test("a backend without browser support and network failures never send people to local setup", async t => {
  t.mock.method(globalThis, "fetch", async () => new Response(null, { status: 404 }));
  assert.equal((await worker.fetch(request(), { ZUSE_CLOUD_BROWSER_UPSTREAM: "https://api.example" })).status, 503);
  globalThis.fetch = async () => { throw new Error("unreachable"); };
  assert.equal((await worker.fetch(request(), { ZUSE_CLOUD_BROWSER_UPSTREAM: "https://api.example" })).status, 503);
});
