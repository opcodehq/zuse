import assert from "node:assert/strict";
import { build, preview } from "vite";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { openBrowser } from "./harness.mjs";
const root = new URL("..", import.meta.url).pathname;
const outDir = mkdtempSync(join(tmpdir(), "zuse-model-picker-"));
await build({ root, configFile: `${root}/vite.config.ts`, logLevel: "error", build: { outDir, rolldownOptions: { input: `${root}/e2e/web-parity/fixture.html` } } });
const server = await preview({ root, configFile: `${root}/vite.config.ts`, build: { outDir }, preview: { host: "127.0.0.1", port: 0 } });
let page;
try {
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/fixture.html`, { width: 390, height: 700 });
  await page.call("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.waitFor("!!window.parity");
  await page.eval("parity.workspace(); parity.newChatPicker()");
  await page.waitFor("!!document.querySelector('.cmp-model')");
  for (const height of [700, 400]) {
    await page.call("Emulation.setDeviceMetricsOverride", { width: 390, height, deviceScaleFactor: 1, mobile: false });
    await page.click(".cmp-model");
    await page.waitFor("document.querySelectorAll('.cmp-model-row').length === 4 && !!document.querySelector('.cmp-model-detail')");
    await page.waitFor("document.activeElement?.classList.contains('cmp-models-frame')");
    await page.waitFor("(() => { const r=document.querySelector('.cmp-models-frame').getBoundingClientRect(); return r.top >= 0 && r.bottom <= innerHeight; })()");
    await page.click('.cmp-rail-tab');
    assert.equal(await page.eval("document.activeElement?.tagName === 'INPUT'"), false, "provider selection keeps the keyboard closed");
    await page.press('.cmp-models-field input');
    assert.equal(await page.eval("document.activeElement?.tagName"), "INPUT", "search accepts focus after a tap");
    await page.eval("document.querySelector('.cmp-models-frame').scrollTop = 10000");
    await page.waitFor("(() => { const frame=document.querySelector('.cmp-models-frame').getBoundingClientRect(); const detail=document.querySelector('.cmp-model-detail').getBoundingClientRect(); return detail.bottom <= frame.bottom + 1; })()");
    await page.eval("document.querySelector('.cmp-models-frame').scrollTop = 0");
    await page.press('.cmp-model-row');
    await page.waitFor("!document.querySelector('.cmp-models-frame')");
  }
  await page.call("Emulation.setTouchEmulationEnabled", { enabled: false });
  await page.call("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  await page.eval("(() => { const original = window.matchMedia.bind(window); window.matchMedia = query => query === '(hover: none), (pointer: coarse)' ? { matches: false } : original(query); })()");
  await page.click(".cmp-model");
  await page.waitFor("document.activeElement?.matches('.cmp-models-field input')");
  console.log("PASS mobile picker bounds, provider focus, search focus, detail scroll and first model selection");
} finally { await page?.close(); await new Promise(resolve => server.httpServer.close(resolve)); rmSync(outDir, { recursive: true, force: true }); }
