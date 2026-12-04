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
const url = (theme) =>
  `http://127.0.0.1:${server.httpServer.address().port}/e2e/reviews/fixture.html?theme=${theme}`;
const click = (label) =>
  `[...document.querySelectorAll('button')].find(b=>b.textContent.trim()===${JSON.stringify(label)})?.click()`;
let page;
try {
  page = await openBrowser(url("dark"), { width: 1360, height: 950 });
  await page.waitFor(
    `!!document.querySelector('[aria-label="Pull request to review"]')`,
    30000,
  );
  assert.match(
    await page.eval(
      `document.querySelector('nav[aria-label="Main"]').textContent`,
    ),
    /Reviews/,
  );
  await page.eval(
    `document.querySelector('[aria-label="Review account"]').value='saved-codex';document.querySelector('[aria-label="Review account"]').dispatchEvent(new Event('change',{bubbles:true}))`,
  );
  await page.eval(click("Run review"));
  await page.waitFor(
    `document.body.textContent.includes('Retry can charge the customer twice')`,
    15000,
  );
  assert.equal(
    await page.eval(
      `__reviews.calls.filter(c=>c.method==='StartCodeReview').length`,
    ),
    1,
  );
  assert.equal(
    await page.eval(
      `__reviews.calls.find(c=>c.method==='StartCodeReview').params.accountId`,
    ),
    "saved-codex",
  );
  assert.match(
    await page.eval(`document.body.textContent`),
    /Confidence is uncalibrated/,
  );
  if (shots) await page.screenshot(`${shots}/reviews-findings-dark.png`);
  await page.eval(click("Changes"));
  await page.waitFor(`!!document.querySelector('.ws-diff-finding')`, 10000);
  assert.match(
    await page.eval(`document.querySelector('.ws-diff-scroll').textContent`),
    /randomUUID/,
  );
  if (shots) await page.screenshot(`${shots}/reviews-changes-dark.png`);
  await page.eval(`document.querySelector('.ws-diff-finding').click()`);
  await page.waitFor(`!!document.querySelector('[aria-label^="Triage "]')`);
  await page.eval(
    `var filter=document.querySelector('[aria-label="Filter review findings"]');filter.value="open";filter.dispatchEvent(new Event("change",{bubbles:true}));`,
  );
  await page.eval(
    `var s=document.querySelector('[aria-label^="Triage "]');s.value='irrelevant';s.dispatchEvent(new Event('change',{bubbles:true}))`,
  );
  await page.waitFor(
    `__reviews.runs[0].triage['finding-retry']==='irrelevant'`,
  );
  await page.waitFor(
    `!document.querySelector('[aria-label^="Triage "]')`,
    10000,
  );
  await page.eval(
    `var s=document.querySelector('[aria-label="Filter review findings"]');s.value='all';s.dispatchEvent(new Event('change',{bubbles:true}))`,
  );
  await page.waitFor(`!!document.querySelector('[aria-label^="Triage "]')`);
  await page.eval(`__reviews.reconnect()`);
  await page.waitFor(`!!document.querySelector('.review-history-row')`);
  assert.equal(
    await page.eval(
      `__reviews.calls.filter(c=>c.method==='StartCodeReview').length`,
    ),
    1,
    "reconnect never auto-admits another paid run",
  );
  await page.eval(`document.querySelector('.review-history-row').click()`);
  await page.waitFor(`!!document.querySelector('[aria-label^="Triage "]')`);
  await page.eval(click("Run again on latest head"));
  await page.waitFor(
    `__reviews.calls.filter(c=>c.method==='StartCodeReview').length===2`,
  );
  assert.notEqual(
    await page.eval(
      `__reviews.calls.filter(c=>c.method==='StartCodeReview')[0].params.requestId`,
    ),
    await page.eval(
      `__reviews.calls.filter(c=>c.method==='StartCodeReview')[1].params.requestId`,
    ),
  );
  await page.waitFor(
    `document.body.textContent.includes('Retry can charge the customer twice')`,
    15000,
  );
  await page.eval(click("Add to chat"));
  assert.match(await page.eval(`__reviews.draft()`), /Check the current head/);
  await page.goto(url("light"));
  await page.waitFor(
    `!!document.querySelector('[aria-label="Pull request to review"]')`,
    30000,
  );
  await page.eval(click("Run review"));
  await page.waitFor(
    `document.body.textContent.includes('Retry can charge the customer twice')`,
    15000,
  );
  if (shots) await page.screenshot(`${shots}/reviews-findings-light.png`);
  await page.eval(click("Run again on latest head"));
  await page.waitFor(`document.body.textContent.includes('Cancel review')`);
  await page.eval(click("Cancel review"));
  await page.waitFor(`__reviews.runs[0].stage==='cancelled'`);
  await page.waitFor(
    `document.querySelector('.review-run-header')?.textContent.includes('Cancelled')`,
  );
  await page.eval(
    `var s=document.querySelector('[aria-label="Review runner"]');s.value='other-runner';s.dispatchEvent(new Event('change',{bubbles:true}))`,
  );
  await page.waitFor(`!document.querySelector('.review-history-row')`);
  assert.equal(
    await page.eval(
      `document.body.textContent.includes('Retry can charge the customer twice')`,
    ),
    false,
    "switching runners cannot retain the previous report",
  );
  console.log(
    "Review UX passed: sidebar, selected account, start, findings, inline diff, triage, reconnect, rerun, fix handoff, runner isolation, light/dark.",
  );
} finally {
  await page?.close();
  await server.close();
}
