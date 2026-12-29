// Wrapped in the browser: its card in season, every computer asked, and the story turned by key, click and swipe.
// Run: node e2e/wrapped.mjs   (ZUSE_PREVIEW_OUT names where the pictures go, ZUSE_WRAPPED_STORY a story with real pictures)
import assert from "node:assert/strict";
import { mkdirSync, readFileSync } from "node:fs";
import { createServer } from "vite";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const out = process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/wrapped", import.meta.url).pathname;
mkdirSync(out, { recursive: true });
const PIXEL = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
const story = JSON.parse(readFileSync(process.env.ZUSE_WRAPPED_STORY ?? new URL("./fixtures/wrapped.json", import.meta.url), "utf8"));
for (const card of story.cards) card.picture ??= PIXEL;

const server = await createServer({ root, configFile: `${root}/vite.config.ts`, logLevel: "error", server: { host: "127.0.0.1", port: 0, hmr: false, watch: null } });
await server.listen();
const url = `http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/fixture.html`;
let page;
try {
  page = await openBrowser("about:blank", { width: 1280, height: 860 });
  // The card has a season; the test does not.
  await page.call("Page.addScriptToEvaluateOnNewDocument", { source: "{ const skip = new Date(2026, 11, 28, 10).getTime() - Date.now(); const Real = Date; window.Date = class extends Real { constructor(...args) { if (args.length) super(...args); else super(Real.now() + skip); } static now() { return Real.now() + skip; } }; }" });
  await page.goto(url);
  await page.waitFor("!!window.parity", 60_000);
  await page.eval(`(async () => { await import('/src/shell/shell.css'); await import('/src/shell/theme.ts'); document.querySelector('#root > span')?.remove(); parity.theme('dark'); })()`);
  await page.eval("parity.workspace()");
  await page.eval(`(async () => {
    const { rpc } = await import('/src/core/connection.ts');
    const { setState } = await import('/src/core/store.ts');
    const seen = new Date().toISOString();
    setState(draft => {
      draft.devices.studio = { id: 'studio', name: 'Studio', platform: 'macos', lastSeenAt: seen };
      draft.devices.attic = { id: 'attic', name: 'Attic', platform: 'linux', lastSeenAt: '2026-01-01T00:00:00Z' };
    });
    const story = ${JSON.stringify(story)};
    const call = rpc.call;
    window.wrapped = { asked: [], told: [], fail: false, story };
    rpc.call = async (method, params) => {
      if (method === 'WrappedYear') {
        wrapped.asked.push(params);
        if (wrapped.fail) throw new Error('The engine stopped.');
        return { from: params.targetDeviceId ?? 'own' };
      }
      if (method === 'WrappedStory') { wrapped.told.push(params); if (wrapped.hold) return new Promise(() => {}); return wrapped.story; }
      return call(method, params);
    };
  })()`);
  const read = expression => page.eval(expression);
  /** The card in the middle: every other one is hidden from people who listen. */
  const card = () => read("document.querySelector('.wr-deck img:not([aria-hidden])')?.alt ?? ''");
  const key = async name => { for (const type of ["keyDown", "keyUp"]) await page.call("Input.dispatchKeyEvent", { type, key: name, code: name }); };
  const mouse = async (type, x, y) => page.call("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
  const shoot = async name => { await new Promise(resolve => setTimeout(resolve, 1100)); await page.screenshot(`${out}/${name}.png`); };

  await page.waitFor("!!document.querySelector('.wr-entry')");
  await shoot("web-sidebar");
  await read("document.querySelector('.wr-entry-open').click()");
  await page.waitFor("!!document.querySelector('.wr-deck')");
  assert.match(await card(), /2026/);
  assert.deepEqual(await read("wrapped.asked.map(params => params.targetDeviceId ?? 'own')"), ["own", "studio"]);
  assert.deepEqual(await read("[wrapped.told[0].years.length, wrapped.told[0].missing]"), [2, ["Attic"]]);
  const print = text => page.waitFor(`document.querySelector('.wr-print').innerText.startsWith(${JSON.stringify(text)})`);
  await print("Attic could not be counted");
  await shoot("web-year-dark");
  await key("ArrowRight");
  assert.match(await card(), /849 turns/);
  await shoot("web-turns-dark");
  await read("parity.theme('light')");
  await shoot("web-turns-light");
  await read("parity.theme('dark')");
  await mouse("mousePressed", 900, 300);
  await mouse("mouseReleased", 900, 300);
  assert.match(await card(), /1\.8B tokens/);
  await mouse("mousePressed", 700, 300);
  await mouse("mouseReleased", 560, 304);
  assert.match(await card(), /Model of the year/, "a swipe to the left goes on");
  await mouse("mousePressed", 100, 300);
  await mouse("mouseReleased", 100, 300);
  assert.match(await card(), /1\.8B tokens/, "a click on the left goes back");
  await key("ArrowRight");
  await shoot("web-models-dark");

  // Each card can be posted, copied and saved.
  await read(`(() => {
    wrapped.did = [];
    navigator.clipboard.write = async ([item]) => { if (wrapped.noClipboard) throw new Error('no'); wrapped.did.push(item.types[0]); };
    window.open = url => { wrapped.did.push(url); return null; };
    HTMLAnchorElement.prototype.click = function () { wrapped.did.push(this.download); };
    window.press = label => [...document.querySelectorAll('.wr-actions button')].find(button => button.innerText === label).click();
  })()`);
  await read("press('Post on X')");
  await print("Image copied. Paste it");
  assert.deepEqual(await read("wrapped.did"), ["image/png", `https://x.com/intent/post?text=${encodeURIComponent(story.post)}`]);
  await shoot("web-posted");
  await read("wrapped.did = []; press('Save image')");
  assert.deepEqual(await read("wrapped.did"), ["zuse-wrapped-2026-models.png"]);
  await read("wrapped.noClipboard = true; press('Copy image')");
  await print("The image could not be copied");
  await key("End");
  await print("Counted on your own computers");
  await read("document.querySelector('.wr-print button').click()");
  await print("Counted from February 9");
  await shoot("web-summary-dark");
  await read("parity.theme('light')");
  await shoot("web-summary-light");
  await read("parity.theme('dark')");

  // A narrow window: the card and its buttons stay inside.
  await page.call("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 1, mobile: false });
  await new Promise(resolve => setTimeout(resolve, 700));
  const inside = selector => read(`(() => { const box = document.querySelector('${selector}').getBoundingClientRect(); return box.left >= 0 && box.right <= innerWidth && box.top >= 0 && box.bottom <= innerHeight; })()`);
  for (const part of [".wr-deck", ".wr-actions", ".wr-print"]) assert.ok(await inside(part), `${part} fits`);
  await key("Home");
  await shoot("web-year-narrow");
  await page.call("Emulation.setDeviceMetricsOverride", { width: 1280, height: 860, deviceScaleFactor: 1, mobile: false });
  await key("Escape");
  await page.waitFor("!document.querySelector('.wr')");

  const open = () => read("(async () => { (await import('/src/features/wrapped/state.ts')).openWrapped(); })()");
  await read("wrapped.hold = true");
  await open();
  await page.waitFor("document.querySelector('.wr-message h2')?.innerText === 'Adding up your year…'");
  await shoot("web-loading");
  await key("Escape");
  await read("wrapped.hold = false; wrapped.fail = true");
  await open();
  await page.waitFor("document.querySelector('.wr-message h2')?.innerText === 'Your year could not be counted'");
  await shoot("web-error");
  await read("wrapped.fail = false; wrapped.story = { ...wrapped.story, cards: [] }; document.querySelector('.wr-message button').click()");
  await page.waitFor("document.querySelector('.wr-message h2')?.innerText === 'Not enough to tell yet'");
  assert.match(await read("document.querySelector('.wr-print').innerText"), /Attic could not be counted/);
  await shoot("web-empty");
  await key("Escape");

  await read("document.querySelector('.wr-entry-hide').click()");
  await page.waitFor("!document.querySelector('.wr-entry')");
  assert.equal(await read("localStorage.getItem('zuse.web.wrappedHidden.v1')"), "2026");
  console.log("wrapped: ok");
} catch (error) {
  if (page?.errors.length) error.message += `\nThe page said:\n${page.errors.join("\n")}`;
  throw error;
} finally {
  await page?.close();
  await server.close();
}
