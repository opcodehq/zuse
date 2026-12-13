import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { build, preview } from "vite";
import { openBrowser } from "./harness.mjs";

const root = fileURLToPath(new URL("..", import.meta.url));
const outDir = mkdtempSync(join(tmpdir(), "zuse-zapper-overview-"));
const config = { root, logLevel: "error", build: { outDir } };
const needs = '[data-section="Needs you"]';
const threads = '[data-section="Threads"]';
const count = (section, value) =>
  `document.querySelector(${JSON.stringify(`${section} .zp-ov-count`)})?.textContent === "${value}"`;
const hasText = (selector, value) =>
  `document.querySelector(${JSON.stringify(selector)})?.textContent.includes(${JSON.stringify(value)})`;

let server, page;
try {
  await build({
    ...config,
    build: { ...config.build, rolldownOptions: { input: join(root, "e2e/web-parity/fixture.html") } },
  });
  server = await preview({ ...config, preview: { host: "127.0.0.1", port: 0 } });
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/fixture.html`);
  await page.waitFor("!!window.parity");
  await page.eval(`(() => {
    parity.account(true);
    parity.zapper(true);
    parity.session("worker", "working");
  })()`);
  const overviewTab = '.zp-tabs [aria-label="Overview"]';
  await page.waitFor(`!!document.querySelector(${JSON.stringify(overviewTab)})`);
  await page.click(overviewTab);
  await page.waitFor(hasText('[data-section="Open issues"] .zp-issue-meta', "Owner: Web captain"));
  await page.waitFor(hasText(`${needs} .zp-ov-needs`, "Owner: Unassigned"));
  await page.waitFor(`${count(needs, 1)} && ${hasText(`${threads} .zp-ov-thread`, "Working")}`);

  await page.eval('parity.session("worker", "awaitingInput")');
  await page.waitFor(`${count(needs, 2)} && ${hasText(`${needs} .zp-ov-thread`, "Waiting for input")}`);
  await page.waitFor(`!document.querySelector(${JSON.stringify(threads)})`);
  if (process.env.ZUSE_ZAPPER_SCREENSHOT) await page.screenshot(process.env.ZUSE_ZAPPER_SCREENSHOT);

  await page.click(`${needs} .zp-ov-thread`);
  await page.waitFor(hasText(".zp-context .zp-role", "Thread"));
  await page.click(`${needs} .zp-ov-needs`);
  await page.waitFor(hasText(".zp-issue-page-title", "Review the new workspace layout"));
  await page.click(overviewTab);

  await page.eval('parity.session("worker", "working")');
  await page.waitFor(`${count(needs, 1)} && ${hasText(`${threads} .zp-ov-thread`, "Working")}`);
  await page.click(`${threads} .zp-ov-action`);
  await page.waitFor(hasText(".zp-inspector-body .zp-section-heading", "Worker threads"));
  console.log("Zapper Overview ownership, attention updates, and navigation passed.");
} catch (error) {
  console.error(await page?.eval("document.body.innerText.slice(0, 1800)"));
  throw error;
} finally {
  await page?.close();
  await server?.close();
  rmSync(outDir, { recursive: true, force: true });
}
