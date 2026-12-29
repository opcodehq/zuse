// Automatic sidebar usage refresh: a hidden tab sends no forced ListAgentAccounts call, and one follows when it shows.
// Other screens send unforced calls, so only forced calls are counted.
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let page;

try {
  // Blank first: an app that starts before the tab says it is hidden makes its own call.
  page = await openBrowser("about:blank", { width: 1280, height: 700 });
  let calls = [];
  await page.call("Network.enable");
  page.on("Network.webSocketFrameSent", ({ response }) => {
    if (typeof response?.payloadData !== "string") return;
    try {
      const frame = JSON.parse(response.payloadData);
      if (frame.method === "ListAgentAccounts" && frame.params?.forceUsage === true) calls.push(frame.params);
    } catch {}
  });
  const connected = `window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced`;
  // The page reads the tab's visibility from window.__hidden, so the test can hide and show it.
  await page.call("Page.addScriptToEvaluateOnNewDocument", {
    source: `window.__hidden = true;
      Object.defineProperty(Document.prototype, "visibilityState", { configurable: true, get() { return window.__hidden ? "hidden" : "visible"; } });`,
  });

  // A hidden tab: the startup load makes no call.
  await page.goto(engine.url);
  await page.waitFor(connected);
  await sleep(2000);
  assert.equal(calls.length, 0, "a hidden tab makes no call at startup");

  // The tab shows: one forced call follows.
  await page.eval(`window.__hidden = false; document.dispatchEvent(new Event("visibilitychange")); true`);
  for (const end = Date.now() + 10000; calls.length === 0 && Date.now() < end; await sleep(100));
  await sleep(500);
  assert.equal(calls.length, 1, "showing the tab makes one call");
  assert.equal(calls[0].forceUsage, true, "the call is forced");
  assert.equal(calls[0].manual, false, "nobody clicked");

  // A visible tab: the startup load makes a forced call.
  calls = [];
  await page.call("Page.addScriptToEvaluateOnNewDocument", { source: `window.__hidden = false;` });
  await page.call("Page.reload");
  await page.waitFor(connected);
  for (const end = Date.now() + 10000; calls.length === 0 && Date.now() < end; await sleep(100));
  assert.ok(calls.length >= 1, "a visible tab loads usage at startup");
  assert.equal(calls[0].forceUsage, true);
  assert.equal(calls[0].manual, false);
  console.log("usage-refresh: ok");
} finally {
  await page?.close();
  await engine.close();
}
