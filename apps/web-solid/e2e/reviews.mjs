// Zuse Review in the real PR pane with fixture RPC: one button, live progress, result posted
// to GitHub (Feedback + checks refresh), account choice, cancel, reconnect and PR isolation.
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { createServer } from "vite";
import { openBrowser } from "./harness.mjs";
const root = new URL("..", import.meta.url).pathname;
const shots = process.env.ZUSE_SHOTS;
if (shots) mkdirSync(shots, { recursive: true });
const server = await createServer({
  root,
  configFile: `${root}/vite.config.ts`,
  server: { host: "127.0.0.1", port: 0, hmr: { overlay: false } },
});
await server.listen();
const url = (theme, extra = "") => `http://127.0.0.1:${server.httpServer.address().port}/e2e/reviews/fixture.html?theme=${theme}${extra}`;
const go = `document.querySelector('.pr-review-go').click()`;
const label = `document.querySelector('.pr-review-go').textContent.trim()`;
const status = `document.querySelector('.pr-review-status').textContent.trim()`;
const starts = `__reviews.calls.filter(c=>c.method==='StartCodeReview')`;
const menuItem = (text) => `[...document.querySelectorAll('.menu-item')].find(i=>i.textContent.includes(${JSON.stringify(text)}))`;
const choose = async (page, text) => {
  await page.press(".pr-review-more");
  await page.waitFor(`!!${menuItem(text)}`);
  await page.eval(`${menuItem(text)}.setAttribute("data-e2e-pick", "")`);
  await page.press("[data-e2e-pick]");
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let page;
try {
  page = await openBrowser(url("dark"), { width: 1360, height: 950 });
  await page.waitFor(`!!document.querySelector('.pr-review-go')`, 30000);
  assert.equal(await page.eval(status), "Not reviewed yet");
  assert.equal(await page.eval(label), "Review");
  assert.match(await page.eval(`document.querySelector('.pr-review-meta').textContent`), /Codex · swaraj@example\.test/);
  if (shots) await page.screenshot(`${shots}/pr-review-idle-dark.png`);

  // Pick the Claude account from the split-button menu, then review.
  await choose(page, "Claude · review@example.test");
  await page.waitFor(`document.querySelector('.pr-review-meta').textContent.includes('Claude')`);
  await page.eval(go);
  await page.waitFor(`document.querySelectorAll('.pr-review-log p').length>=3`, 10000);
  assert.equal(await page.eval(label), "Reviewing");
  assert.equal(await page.eval(`document.querySelector('.pr-review-go').disabled`), true);
  if (shots) await page.screenshot(`${shots}/pr-review-running-dark.png`);
  const first = await page.eval(`${starts}[0].params`);
  assert.equal(first.backend, "claude");
  assert.equal(first.accountId, "saved-claude");
  assert.equal(first.url, "https://github.com/acme/payments/pull/42");

  // Completion refreshes the pane so the posted comment and status appear.
  await page.waitFor(`!!document.querySelector('.pr-review-finding')`, 15000);
  await page.waitFor(`document.body.textContent.includes('Retry can charge the customer twice')`, 10000);
  assert.equal(await page.eval(label), "Review again");
  assert.equal(await page.eval(`!!document.querySelector('.pr-review-log')`), false);
  assert(await page.eval(`__reviews.calls.filter(c=>c.method==='GetChangeRequest' && c.params.refresh).length>=1`));
  await page.waitFor(`!!document.querySelector('.pr-review-finding')`, 10000);
  assert.equal(await page.eval(`document.querySelector('.pr-review-headline').textContent`), "Retries can double-charge customers.");
  assert.equal(await page.eval(`document.querySelector('.pr-review-result .pr-review-status').textContent`), "1 open");
  assert.match(await page.eval(`document.querySelector('.pr-review-finding').textContent`), /High.*Retry can charge the customer twice.*retry\.ts · Lines 2-3/);
  if (shots) await page.screenshot(`${shots}/pr-review-posted-dark.png`);

  // A finding opens the Files tab at its line, with the GitHub comment inline.
  await page.eval(`document.querySelector('.pr-review-finding').click()`);
  await page.waitFor(`document.querySelector('.pd-thread')?.textContent.includes('Retry can charge the customer twice')`, 15000);
  await sleep(800);
  if (shots) await page.screenshot(`${shots}/pr-review-diff-dark.png`);
  // The patch renders in @pierre/diffs' shadow DOM; the thread card is slotted into ours.
  const diff = await page.eval(`(() => {
    const host = document.querySelector('.pd-scroll');
    const root = host.querySelector('diffs-container').shadowRoot;
    const lines = [...root.querySelectorAll('[data-line]')];
    const long = lines.find((l) => l.textContent.includes('logger.warn'));
    return JSON.stringify({
      thread: host.querySelector('.pd-thread').textContent,
      selected: lines.filter((l) => l.hasAttribute('data-selected-line')).map((l) => l.dataset.line),
      wraps: long.getBoundingClientRect().height > lines[0].getBoundingClientRect().height * 1.5,
      sideways: host.scrollWidth > host.clientWidth,
      bg: getComputedStyle(root.querySelector('pre')).backgroundColor === getComputedStyle(document.body).backgroundColor,
    });
  })()`);
  const view = JSON.parse(diff);
  assert.match(view.thread, /Retry can charge the customer twice/);
  assert.doesNotMatch(view.thread, /zuse-finding/);
  assert.deepEqual(view.selected, ["2", "3"]);
  assert.equal(view.wraps, true, "long lines wrap instead of scrolling");
  assert.equal(view.sideways, false);
  console.log("diff bg matches body:", view.bg);
  await page.eval(`__reviews.setTheme('light')`);
  await sleep(600);
  if (shots) await page.screenshot(`${shots}/pr-review-diff-light.png`);
  await page.eval(`__reviews.setTheme('dark')`);

  await page.eval(`[...document.querySelectorAll('[role="tab"]')].find(b=>b.textContent.trim().startsWith('Overview'))?.click()`);
  await page.waitFor(`!!document.querySelector('.pr-review-go')`);

  // Reconnect keeps history and the account choice; nothing restarts.
  await page.eval(`__reviews.reconnect()`);
  await page.waitFor(`!!document.querySelector('.pr-review-finding')`);
  assert.equal(await page.eval(`${starts}.length`), 1);

  // New commits make the last review stale.
  await page.eval(`__reviews.newHead()`);
  await page.eval(`document.querySelector('[aria-label="Refresh pull request"]').click()`);
  await page.waitFor(`document.querySelector('.pr-review-result .pr-review-status')?.textContent==='1 open · new commits since this review'`);

  // Another PR sees none of this one's runs.
  await page.eval(`__reviews.openOther()`);
  await page.waitFor(`document.body.textContent.includes('Unrelated change')`);
  await page.waitFor(`document.querySelector('.pr-review-status')?.textContent==='Not reviewed yet'`);

  // Light theme: cancel from the menu while running.
  await page.goto(url("light", "&hold"));
  await page.waitFor(`!!document.querySelector('.pr-review-go')`, 30000);
  await page.eval(go);
  await page.waitFor(`document.querySelectorAll('.pr-review-log p').length>=4`, 10000);
  if (shots) await page.screenshot(`${shots}/pr-review-running-light.png`);
  await choose(page, "Cancel review");
  await page.waitFor(`document.querySelector('.pr-review-status').textContent==='Review cancelled'`);
  assert.equal(await page.eval(label), "Review again");

  // Missing reviewer: the button is disabled with a plain explanation.
  await page.goto(url("dark", "&missing"));
  await page.waitFor(`!!document.querySelector('.pr-review-note')`, 30000);
  assert.equal(await page.eval(`document.querySelector('.pr-review-go').disabled`), true);
  assert.match(await page.eval(`document.querySelector('.pr-review-note').textContent`), /isn't installed/);
  console.log("PR review passed: one-click run, live progress, GitHub posting refresh, account choice, reconnect, stale head, PR isolation, cancel and missing runner.");
} finally {
  await page?.close();
  await server.close();
}
