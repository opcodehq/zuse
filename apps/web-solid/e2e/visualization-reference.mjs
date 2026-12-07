// Real host file read through the production browser loader, with a disposable
// engine/profile and no live agent. ZUSE_SERVER can select an installed CLI.
import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "vite";
import { openBrowser, startEngine } from "./harness.mjs";

const app = fileURLToPath(new URL("..", import.meta.url));
const output = mkdtempSync(join(tmpdir(), "zuse-visualization-host-"));
let engine, page;
try {
  await build({ root: app, configFile: `${app}/vite.config.ts`, logLevel: "error", build: { outDir: output, rolldownOptions: { input: `${app}/e2e/html-preview/fixture.html` } } });
  engine = await startEngine({ assets: output });
  const info = await engine.rpc("EngineInfo");
  await engine.rpc("Mutate", { op: "createChat", chatId: "fixture", deviceId: info.deviceId, cwd: engine.root, config: { harness: "codex", sandbox: "workspace-write" } });
  // Outside the chat cwd, as in the original bug. The supplied file is read-only.
  const path = process.env.VISUALIZATION_HTML ?? join(output, "diagram.html");
  if (!process.env.VISUALIZATION_HTML) writeFileSync(path, '<h2>Real host visualization</h2><button id="counter" onclick="this.textContent=String(Number(this.textContent)+1)">0</button>');
  page = await openBrowser(`${engine.origin}/e2e/html-preview/fixture.html${new URL(engine.url).hash}`, { args: ["--disable-site-isolation-trials"] });
  const contexts = new Map();
  page.on("Runtime.executionContextCreated", ({ context }) => { if (context.auxData?.isDefault) contexts.set(context.auxData.frameId, context.id); });
  const inside = async expression => {
    const tree = await page.call("Page.getFrameTree");
    const contextId = contexts.get(tree.result.frameTree.childFrames?.[0]?.frame.id);
    if (!contextId) return undefined;
    const result = await page.call("Runtime.evaluate", { expression, contextId, returnByValue: true, awaitPromise: true });
    if (result.result?.exceptionDetails) throw new Error(result.result.exceptionDetails.exception?.description);
    return result.result?.result?.value;
  };
  await page.waitFor("!!window.previewFixture");
  await page.eval(`window.previewFixture.useEngine(${JSON.stringify(info.deviceId)})`);
  await page.eval(`window.previewFixture.reference(${JSON.stringify(path)}, true, true)`);
  await page.waitFor("!!document.querySelector('[data-visualization] iframe')");
  for (let i = 0; i < 50 && !await inside("document.readyState === 'complete'"); i++) await new Promise(resolve => setTimeout(resolve, 100));
  await inside("document.fonts.ready");
  if (process.env.VISUALIZATION_HTML) {
    assert.equal(await inside("document.querySelectorAll('.edges path').length"), 4);
    await inside("document.querySelector('select').value='blocked';document.querySelector('select').dispatchEvent(new Event('change'))");
    assert.match(await inside("document.querySelector('#direction-result').textContent"), /refused/);
    assert.equal(await inside("document.querySelectorAll('.edges path').length"), 5);
  } else {
    assert.equal(await inside("document.querySelector('h2').textContent"), "Real host visualization");
    await inside("document.querySelector('#counter').click()");
    assert.equal(await inside("document.querySelector('#counter').textContent"), "1");
  }
  for (let i = 0; i < 50; i++) {
    const content = await inside("Math.ceil(document.body.getBoundingClientRect().height)");
    const frame = await page.eval("document.querySelector('iframe').clientHeight");
    if (Math.abs(content - frame) <= 1) break;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.equal(await inside("document.documentElement.scrollHeight <= innerHeight + 1"), true, "the diagram fits without nested vertical scrolling");
  await page.screenshot("/tmp/zuse-visualization-real-host.png");
  await page.eval("window.previewFixture.theme('light')");
  for (let i = 0; i < 50 && await inside("getComputedStyle(document.documentElement).colorScheme") !== "light"; i++) await new Promise(resolve => setTimeout(resolve, 50));
  assert.equal(await inside("getComputedStyle(document.documentElement).colorScheme"), "light");
  await page.screenshot("/tmp/zuse-visualization-real-host-light.png");
  await page.eval("window.previewFixture.theme('dark')");
  await page.call("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 1, mobile: true });
  for (let i = 0; i < 50; i++) {
    const content = await inside("Math.ceil(document.body.getBoundingClientRect().height)");
    const frame = await page.eval("document.querySelector('iframe').clientHeight");
    if (Math.abs(content - frame) <= 1) break;
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  assert.equal(await inside("document.documentElement.scrollWidth <= innerWidth"), true);
  assert.equal(await inside("document.documentElement.scrollHeight <= innerHeight + 1"), true);
  await page.screenshot("/tmp/zuse-visualization-real-host-mobile.png");
  await page.call("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  assert.equal(await page.eval("window.previewFixture.reads.length"), 0, "file read mocks must not be used");
  await page.eval(`window.previewFixture.reference(${JSON.stringify(join(engine.root, "missing.html"))})`);
  await page.waitFor("document.querySelector('.md').textContent.includes(\"Couldn't load this visualization\")");
  writeFileSync(join(engine.root, "missing.html"), '<h2 id="recovered">Retry recovered</h2>');
  await page.click(".md button");
  await page.waitFor("!!document.querySelector('[data-visualization] iframe')");
  for (let i = 0; i < 50 && !await inside("!!document.querySelector('#recovered')"); i++) await new Promise(resolve => setTimeout(resolve, 100));
  assert.equal(await inside("document.querySelector('#recovered').textContent"), "Retry recovered");
  assert.deepEqual(page.errors, []);
  console.log("Real engine visualization passed: authenticated host read, interactive script, missing-file error and retry; zero mocked file responses.");
} finally {
  await page?.close();
  await engine?.close();
  rmSync(output, { recursive: true, force: true });
}
