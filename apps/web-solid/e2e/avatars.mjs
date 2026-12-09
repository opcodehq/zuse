// Sidebar and pull request avatars against a fixture engine: the image comes from the engine as bytes and
// never from another origin, whatever the page is cross-origin isolated against. No GitHub calls.
// Usage: node e2e/avatars.mjs
import assert from "node:assert/strict";
import { createServer } from "vite";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, server: { host: "127.0.0.1", port: 0, hmr: { overlay: false } } });
await server.listen();
const url = `http://127.0.0.1:${server.httpServer.address().port}/e2e/avatars/fixture.html`;
const asked = `__avatars.calls.filter((c) => c.method === "ResolveAvatar")`;
// Whole expressions in parentheses: they are spliced into larger ones, and `??` binds loosely.
const source = (box) => `(document.querySelector(${JSON.stringify(`${box} img`)})?.src ?? "")`;
const shown = (box) => `${source(box)}.startsWith("blob:")`;
const gone = (box) => `${source(box)} === ""`;
const boxes = ["#github .sb-avatar", "#pull-request .ws-avatar"];
let page;
try {
  page = await openBrowser(url, { width: 600, height: 300 });
  await page.waitFor("!!window.__avatars");
  // Reload under observation: a request that fails and removes its element still shows here.
  const requested = [];
  await page.call("Network.enable");
  page.on("Network.requestWillBeSent", (event) => { if (event.type === "Image") requested.push(event.request.url); });
  await page.goto(url);
  for (const box of boxes) await page.waitFor(shown(box));

  const origin = new URL(url).origin;
  assert.equal(requested.length, boxes.length, "each avatar requests its image once");
  assert.deepEqual(requested.filter((u) => !u.startsWith("blob:") && new URL(u).origin !== origin), [], "no image is requested from another origin");
  const logins = (await page.eval(`${asked}.map((c) => c.params)`)).sort((a, b) => a.login.localeCompare(b.login));
  assert.deepEqual(logins, [{ host: "github.com", login: "octocat" }, { host: "github.com", login: "opcodehq" }], "the engine is asked once for each account");
  assert.equal(await page.eval(`!!document.querySelector("#other .sb-avatar img")`), false, "a host without a provider keeps its monogram");
  assert.equal(await page.eval(`document.querySelector("#other .sb-mono")?.textContent`), "OT");

  // A reconnect hides the avatars, then shows them again from what the page holds, without asking again.
  await page.eval(`__avatars.connection({ kind: "reconnecting", attempt: 1 })`);
  for (const box of boxes) await page.waitFor(gone(box));
  await page.eval(`__avatars.connection({ kind: "connected" })`);
  for (const box of boxes) await page.waitFor(shown(box));
  assert.equal(await page.eval(`${asked}.length`), boxes.length, "no image is fetched again");

  assert.deepEqual(page.errors, [], "no page errors");
  console.log("avatars: ok");
} finally {
  await page?.close();
  await server.close();
}
