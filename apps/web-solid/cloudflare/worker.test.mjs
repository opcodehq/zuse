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
test("the page around a view names what the view may reach", async () => {
  const ASSETS = { fetch: async url => new Response(new URL(url).pathname, { headers: { "content-type": "text/html" } }) };
  const get = async query => worker.fetch(new Request(`${origin}/mcp-view.html${query}`), { ASSETS });
  const open = await get("?allow=https://cdn.example.com,wss://cdn.example.com,https://*.tiles.example,https://my_maps.example:8443&embedder=credentialless");
  assert.equal(await open.text(), "/mcp-view");
  assert.equal(open.headers.get("content-type"), "text/html");
  assert.equal(open.headers.get("connection-allowlist"), '(response-origin "https://cdn.example.com" "https://*.tiles.example" "https://my_maps.example:8443");webrtc=allow');
  assert.equal(open.headers.get("cross-origin-embedder-policy"), "credentialless");
  const closed = await get("?allow=http://10.0.0.1,x%22&embedder=unsafe-none");
  assert.equal(closed.headers.get("connection-allowlist"), "(response-origin);webrtc=allow");
  assert.equal(closed.headers.get("cross-origin-embedder-policy"), "require-corp");
});
test("a chat link opens its page without asking the cloud service", async t => {
  t.mock.method(globalThis, "fetch", async () => { throw new Error("not the upstream"); });
  let asked;
  const page = new Response("page");
  const env = { ZUSE_CLOUD_BROWSER_UPSTREAM: "https://api.example", ASSETS: { fetch: async request => { asked = request.url; return page; } } };
  assert.equal(await worker.fetch(new Request(`${origin}/j/0e6b1a52-54cf-4a43-b6bd-2f5a0f3c9d11`), env), page);
  assert.equal(asked, `${origin}/share`);
});
