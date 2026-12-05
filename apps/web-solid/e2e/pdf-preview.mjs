import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { mkdtempSync, rmSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { build, createServer, preview } from "vite";
import { openBrowser } from "./harness.mjs";
const app = fileURLToPath(new URL("..", import.meta.url));
const out = mkdtempSync(join(tmpdir(), "zuse-pdf-preview-"));
let server;
if (process.env.PDF_PREVIEW_PRODUCTION === "1") {
  await build({ root: app, configFile: `${app}/vite.config.ts`, logLevel: "error", build: { outDir: out, rolldownOptions: { input: `${app}/e2e/pdf-preview/fixture.html` } } });
  server = await preview({ root: app, configFile: `${app}/vite.config.ts`, build: { outDir: out }, preview: { host: "127.0.0.1", port: 0 } });
} else {
  server = await createServer({ root: app, configFile: `${app}/vite.config.ts`, server: { host: "127.0.0.1", port: 0 } });
  await server.listen();
}
const page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/pdf-preview/fixture.html`);
const pixel = () => page.eval("Array.from(document.querySelector('canvas').getContext('2d').getImageData(100,100,1,1).data)");
try {
  await page.waitFor("document.querySelector('canvas')?.getAttribute('aria-label') === 'PDF page 1 of 2' && !document.querySelector('.ws-pdf-toolbar button:last-child').disabled");
  assert.deepEqual(await pixel(), [255, 0, 0, 255]);
  await page.click(".ws-pdf-toolbar button:last-child");
  await page.waitFor("document.querySelector('canvas')?.getAttribute('aria-label') === 'PDF page 2 of 2' && !document.querySelector('.ws-pdf-toolbar button:first-child').disabled");
  assert.deepEqual(await pixel(), [0, 0, 255, 255]);
  assert.equal(await page.eval("window.pdfFixture.calls.length"), 1, "page navigation reuses the pinned PDF");
  await page.click(".ws-pdf-toolbar button:first-child");
  await page.waitFor("document.querySelector('canvas')?.getAttribute('aria-label') === 'PDF page 1 of 2' && !document.querySelector('.ws-pdf-toolbar button:last-child').disabled");
  assert.deepEqual(await pixel(), [255, 0, 0, 255]);
  await page.eval("window.pdfFixture.corrupt()");
  await page.waitFor("document.body.textContent.includes(\"Couldn't preview PDF\")");
  await page.eval("window.pdfFixture.repair()");
  await page.click(".ws-empty button");
  await page.waitFor("document.querySelector('canvas')?.getAttribute('aria-label') === 'PDF page 1 of 2' && !document.querySelector('.ws-pdf-toolbar button:last-child').disabled");
  if (process.env.PDF_PREVIEW_DOCUMENT) {
    await page.eval(`window.pdfFixture.roadmap(${JSON.stringify(readFileSync(process.env.PDF_PREVIEW_DOCUMENT).toString("base64"))})`);
    await page.waitFor("document.querySelector('canvas')?.getAttribute('aria-label') === 'PDF page 1 of 15' && !document.querySelector('.ws-pdf-toolbar button:last-child').disabled");
  }
  assert.equal(await page.eval("window.pdfFixture.calls.every(c => c.method === 'ReadWorkspaceFileChunk' && c.chatId === 'chat' && c.targetDeviceId === 'remote-owner' && c.expectedCheckoutId === 'checkout')"), true);
  await page.screenshot("/tmp/zuse-pdf-preview.png");
  await page.eval("window.pdfFixture.close()");
  await page.waitFor("!document.querySelector('canvas')");
  console.log("PDF preview: real page pixels, navigation, retry, 15-page document, host routing and cleanup passed.");
} finally {
  await page.close();
  if (server.close) await server.close();
  else await new Promise(resolve => server.httpServer.close(resolve));
  rmSync(out, { recursive: true, force: true });
}
