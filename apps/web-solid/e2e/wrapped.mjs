// Wrapped in the browser: its card in season, every computer asked, and the story turned by key, click and swipe.
// Run: node e2e/wrapped.mjs   (ZUSE_PREVIEW_OUT names where the pictures go, ZUSE_WRAPPED_PICTURE a PNG to share)
import assert from "node:assert/strict";
import { mkdirSync, readFileSync } from "node:fs";
import { createServer } from "vite";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const out = process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/wrapped", import.meta.url).pathname;
mkdirSync(out, { recursive: true });
const story = JSON.parse(readFileSync(new URL("./fixtures/wrapped.json", import.meta.url), "utf8"));
const PIXEL = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
story.picture = process.env.ZUSE_WRAPPED_PICTURE ? readFileSync(process.env.ZUSE_WRAPPED_PICTURE).toString("base64") : PIXEL;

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
      if (method === 'WrappedStory') { wrapped.told.push(params); return wrapped.story; }
      return call(method, params);
    };
  })()`);
  const read = expression => page.eval(expression);
  const figure = () => read("document.querySelector('.wr-figure')?.innerText ?? ''");
  const key = async name => { for (const type of ["keyDown", "keyUp"]) await page.call("Input.dispatchKeyEvent", { type, key: name, code: name }); };
  const mouse = async (type, x, y) => page.call("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
  const shoot = async name => { await new Promise(resolve => setTimeout(resolve, 1100)); await page.screenshot(`${out}/${name}.png`); };

  await page.waitFor("!!document.querySelector('.wr-entry')");
  await shoot("web-sidebar");
  await read("document.querySelector('.wr-entry-open').click()");
  await page.waitFor("document.querySelector('.wr-figure')?.innerText === '2026'");
  assert.deepEqual(await read("wrapped.asked.map(params => params.targetDeviceId ?? 'own')"), ["own", "studio"]);
  assert.deepEqual(await read("[wrapped.told[0].years.length, wrapped.told[0].missing]"), [2, ["Attic"]]);
  await shoot("web-opening-dark");

  await key("ArrowRight");
  assert.match(await figure(), /1,284/);
  await shoot("web-turns-dark");
  await mouse("mousePressed", 900, 400);
  await mouse("mouseReleased", 900, 400);
  assert.match(await figure(), /412/);
  await shoot("web-time");
  await mouse("mousePressed", 700, 400);
  await mouse("mouseReleased", 560, 404);
  assert.match(await figure(), /Opus/, "a swipe to the left goes on");
  await mouse("mousePressed", 100, 400);
  await mouse("mouseReleased", 100, 400);
  assert.match(await figure(), /412/, "a click on the left goes back");
  await key("ArrowRight");
  await shoot("web-models-dark");
  await read("parity.theme('light')");
  await shoot("web-models-light");
  await read("parity.theme('dark')");
  await key("ArrowRight");
  await shoot("web-busiest-dark");
  await read("parity.theme('light')");
  await shoot("web-busiest-light");
  await key("ArrowRight");
  await shoot("web-interns-light");
  await key("End");
  await page.waitFor("!!document.querySelector('.wr-share')");
  await shoot("web-share-light");
  await read("parity.theme('dark')");
  await shoot("web-share-dark");
  // A narrow window: nothing may run off the side.
  await page.call("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 1, mobile: false });
  const fits = async name => assert.ok(await read("document.querySelector('.wr-stage').scrollWidth <= document.querySelector('.wr-stage').clientWidth"), `${name} fits`);
  await shoot("web-share-narrow");
  await fits("the picture");
  for (const _ of story.cards) {
    await key("ArrowLeft");
    await fits(await figure());
  }
  await shoot("web-opening-narrow");
  await read("parity.theme('light')");
  await shoot("web-opening-light-narrow");
  await fits("the year on its block");
  await page.call("Emulation.setDeviceMetricsOverride", { width: 1280, height: 860, deviceScaleFactor: 1, mobile: false });
  await shoot("web-opening-light");
  await read("parity.theme('dark')");
  await key("Escape");
  await page.waitFor("!document.querySelector('.wr')");

  const open = () => read("(async () => { (await import('/src/features/wrapped/state.ts')).openWrapped(); })()");
  await read("wrapped.fail = true");
  await open();
  await page.waitFor("document.querySelector('.wr-message h2')?.innerText === 'Your year could not be counted'");
  await shoot("web-error");
  await read("wrapped.fail = false; wrapped.story = { ...wrapped.story, cards: [], picture: null }; [...document.querySelectorAll('.wr-button')].at(0).click()");
  await page.waitFor("document.querySelector('.wr-message h2')?.innerText === 'Not enough to tell yet'");
  assert.match(await read("document.querySelector('.wr-message').innerText"), /Attic could not be counted/);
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
