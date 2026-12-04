import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { mkdtempSync, rmSync, readFileSync, existsSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { build, preview } from "vite";
import { openBrowser } from "./harness.mjs";
const app = fileURLToPath(new URL("..", import.meta.url));
const out = mkdtempSync(join(tmpdir(), "zuse-file-build-"));
const downloads = mkdtempSync(join(tmpdir(), "zuse-file-downloads-"));
const images = process.env.ZUSE_CAPTURE_DIR ?? "/tmp/zuse-file-captures";
mkdirSync(images, { recursive: true });
await build({ root: app, configFile: `${app}/vite.config.ts`, logLevel: "error", build: { outDir: out, rolldownOptions: { input: `${app}/e2e/file-download/fixture.html` } } });
const server = await preview({ root: app, configFile: `${app}/vite.config.ts`, build: { outDir: out }, preview: { host: "127.0.0.1", port: 0 } });
const page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/file-download/fixture.html`, { width: 1400, height: 1000 });
const downloadButton = ".ws-editor-head button[title='Download saved file to this computer']";
try {
  await page.call("Browser.setDownloadBehavior", { behavior: "allow", downloadPath: downloads, eventsEnabled: true });
  await page.waitFor("document.querySelector('canvas')?.getAttribute('aria-label') === 'PDF page 1 of 2' && !document.querySelector('.ws-pdf-toolbar button:last-child').disabled");
  if (process.env.PDF_PREVIEW_DOCUMENT) {
    await page.eval(`window.fileFixture.report(${JSON.stringify(readFileSync(process.env.PDF_PREVIEW_DOCUMENT).toString("base64"))})`);
    await page.waitFor("document.querySelector('canvas')?.width > 0 && !document.querySelector('.ws-pdf-toolbar button:last-child').disabled");
  }
  await page.screenshot(join(images, "pdf-preview.png"));
  await page.click(downloadButton);
  for (let i = 0; i < 100 && !existsSync(join(downloads, "workspace-report.pdf")); i++) await new Promise(r => setTimeout(r, 100));
  const expected = process.env.PDF_PREVIEW_DOCUMENT ? readFileSync(process.env.PDF_PREVIEW_DOCUMENT) : readFileSync(fileURLToPath(new URL("../../../crates/ui/testdata/pdf-preview.pdf", import.meta.url)));
  assert.deepEqual(readFileSync(join(downloads, "workspace-report.pdf")), expected);
  for (const [name, expected] of [["assets.bin", Buffer.from([0,255,1,128,2,3])], ["empty.txt", Buffer.alloc(0)]]) {
    await page.eval(`window.fileFixture.open(${JSON.stringify(name)})`);
    await page.waitFor(`document.querySelector('.ws-editor-name')?.textContent.trim() === ${JSON.stringify(name)} && !!document.querySelector(${JSON.stringify(downloadButton)})`);
    await page.click(downloadButton);
    for (let i = 0; i < 100 && !existsSync(join(downloads, name)); i++) await new Promise(r => setTimeout(r, 100));
    assert.deepEqual(readFileSync(join(downloads, name)), expected);
  }
  await page.eval("window.fileFixture.open('notes.md')");
  await page.waitFor("document.querySelector('.cm-content')?.textContent.includes('Workspace report')");
  await page.eval("window.fileFixture.delay()");
  await page.click(downloadButton);
  await page.waitFor("document.body.textContent.includes('Downloading 0%')");
  await page.screenshot(join(images, "cloud-file-download.png"));
  await page.click(".ws-editor-head button[title='Download saved file to this computer'] + button");
  await page.eval("window.fileFixture.release()");
  await new Promise(r => setTimeout(r, 150));
  assert.equal(existsSync(join(downloads, "notes.md")), false, "cancelled download must not save a file");
  await page.eval("window.fileFixture.fail(true)");
  await page.click(downloadButton);
  await page.waitFor("document.querySelector('[role=alert]')?.textContent.includes('Computer unavailable')");
  await page.eval("window.fileFixture.fail(false)");
  await page.click(downloadButton);
  for (let i = 0; i < 100 && !existsSync(join(downloads, "notes.md")); i++) await new Promise(r => setTimeout(r, 100));
  assert.ok(readFileSync(join(downloads, "notes.md"), "utf8").includes("Workspace report"));
  assert.equal(await page.eval("window.fileFixture.calls.filter(c => c.method === 'ReadWorkspaceFileChunk').every(c => c.chatId === 'chat' && c.targetDeviceId === 'remote-owner')"), true);
  console.log("Cloud file downloads: real Files pane, exact PDF/binary/empty bytes, cancellation, failure/retry and host routing passed.");
} finally {
  await page.close();
  if (server.close) await server.close(); else await new Promise(resolve => server.httpServer.close(resolve));
  rmSync(out, { recursive: true, force: true });
  rmSync(downloads, { recursive: true, force: true });
}
