// Photographs the hosted app for an account that is set up: checklist, workspace switcher, palette and settings.
// Run: node e2e/capture-hosted-app.mjs [dark|light]   (ZUSE_PREVIEW_OUT sets the folder)
import { createServer } from "vite";
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const theme = process.argv[2] === "light" ? "light" : "dark";
const out = `${process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/web-hosted-app", import.meta.url).pathname}/${theme}`;
mkdirSync(out, { recursive: true });
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, logLevel: "error", server: { host: "127.0.0.1", port: 0, hmr: false, watch: null } });
await server.listen();
let page, count = 0;
const shot = async name => { await new Promise(r => setTimeout(r, 400)); await page.screenshot(`${out}/${String(++count).padStart(2, "0")}-${name}.png`); };
const says = text => page.waitFor(`document.body.textContent.includes(${JSON.stringify(text)})`);
const key = (selector, name) => page.eval(`(() => { const e = document.querySelector(${JSON.stringify(selector)}); e.focus(); e.dispatchEvent(new KeyboardEvent('keydown', { key: ${JSON.stringify(name)}, bubbles: true, cancelable: true })); })()`);
const DAY = 86_400_000;
try {
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/hosted.html`, { width: 1440, height: 900 });
  await page.waitFor("!!window.hosted", 60_000);
  await page.call("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: theme }] });
  await page.eval(`hosted.account({ signedIn: true, org: 'org_acme', subscribed: true, revision: 3, image: { state: 'ready' }, github: true, agents: ['claude', 'codex'], projects: ['acme/storefront', 'acme/api'],
    workspaces: [{ id: 'org_acme', name: 'Acme', role: 'owner' }, { id: 'org_side', name: 'Side Project', role: 'member' }],
    invitations: [{ id: 'inv', workspaceName: 'Northwind Labs', inviterName: 'Grace Hopper', role: 'member', expiresAt: new Date(${Date.now() + 3 * DAY}).toISOString() }],
    members: [{ id: 'm1', membershipId: 'm1', userId: 'user_ada', displayName: 'Ada Lovelace', email: 'ada@acme.dev', role: 'owner', status: 'active' }, { id: 'm2', membershipId: 'm2', userId: 'u2', displayName: 'Grace Hopper', email: 'grace@acme.dev', role: 'developer', status: 'active' }],
    chats: [
      { workspaceId: 'ws1', initialSessionId: 'c1', title: 'Fix the cart total', projectId: 'p-acme-storefront', branch: 'fix-cart', state: 'ready', desiredState: 'ready', agent: 'codex', createdAt: ${Date.now() - DAY}, updatedAt: ${Date.now() - 6e5} },
      { workspaceId: 'ws3', initialSessionId: 'c3', title: 'Speed up checkout page loads on slow connections', projectId: 'p-acme-storefront', branch: 'fast-checkout', state: 'starting', desiredState: 'ready', agent: 'claude', createdAt: ${Date.now() - 6e4}, updatedAt: ${Date.now() - 6e4} },
      { workspaceId: 'ws2', initialSessionId: 'c2', title: 'Add rate limits', projectId: 'p-acme-api', branch: 'rate-limits', state: 'ready', desiredState: 'ready', agent: 'claude', createdAt: ${Date.now() - 2 * DAY}, updatedAt: ${Date.now() - DAY} }] })`);
  await page.waitFor("!document.querySelector('.ob') && !!document.querySelector('.app')");
  await says("Fix the cart total");
  await shot("home");
  await page.eval("import('/src/features/sidebar/prefs.ts').then(prefs => { prefs.setOrganization('projects'); return true; })");
  await page.waitFor("[...document.querySelectorAll('.sb-head')].some(e => e.textContent.includes('acme/api'))");
  const point = await page.eval("(() => { const r = [...document.querySelectorAll('.sb-head')].find(e => e.textContent.includes('acme/api')).getBoundingClientRect(); return { x: r.x + 60, y: r.y + 14 }; })()");
  await page.call("Input.dispatchMouseEvent", { type: "mouseMoved", ...point });
  await shot("home-project-hover");
  await page.eval("document.querySelector('[aria-label=\"New chat in acme/api\"]').click()");
  await says("What should we build in acme/api?");
  await key(".sw-trigger", "Enter");
  await says("Northwind Labs");
  await shot("workspace-switcher");
  await page.eval("document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))");
  await page.eval("document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', ctrlKey: true, bubbles: true, cancelable: true }))");
  await says("Take the tour");
  await shot("palette");
  await page.eval("document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))");
  for (const section of ["general", "workspace", "billing", "plugins", "slack", "defaults", "devices", "archived", "experimental"]) {
    await page.eval(`hosted.route({ kind: 'settings', section: '${section}' })`);
    await page.waitFor("!!document.querySelector('#settings-panel')?.textContent.trim()");
    await new Promise(r => setTimeout(r, 500));
    await shot(`settings-${section}`);
  }
  for (const route of ["plugins"]) { await page.eval(`hosted.route({ kind: '${route}' })`); await new Promise(r => setTimeout(r, 600)); await shot(route); }
  const errors = [...new Set(page.errors)];
  console.log(`${out}: ${count} pictures`);
  assert.deepEqual(errors, [], "the page reported errors");
} catch (error) {
  await page?.screenshot(`${out}/failure.png`).catch(() => {});
  throw error;
} finally { await page?.close(); await server.close(); }
