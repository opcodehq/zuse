// Capture every top-level route, settings section and workspace surface in both native appearances.
import assert from "node:assert/strict";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import { metricsCss } from "../scripts/native-assets.mjs";
import { openBrowser } from "./harness.mjs";
const app = fileURLToPath(new URL("..", import.meta.url));
const out = process.env.ZUSE_PARITY_OUT ?? fileURLToPath(new URL("../../../.context/web-desktop-parity/all-pages", import.meta.url));
mkdirSync(out, { recursive: true });
assert.equal(readFileSync(`${app}/src/ui/native-metrics.css`, "utf8"), metricsCss());
const server = await createServer({ root: app, configFile: `${app}/vite.config.ts`, server: { host: "127.0.0.1", port: 0 }, logLevel: "error" });
await server.listen();
let page;
const captures = [];
const sections = ["general", "providers", "defaults", "plugins", "devices", "cloud", "appearance", "notifications", "shortcuts", "archived"];
const routes = [
  ["conversation", "parity.page({kind:'chat'})", ".cmp-card"],
  ["new-thread", "parity.newChatPicker()", ".cmp-card"],
  ["plugins", "parity.page({kind:'plugins'})", ".pc-root"],
  ["pull-requests", "parity.page({kind:'pullRequests'})", ".pr-page"],
  ["new-project", "parity.page({kind:'newProject'})", ".pj-card"],
  ["archive", "parity.page({kind:'archive'})", ".pj-archive"],
  ["usage", "parity.page({kind:'usage'})", ".us-root"],
  ["zapper", "parity.zapper()", ".zp-page"],
  ["zapper-config", "parity.configureZapper()", ".zp-config"],
  ...sections.map(section => [`settings-${section}`, `parity.page({kind:'settings',section:'${section}'})`, `#settings-tab-${section}[aria-selected=true]`]),
  ["plugins-connected", "parity.account(true); parity.page({kind:'plugins'})", ".pc-catalog-grid"],
  ["plugin-detail", "parity.pluginDetail()", ".pc-detail-head"],
  ["cloud-setup", "parity.cloudTab('setup')", ".pc-cloud-tabs"],
  ["cloud-usage", "parity.cloudTab('usage')", ".pc-plan-meter"],
  ["cloud-chats", "parity.cloudTab('chats')", ".pc-launch"],
  ...["agents", "files", "changes", "git", "history", "pullRequest", "browser"].map(panel => [`panel-${panel}`, `parity.panel('${panel}')`, `#ws-surface-${panel}`]),
  ["terminal", "parity.actionTerminal()", ".ws-bottom-terminal"],
  ["command-palette", "parity.overlay('palette')", ".x-palette"],
  ["shortcut-help", "parity.overlay('shortcuts')", ".x-shortcuts"],
  ["import-chat", "parity.overlay('import')", ".x-import"],
  ["welcome", "parity.onboarding()", ".web-onboarding"],
  ...["connecting", "reconnecting", "authRequired", "pairingRequired", "accountRequired"].map(kind => [`connection-${kind}`, `parity.gate('${kind}')`, ".cx-screen"]),
];
async function capture(name, action, selector, theme, width) {
  console.log(`Checking ${name} ${theme} ${width}`);
  await page.eval(`${action}; parity.theme('${theme}')`);
  await page.waitFor(`!!document.querySelector(${JSON.stringify(selector)})`, 12000);
  await page.waitFor("!document.querySelector('.x-error') && !document.getAnimations().some(a => a.playState === 'running' && a.effect.getTiming().iterations !== Infinity)");
  // Fonts and the lazy page have settled before measuring or painting.
  await page.eval("document.fonts.ready.then(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))))");
  await page.waitFor(`!!document.querySelector(${JSON.stringify(selector)})?.getClientRects().length`, 12000);
  const metrics = await page.eval(`(() => {
    const root = document.querySelector(${JSON.stringify(selector)});
    return { text: document.body.innerText, font: getComputedStyle(document.body).fontFamily,
      xs: getComputedStyle(document.documentElement).getPropertyValue('--text-xs').trim(),
      sm: getComputedStyle(document.documentElement).getPropertyValue('--text-sm').trim(),
      missingIcons: [...document.querySelectorAll('[data-icon]')].filter(e => e.hasAttribute('data-icon-missing') || !e.querySelector('svg')).map(e => e.dataset.icon),
      overflow: document.documentElement.scrollWidth > innerWidth,
      visible: !!root?.getClientRects().length };
  })()`);
  assert.equal(metrics.visible, true, `${name} visible`);
  assert.equal(metrics.overflow, false, `${name} viewport overflow`);
  assert.deepEqual(metrics.missingIcons, [], `${name} missing icons`);
  assert.ok(metrics.font.includes("Geist"), `${name} native font`);
  assert.equal(metrics.xs, "12px"); assert.equal(metrics.sm, "13px");
  assert.ok(!metrics.text.includes("Something went wrong"), `${name} crashed`);
  assert.ok(!metrics.text.includes("Fixture has no paid services"), `${name} missing fixture reply`);
  const file = `${name}-${theme}-${width}.png`;
  await page.screenshot(`${out}/${file}`);
  captures.push({ name, theme, width, file });
  console.log(`PASS ${name} ${theme} ${width}`);
}
try {
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/fixture.html`, { width: 1440, height: 900, args: ["--disable-gpu", "--disable-extensions"] });
  await page.waitFor("!!window.parity");
  await page.eval("parity.workspace()");
  for (const theme of ["dark", "light"]) {
    await page.eval("parity.page({kind:'chat'}); parity.account(false)");
    for (const [name, action, selector] of routes) await capture(name, action, selector, theme, 1440);
  }
  await page.call("Emulation.setDeviceMetricsOverride", { width: 720, height: 900, deviceScaleFactor: 1, mobile: false });
  await page.eval("parity.page({kind:'chat'}); parity.account(false)");
  for (const [name, action, selector] of routes) await capture(name, action, selector, "dark", 720);
  await page.call("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  await page.eval("parity.page({kind:'chat'}); parity.zapper(); parity.roster(); parity.configureZapper()");
  await page.waitFor("!!document.querySelector('[aria-label=\"Worker computer\"]')");
  assert.equal(await page.eval("document.querySelectorAll('.zp-form select').length"), 0, "Zapper forms use shared styled selectors");
  await page.press('[aria-label="Worker computer"]');
  await page.waitFor("[...document.querySelectorAll('[role=menuitem]')].some(e => e.textContent.trim() === 'Laptop')");
  await capture("computer-menu", "true", ".menu", "dark", 1440);
  await page.eval("[...document.querySelectorAll('[role=menuitem]')].find(e => e.textContent.trim() === 'Laptop').setAttribute('data-page-choice','')");
  await page.press('[data-page-choice]');
  await page.waitFor("document.querySelector('[aria-label=\"Worker computer\"]').textContent.includes('Laptop')");
  assert.equal(await page.eval("document.querySelector('[aria-label=\"Coordinator computer\"]').disabled"), true);
  console.log("PASS shared computer selector pointer selection and locked coordinator");
  await page.eval("parity.zapper()");
  await page.click('.zp-tabs [aria-label="Threads"]');
  await page.waitFor("document.body.textContent.includes('Worker threads')");
  await page.eval("[...document.querySelectorAll('button')].find(e => e.textContent.trim() === 'Adopt thread').click()");
  await page.waitFor("!!document.querySelector('[aria-label=\"Existing thread\"]')");
  await capture("adopt-thread", "true", '[role="dialog"]', "dark", 1440);
  await page.press('[aria-label="Existing thread"]');
  await page.waitFor("[...document.querySelectorAll('[role=menuitem]')].some(e => e.textContent.trim() === 'Project conversation')");
  await capture("thread-menu", "true", ".menu", "dark", 1440);
  await page.eval("[...document.querySelectorAll('[role=menuitem]')].find(e => e.textContent.trim() === 'Project conversation').setAttribute('data-page-thread','')");
  await page.press('[data-page-thread]');
  await page.waitFor("document.querySelector('[aria-label=\"Existing thread\"]').textContent.includes('Project conversation')");
  console.log("PASS shared adoption selector icons and pointer selection");
  const errors = page.errors.filter(error => !/Failed to load resource/.test(error));
  assert.deepEqual(errors, [], "runtime errors");
  writeFileSync(`${out}/index.html`, `<!doctype html><html><meta charset="utf-8"><title>Web page appearance review</title><style>body{font:14px system-ui;background:#151515;color:#eee;padding:24px}nav{display:flex;gap:16px;flex-wrap:wrap}a{color:#89ca21}main{display:grid;grid-template-columns:repeat(auto-fit,minmax(360px,1fr));gap:24px}figure{margin:0}img{width:100%;border:1px solid #333;border-radius:8px}figcaption{padding:8px 0}</style><h1>Web page appearance review</h1><p>${captures.length} captures: all routes, settings sections and workspace panels.</p><main>${captures.map(c => `<figure><a href="${c.file}"><img loading="lazy" src="${c.file}"></a><figcaption>${c.name} · ${c.theme} · ${c.width}px</figcaption></figure>`).join("")}</main></html>`);
  writeFileSync(`${out}/coverage.json`, JSON.stringify(captures, null, 2));
  console.log(`PASS ${captures.length} page captures: ${out}/index.html`);
} catch (error) {
  console.error("Browser errors:", page?.errors);
  console.error("Screen:", await page?.eval("document.body.innerText"));
  await page?.screenshot(`${out}/failure.png`);
  throw error;
} finally { await page?.close(); await server.close(); }
