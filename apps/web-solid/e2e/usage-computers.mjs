// The Usage page adds up every computer that is online, skips the ones that are not, and narrows to one.
// Run: node e2e/usage-computers.mjs   (ZUSE_PREVIEW_OUT names where the pictures go)
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { createServer } from "vite";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const out = process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/usage-computers", import.meta.url).pathname;
mkdirSync(out, { recursive: true });
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, logLevel: "error", server: { host: "127.0.0.1", port: 0, hmr: false, watch: null } });
await server.listen();
let page;
try {
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/fixture.html`, { width: 1280, height: 1000 });
  await page.waitFor("!!window.parity");
  await page.eval(`(async () => { await import('/src/shell/shell.css'); await import('/src/shell/theme.ts'); document.documentElement.dataset.theme = 'dark'; document.querySelector('#root > span')?.remove(); })()`);
  await page.eval("parity.workspace()");
  await page.waitFor("!!document.querySelector('.app')");
  // This computer, one online, one last seen long ago, and a phone.
  await page.eval(`(async () => {
    const { setState } = await import('/src/core/store.ts');
    const seen = new Date().toISOString();
    setState(draft => {
      draft.devices.remote = { id: 'remote', name: 'Laptop', platform: 'linux', lastSeenAt: seen };
      draft.devices.studio = { id: 'studio', name: 'Studio', platform: 'macos', lastSeenAt: seen };
      draft.devices.attic = { id: 'attic', name: 'Attic', platform: 'linux', lastSeenAt: '2026-01-01T00:00:00Z' };
      draft.devices.phone = { id: 'phone', name: 'Phone', platform: 'ios', lastSeenAt: seen };
    });
    parity.page({ kind: 'usage' });
  })()`);
  const text = "document.querySelector('.us-root').innerText";
  const asked = async () => JSON.parse(await page.eval("JSON.stringify(parity.counters().requests.filter(r => r.method === 'UsageOverview').map(r => r.params.targetDeviceId ?? 'own'))"));
  await page.waitFor(`document.querySelector('.us-status-line')?.innerText.includes('2 computers')`);
  assert.deepEqual([...new Set(await asked())].sort(), ["own", "studio"]);
  assert.match(await page.eval(text), /\$2\.48/, "both computers' cost");
  assert.match(await page.eval(text), /Offline, not counted: Attic/);
  assert.doesNotMatch(await page.eval(text), /Phone/);
  await page.eval("[...document.querySelectorAll('.us-seg [role=tab]')].find(tab => tab.innerText === 'Computers').click()");
  await page.waitFor("[...document.querySelectorAll('.us-table td')].some(cell => cell.innerText === 'Studio')");
  await page.eval("document.querySelector('.us-sessions-toggle').click()");
  await page.waitFor("document.querySelector('#usage-sessions')?.innerText.includes('Studio · Codex')");
  await page.screenshot(`${out}/all.png`);
  await page.eval("document.querySelector('#usage-sessions').scrollIntoView({ block: 'end' })");
  await page.screenshot(`${out}/all-end.png`);

  await page.press("[aria-label='Computer']");
  await page.waitFor("document.querySelectorAll('[role=option]').length === 4");
  await page.screenshot(`${out}/menu.png`);
  const option = await page.eval("(() => { const box = [...document.querySelectorAll('[role=option]')].find(row => row.innerText.trim() === 'Studio').getBoundingClientRect(); return { x: box.x + box.width / 2, y: box.y + box.height / 2 }; })()");
  for (const type of ["mousePressed", "mouseReleased"]) await page.call("Input.dispatchMouseEvent", { type, ...option, button: "left", clickCount: 1 });
  await page.waitFor(`document.querySelector('.us-total')?.innerText === '$1.24'`);
  await page.waitFor("document.querySelector('.us-status-line').innerText.startsWith('Studio')");
  await page.screenshot(`${out}/one.png`);

  // The one offline comes back: with all of them shown again, it is read without a refresh.
  await page.eval("(async () => { const { setComputer } = await import('/src/features/settings/usage/state.ts'); setComputer(null); })()");
  await page.waitFor("document.querySelector('.us-total')?.innerText === '$2.48'");
  await page.eval("(async () => { const { setState } = await import('/src/core/store.ts'); setState(draft => { draft.devices.attic.lastSeenAt = new Date().toISOString(); }); })()");
  await page.waitFor("document.querySelector('.us-total')?.innerText === '$3.72'");
  console.log("usage-computers: ok");
} finally {
  await page?.close();
  await server.close();
}
