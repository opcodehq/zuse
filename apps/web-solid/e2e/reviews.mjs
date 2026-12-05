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
const files = `[...document.querySelectorAll('[role="tab"]')].find(b=>b.textContent.trim().startsWith('Files'))?.click()`;
let page;
try {
  page = await openBrowser(url("dark"), { width: 1360, height: 950 });
  await page.waitFor(`!!document.querySelector('.pr-review-toggle')`, 30000);
  assert.equal(
    await page.eval(
      `!!document.querySelector('[aria-label="Pull request to review"],[aria-label="Review runner"]')`,
    ),
    false,
  );
  assert.match(
    await page.eval(`document.body.textContent`),
    /Linked to this chat/,
  );
  if (shots) await page.screenshot(`${shots}/pr-review-collapsed-dark.png`);
  await page.eval(`document.querySelector('.pr-review-toggle').click()`);
  await page.waitFor(
    `!!document.querySelector('[aria-label="Review account"]')`,
  );
  await page.eval(
    `document.querySelector(".pr-review-settings > summary").click()`,
  );
  await page.eval(
    `var s=document.querySelector('[aria-label="Review account"]');s.value='saved-codex';s.dispatchEvent(new Event('change',{bubbles:true}))`,
  );
  await page.eval(
    `document.querySelector(".pr-review-settings > summary").click()`,
  );
  await page.eval(click("Run review"));
  await page.waitFor(
    `!!document.querySelector('[aria-label^="Triage "]')`,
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
  assert.equal(
    await page.eval(
      `__reviews.calls.find(c=>c.method==='StartCodeReview').params.url`,
    ),
    "https://github.com/acme/payments/pull/42",
  );
  if (shots) await page.screenshot(`${shots}/pr-review-findings-dark.png`);
  await page.eval(click("View in Files"));
  await page.waitFor(`!!document.querySelector('.ws-diff-finding')`, 10000);
  if (shots) await page.screenshot(`${shots}/pr-review-files-dark.png`);
  await page.eval(`document.querySelector('.ws-diff-finding').click()`);
  await page.waitFor(
    `!!document.querySelector('[aria-label^="Triage "]')`,
    10000,
  );
  await page.eval(
    `var s=document.querySelector('[aria-label^="Triage "]');s.value='resolved';s.dispatchEvent(new Event('change',{bubbles:true}))`,
  );
  await page.waitFor(`__reviews.runs[0].triage['finding-retry']==='resolved'`);
  await page.eval(`__reviews.reconnect()`);
  await page.waitFor(
    `!!document.querySelector('[aria-label="Review account"]')`,
  );
  assert.equal(
    await page.eval(
      `__reviews.calls.filter(c=>c.method==='StartCodeReview').length`,
    ),
    1,
  );
  await page.eval(click("Review again"));
  await page.waitFor(
    `__reviews.calls.filter(c=>c.method==='StartCodeReview').length===2`,
  );
  await page.waitFor(
    `!!document.querySelector('[aria-label^="Triage "]')`,
    15000,
  );
  assert.equal(
    await page.eval(
      `__reviews.calls.filter(c=>c.method==='StartCodeReview')[1].params.accountId`,
    ),
    "saved-codex",
  );
  await page.eval(`__reviews.focusAnotherChat()`);
  await page.eval(click("Add to chat"));
  assert.match(await page.eval(`__reviews.draft()`), /Check the current head/);
  assert.equal(
    await page.eval(
      `__reviews.calls.some(c=>c.method==='PostChangeRequestComment'||c.method==='StartRun')`,
    ),
    false,
  );
  await page.eval(`__reviews.newHead()`);
  await page.eval(
    `document.querySelector('[aria-label="Refresh pull request"]').click()`,
  );
  await page.waitFor(
    `document.body.textContent.includes('New commits since this review')`,
  );
  await page.eval(files);
  await page.waitFor(`!!document.querySelector('.ws-diff-scroll')`);
  assert.equal(
    await page.eval(`!!document.querySelector('.ws-diff-finding')`),
    false,
    "findings from an old head cannot annotate the new diff",
  );
  await page.eval(`__reviews.openOther()`);
  await page.waitFor(`document.body.textContent.includes('Unrelated change')`);
  assert.equal(
    await page.eval(
      `document.body.textContent.includes('Retry can charge the customer twice')`,
    ),
    false,
  );
  await page.goto(url("light"));
  await page.waitFor(`!!document.querySelector('.pr-review-toggle')`, 30000);
  await page.eval(click("Run review"));
  await page.waitFor(`document.body.textContent.includes('Cancel review')`);
  await page.eval(click("Cancel review"));
  await page.waitFor(`__reviews.runs[0].stage==='cancelled'`);
  await page.waitFor(
    `document.querySelector('.pr-review-heading').textContent.includes('Cancelled')`,
  );
  await page.eval(click("Review again"));
  await page.waitFor(
    `!!document.querySelector('[aria-label^="Triage "]')`,
    15000,
  );
  if (shots) await page.screenshot(`${shots}/pr-review-findings-light.png`);
  console.log(
    "PR review UX passed: embedded section, linked chat, subscription selection, existing Files annotations, triage, reconnect, rerun, stale head, PR isolation and cancellation.",
  );
} finally {
  await page?.close();
  await server.close();
}
