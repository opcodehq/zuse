// The Usage page prices a model that has no price, borrows one, removes it, and says when a computer is too old.
// Run: node e2e/usage-prices.mjs   (ZUSE_PREVIEW_OUT names where the pictures go)
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { createServer } from "vite";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const out = process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/usage-prices", import.meta.url).pathname;
mkdirSync(out, { recursive: true });
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, logLevel: "error", server: { host: "127.0.0.1", port: 0, hmr: false, watch: null } });
await server.listen();
let page;
try {
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/fixture.html`, { width: 1280, height: 900 });
  const theme = (name) => page.eval(`document.documentElement.dataset.theme = '${name}'`);
  const has = (selector, text) => `document.querySelector(${JSON.stringify(selector)})?.innerText.includes(${JSON.stringify(text)})`;
  const press = (text) => page.eval(`(() => { const button = [...document.querySelectorAll('.us-prices button')].find(button => button.innerText.includes(${JSON.stringify(text)})); if (!button) throw new Error('missing button: ' + document.querySelector('.us-prices')?.innerText); button.click(); })()`);
  const fill = async (label, text) => {
    await page.eval(`([...document.querySelectorAll('.us-prices label')].find(field => field.innerText.trim() === '${label}')?.querySelector('input') ?? document.querySelector('.us-prices > input')).select()`);
    await page.type(text);
  };
  await page.waitFor("!!window.parity");
  await page.eval(`(async () => { await import('/src/shell/shell.css'); await import('/src/shell/theme.ts'); document.querySelector('#root > span')?.remove(); })()`);
  await theme("dark");
  await page.eval("parity.workspace()");
  await page.waitFor("!!document.querySelector('.app')");
  // Two computers that keep prices; each has used one published and two unpriced models.
  await page.eval(`(async () => {
    const { rpc } = await import('/src/core/connection.ts');
    const { setState } = await import('/src/core/store.ts');
    const prices = { own: {}, studio: {} };
    window.saved = []; window.old = false; window.slow = false;
    const answer = rpc.call;
    rpc.call = async (method, params) => {
      const computer = params?.targetDeviceId ?? 'own';
      if (method === 'UsageSetPrice') {
        saved.push([computer, params.model, params.price]);
        if (slow) return new Promise(() => {});
        if (old && computer === 'studio') throw new Error('unknown method: UsageSetPrice');
        if (params.price) prices[computer][params.model] = params.price; else delete prices[computer][params.model];
        return null;
      }
      const reply = await answer(method, params);
      if (method !== 'UsageOverview') return reply;
      const models = [['gpt-5.5', 1.24], ['acme-coder-2', null], ['acme-coder-2-mini', null]].map(([key, published], index) => {
        const price = prices[computer][key];
        const costUsd = price?.kind === 'rates' ? price.input / 10 : price ? 1.24 : published;
        return { ...reply.byModel[0], key, label: key, inputTokens: 24000 - index * 6000, costUsd, costStatus: costUsd === null ? 'unknown' : 'known' };
      });
      const costUsd = models.reduce((sum, model) => sum + (model.costUsd ?? 0), 0);
      const costStatus = models.some(model => model.costUsd === null) ? 'partial' : 'known';
      return { ...reply, summary: { ...reply.summary, costUsd, costStatus }, byModel: models, customPrices: { ...prices[computer] } };
    };
    setState(draft => { draft.devices.studio = { id: 'studio', name: 'Studio', platform: 'macos', lastSeenAt: new Date().toISOString() }; });
    parity.page({ kind: 'usage' });
  })()`);
  await page.waitFor(has(".us-prices-link", "Set price"));
  await page.waitFor("document.querySelector('.us-total')?.innerText === '$2.48'");
  await page.screenshot(`${out}/web-unpriced.png`);
  await page.press(".us-prices-link");
  await page.waitFor("document.querySelectorAll('.us-prices-models button').length === 2");
  assert.equal(await page.eval("document.querySelector('.us-prices [type=submit]').disabled"), true);
  await page.screenshot(`${out}/web-prices-new.png`);

  await fill("Input", "3");
  await fill("Output", "$15");
  await fill("Cached input", "0,3");
  await press("Save");
  await page.waitFor(has(".us-prices", "Saved."));
  await page.waitFor("document.querySelector('.us-total')?.innerText === '$3.08'");
  const price = { kind: "rates", input: 3, output: 15, cached: 0.3 };
  assert.deepEqual(await page.eval("saved"), [["own", "acme-coder-2", price], ["studio", "acme-coder-2", price]]);
  await page.screenshot(`${out}/web-prices-saved.png`);

  await press("acme-coder-2-mini");
  await press("Same as another model");
  await press("gpt-5.5");
  await theme("light");
  await page.screenshot(`${out}/web-prices-same-light.png`);
  await press("Save");
  await page.waitFor("document.querySelector('.us-total')?.innerText === '$5.56'");
  await page.waitFor(has(".us-metric-hint", "Estimated from local usage"));

  await page.eval("old = true");
  await press("Remove price");
  await page.waitFor(has(".us-prices [role=alert]", "Update Zuse on Studio to set prices there."));
  await page.screenshot(`${out}/web-prices-failed-light.png`);
  await page.eval("old = false");
  await press("Remove price");
  await page.waitFor(has(".us-prices", "Saved."));

  await theme("dark");
  await page.eval("slow = true");
  await press("$3 in");
  await press("Remove price");
  await page.waitFor(has(".us-prices [type=submit]", "Saving"));
  await page.screenshot(`${out}/web-prices-saving.png`);

  await page.key("Escape", "Escape", 27);
  await page.waitFor("!document.querySelector('.us-prices')");
  await page.waitFor("document.activeElement.className === 'us-prices-link'", 3000);
  await page.eval("[...document.querySelectorAll('.us-seg [role=tab]')].find(tab => tab.innerText === 'Models').click()");
  await page.waitFor(has(".us-table", "acme-coder-2 · your price"));
  await page.eval("document.querySelector('#usage-breakdown').scrollIntoView({ block: 'center' })");
  await page.screenshot(`${out}/web-prices-marked.png`);
  console.log("usage-prices: ok");
} finally {
  await page?.close();
  await server.close();
}
