// Render the real shell against desktop's metrics and exercise its relocated controls.
import assert from "node:assert/strict";
import { readFileSync, mkdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import { controlIcons } from "../scripts/native-assets.mjs";
import { openBrowser } from "./harness.mjs";
const app = fileURLToPath(new URL("..", import.meta.url));
const repo = fileURLToPath(new URL("../../..", import.meta.url));
const nativeLayout = readFileSync(`${repo}/crates/viewport/src/workspace_style.rs`, "utf8");
const nativeTabs = readFileSync(`${repo}/crates/ui/src/shell/tabs.rs`, "utf8");
const nativeTheme = readFileSync(`${repo}/crates/ui/src/theme.rs`, "utf8");
const metric = (source, pattern) => Number(source.match(pattern)?.[1] ?? assert.fail(`Desktop metric missing: ${pattern}`));
const expected = {
  sidebar: metric(nativeLayout, /SIDEBAR_DEFAULT: f32 = ([\d.]+)/),
  header: metric(nativeTheme, /TITLEBAR_HEIGHT: f32 = ([\d.]+)/),
  tabWidth: metric(nativeTabs, /\.w\(px\(([\d.]+)\)\)/),
  tabHeight: metric(nativeTabs, /\.h\(px\(([\d.]+)\)\)/),
};
const palettes = JSON.parse(readFileSync(`${app}/src/ui/native-palette.json`, "utf8"));
const controls = controlIcons();
const rgb = hex => `rgb(${[1, 3, 5].map(start => parseInt(hex.slice(start, start + 2), 16)).join(", ")})`;
async function checkPaint(page, mode) {
  const palette = palettes[`zuse-${mode}`];
  await page.waitFor(`getComputedStyle(document.querySelector('[aria-label="Permission mode: Approve for me"]')).color === ${JSON.stringify(rgb(palette.accent.primary))}`);
  const paint = await page.eval(`(() => {
    const css = selector => getComputedStyle(document.querySelector(selector));
    const permission = document.querySelector('[aria-label="Permission mode: Approve for me"]');
    return { background: css('.app-pane').backgroundColor, shell: css('.app').backgroundColor, text: css('body').color,
      permissionColor: getComputedStyle(permission).color, permissionWidth: permission.getBoundingClientRect().width, permissionText: permission.textContent.trim(),
      composerBorder: css('.cmp-card').borderTopWidth, gradient: [...document.querySelectorAll('.cmp-model linearGradient stop')].map(stop => stop.getAttribute('stop-color')),
      usagePath: document.querySelector('.sb-foot [data-icon="analytics"] path')?.getAttribute('d'),
      iconStyle: permission.querySelector('[data-icon]')?.getAttribute('data-icon-style') };
  })()`);
  assert.equal(paint.background, rgb(palette.colors.background));
  assert.equal(paint.shell, rgb(palette.colors.shell));
  assert.equal(paint.text, rgb(palette.colors.text));
  assert.equal(paint.permissionColor, rgb(palette.accent.primary));
  assert.equal(paint.permissionWidth, 28);
  assert.equal(paint.permissionText, "");
  assert.equal(paint.composerBorder, "1px");
  const brand = readFileSync(`${repo}/crates/ui/assets/icons/codex-brand.svg`, "utf8");
  assert.deepEqual(paint.gradient, [...brand.matchAll(/stop-color="([^"]+)"/g)].map(match => match[1]));
  assert.equal(paint.iconStyle, controls.style);
  assert.equal(paint.usagePath, controls.icons.analytics.match(/<path[^>]* d="([^"]+)"/)?.[1]);
}
const out = process.env.ZUSE_PARITY_OUT ?? `${repo}/.context/web-desktop-parity/after`;
mkdirSync(out, { recursive: true });
const server = await createServer({ root: app, configFile: `${app}/vite.config.ts`, server: { host: "127.0.0.1", port: 0 }, logLevel: "error" });
await server.listen();
let page;
try {
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/fixture.html`, { width: 1440, height: 900 });
  await page.waitFor("!!window.parity");
  await page.eval("parity.workspace(); parity.theme('dark')");
  await page.waitFor("!!document.querySelector('.ws-topbar [role=tab]') && !!document.querySelector('.cmp-model')");
  const actual = await page.eval(`(() => {
    const size = selector => { const r = document.querySelector(selector).getBoundingClientRect(); return { width: r.width, height: r.height, top: r.top }; };
    return { sidebar: size('.app-sidebar').width, header: size('.ws-topbar').height, tabWidth: size('.ws-topbar .t-tab').width, tabHeight: size('.ws-topbar .t-tab').height,
      sameBand: Math.abs(size('.ws-topbar').top + 19 - (size('.ws-topbar .t-tab').top + 14)) < 1,
      duplicateStrips: document.querySelectorAll('.app-pane .t-tabs').length,
      nav: [...document.querySelectorAll('.sb-nav-row')].map(row => row.textContent.trim()), logo: !!document.querySelector('.sb-title svg'),
      overflow: document.documentElement.scrollWidth > innerWidth };
  })()`);
  for (const key of Object.keys(expected)) assert.equal(actual[key], expected[key], key);
  assert.equal(actual.sameBand, true);
  assert.equal(actual.duplicateStrips, 1);
  assert.equal(actual.logo, true);
  assert.deepEqual(actual.nav, ["New thread", "New project", "Plugins", "Pull requests"]);
  assert.equal(actual.overflow, false);
  await checkPaint(page, "dark");
  await page.screenshot(`${out}/workspace-dark.png`);
  await page.eval("parity.reviewChanges()");
  await page.waitFor("!!document.querySelector('#ws-surface-changes')");
  await page.eval("parity.actionTerminal()");
  await page.waitFor("!!document.querySelector('.ws-bottom-terminal .ws-term-tabs')");
  assert.equal(await page.eval("document.querySelector('.ws-topbar [aria-label=\"Toggle terminal\"]').getAttribute('aria-pressed')"), "true");
  assert.equal(await page.eval("!!document.querySelector('#ws-surface-changes:not([hidden])')"), true);
  assert.equal(await page.eval("document.querySelector('.ws-bottom-terminal').getBoundingClientRect().height"), 280);
  assert.equal(await page.eval("document.querySelectorAll('.ws-terminal').length"), 1);
  await page.screenshot(`${out}/bottom-terminal.png`);
  await page.click('[aria-label="Toggle terminal"]');
  await page.waitFor("!document.querySelector('.ws-bottom-terminal')");
  assert.equal(await page.eval("!!document.querySelector('#ws-surface-changes:not([hidden])')"), true);
  await page.click('[aria-label="Toggle environment summary"]');
  await page.waitFor("!!document.querySelector('[aria-label=\"Switch branch, current web-parity\"]')");
  await page.click('[aria-label="Switch branch, current web-parity"]');
  await page.waitFor("document.querySelectorAll('.ws-branch-row').length === 2");
  assert.equal(await page.eval("parity.counters().requests.some(row => row.method === 'ListBranches' && row.params.targetDeviceId === 'remote')"), true);
  await page.screenshot(`${out}/environment-summary.png`);
  await page.key("Escape", "Escape", 27);
  await page.key("Escape", "Escape", 27);
  await page.waitFor("!document.querySelector('.ws-session-card')");
  await page.eval("[...document.querySelectorAll('.sb-nav-row')].find(row => row.textContent.trim() === 'Pull requests').click()");
  await page.waitFor("document.querySelector('.pr-page')?.textContent.includes('Match the desktop workspace')");
  assert.equal(await page.eval("parity.counters().requests.some(row => row.method === 'ListChangeRequestPage' && row.params.repository === 'opcodehq/zuse' && row.params.targetDeviceId === 'remote')"), true);
  await page.screenshot(`${out}/pull-requests.png`);
  await page.click('[aria-label="Choose repository"]');
  await page.waitFor("!!document.querySelector('#pr-repository')");
  await page.eval("(() => { const input = document.querySelector('#pr-repository'); input.value = 'example/project'; input.dispatchEvent(new Event('input', {bubbles:true})); })()");
  await page.eval("document.querySelector('.pr-repository-picker form').requestSubmit()");
  await page.waitFor("parity.counters().requests.some(row => row.method === 'ListChangeRequestPage' && row.params.repository === 'example/project')");
  await page.eval("parity.workspace(); parity.theme('light')");
  await page.waitFor("!!document.querySelector('.ws-topbar .t-tab')");
  await page.waitFor("!document.querySelector('.sb-nav-row[aria-current=page]') && !!document.querySelector('.app-right #ws-tab-agents') && !document.getAnimations().some(animation => animation.playState === 'running' && animation.effect.getTiming().iterations !== Infinity)");
  await checkPaint(page, "light");
  await page.screenshot(`${out}/workspace-light.png`);
  await page.call("Emulation.setDeviceMetricsOverride", { width: 720, height: 900, deviceScaleFactor: 1, mobile: false });
  await page.waitFor("!!document.querySelector('.app[data-narrow]')");
  assert.equal(await page.eval("document.documentElement.scrollWidth > innerWidth"), false);
  await page.screenshot(`${out}/workspace-narrow.png`);
  console.log("PASS native palette, selected control assets, provider gradient, permission paint, composer border, desktop shell metrics, titlebar tabs, sidebar navigation, branch picker, project pull requests, dark/light and narrow layouts");
  console.log(out);
} catch (error) {
  console.error("Browser errors:", page?.errors);
  console.error("Screen:", await page?.eval("document.body.textContent"));
  console.error("Requests:", await page?.eval("parity.counters().requests"));
  await page?.screenshot(`${out}/failure.png`);
  throw error;
} finally { await page?.close(); await server.close(); }
