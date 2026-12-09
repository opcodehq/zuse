// Sidebar project avatars against a fixture engine: the image comes from the engine as bytes and never
// from another origin, whatever the page is cross-origin isolated against. No GitHub calls.
// Usage: node e2e/avatars.mjs
import assert from "node:assert/strict";
import { createServer } from "vite";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, server: { host: "127.0.0.1", port: 0, hmr: { overlay: false } } });
await server.listen();
const url = `http://127.0.0.1:${server.httpServer.address().port}/e2e/avatars/fixture.html`;
const asked = () => `__avatars.calls.filter((c) => c.method === "ResolveAvatar")`;
const image = `document.querySelector("#github .sb-avatar img")?.src ?? ""`;
let page;
try {
  page = await openBrowser(url, { width: 600, height: 300 });
  await page.waitFor("!!window.__avatars");
  // Reload under observation: a request that fails and removes its element still shows here.
  const requested = [];
  await page.call("Network.enable");
  page.on("Network.requestWillBeSent", (event) => { if (event.type === "Image") requested.push(event.request.url); });
  await page.goto(url);
  await page.waitFor(`${image}.startsWith("blob:")`);

  assert.ok(requested.length > 0, "an avatar is requested");
  assert.deepEqual(requested.filter((u) => !u.startsWith("blob:") && new URL(u).origin !== new URL(url).origin), [], "no image is requested from another origin");
  assert.deepEqual(await page.eval(`${asked()}.map((c) => c.params)`), [{ host: "github.com", login: "opcodehq" }], "the engine is asked once, for the owner");
  assert.equal(await page.eval(`!!document.querySelector("#other .sb-avatar img")`), false, "a host without a provider keeps its monogram");
  assert.equal(await page.eval(`document.querySelector("#other .sb-mono")?.textContent`), "OT");

  // A reconnect shows the avatar again from what the page holds, without asking again.
  await page.eval(`__avatars.connection({ kind: "reconnecting", attempt: 1 })`);
  await page.waitFor(`${image} === ""`);
  await page.eval(`__avatars.connection({ kind: "connected" })`);
  await page.waitFor(`${image}.startsWith("blob:")`);
  assert.equal(await page.eval(`${asked()}.length`), 1, "the image is not fetched again");

  assert.deepEqual(page.errors, [], "no page errors");
  console.log("avatars: ok");
} finally {
  await page?.close();
  await server.close();
}
