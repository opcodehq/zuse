// Creates, opens and deletes cloud Zappers in the hosted app, checking and photographing each page.
// Run: node e2e/capture-cloud-zappers.mjs [dark|light]   (ZUSE_PREVIEW_OUT sets the folder)
import { createServer } from "vite";
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const theme = process.argv[2] === "light" ? "light" : "dark";
const out = `${process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/web-cloud-zappers", import.meta.url).pathname}/${theme}`;
mkdirSync(out, { recursive: true });
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, logLevel: "error", server: { host: "127.0.0.1", port: 0, hmr: false, watch: null } });
await server.listen();
let page;
const shot = async name => { await page.eval(`document.documentElement.dataset.theme = '${theme}'; document.querySelector('iframe')?.contentDocument?.documentElement?.setAttribute('data-theme', '${theme}')`); await new Promise(r => setTimeout(r, 400)); await page.screenshot(`${out}/${name}.png`); };
const button = (label, doc = "document") => `[...${doc}.querySelectorAll('button,[role=menuitem]')].find(b => b.textContent.trim() === ${JSON.stringify(label)} || b.getAttribute('aria-label') === ${JSON.stringify(label)})`;
const press = async (label, doc) => { await page.waitFor(`(() => { const b = ${button(label, doc)}; return !!b && !b.disabled; })()`); await page.eval(`${button(label, doc)}.click()`); };
const has = (text, doc = "document") => `${doc}.body.innerText.includes(${JSON.stringify(text)})`;
const type = async (label, text) => { await page.eval(`document.querySelector('[aria-label="${label}"]').focus()`); await page.type(text); };
const frame = "document.querySelector('iframe').contentDocument";
const sent = method => `zappers.requests.filter(r => r.method === '${method}').at(-1)?.params`;
try {
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/cloud-zappers.html`, { width: 1440, height: 900 });
  await page.waitFor("!!window.zappers", 90000);
  await page.waitFor("document.querySelectorAll('.zp-directory-card').length === 3");
  assert.equal(await page.eval(has("Zappers unavailable")), false);
  // The controller has no Zapper watch, so the hosted app must not ask for one.
  assert.equal(await page.eval("zappers.requests.some(r => /Watch(Zappers|Zots)/.test(r.method))"), false);
  assert.equal(await page.eval(has("Computer failed to start")), true);
  await shot("01-list");

  await press("New Zapper");
  await page.waitFor("!!document.querySelector('[aria-label=\"Works in\"]:not(:disabled)')");
  await press("Create Zapper");
  await page.waitFor(has("Give this Zapper a name"));
  await type("Name", "Docs keeper");
  await type("Purpose", "Keep the docs true.");
  await press("Create Zapper");
  await page.waitFor(has("Choose a Cloud project"));
  await shot("02-new");
  await press("More options");
  await page.waitFor("!!document.querySelector('[aria-label=\"Automatic memory\"]')");
  await press("Automatic memory");
  await shot("03-new-options");
  await page.eval(`(() => { const t = document.querySelector('[aria-label="Works in"]'); t.focus(); t.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true })); })()`);
  await page.waitFor(`!!${button("github.com/acme/api")}`);
  // Menu items answer to the keyboard, not to a bare click event.
  await page.eval(`(() => { const item = ${button("github.com/acme/api")}; item.focus(); item.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true })); })()`);
  await page.waitFor(`document.querySelector('[aria-label="Works in"]').textContent.includes("acme/api")`);
  await press("Create Zapper");
  await page.waitFor(has("Computer starting"));
  const body = await page.eval(sent("CloudCreate"));
  const id = body.zapper.zapperId;
  assert.deepEqual([body.projectId, body.purpose, body.firstMessage, body.idempotencyKey, body.zapper.commandId, body.zapper.expectedRevision, body.agentConnectionId], ["acme/api", "zapper", null, `zapper:${id}`, `zapper-launch-${id}`, null, "c1"]);
  assert.deepEqual([body.zapper.action.config.autoMemory, body.zapper.action.config.coordinatorModel], [false, { harness: body.agent, model: body.model }]);
  await shot("04-starting");

  await press("Delete Zapper");
  await page.waitFor(has("Its cloud computer is deleted with it."));
  await shot("05-delete");
  await page.eval(`[...document.querySelectorAll('[role=dialog] button')].find(b => b.textContent.trim() === 'Delete Zapper').click()`);
  await page.waitFor("document.querySelectorAll('.zp-directory-card').length === 3");
  assert.equal((await page.eval(sent("CloudZapperComputerDelete"))).zapperId, id);

  await press("Open Zapper Release captain");
  await page.waitFor(`!!document.querySelector('iframe')?.contentDocument?.querySelector('.zp-auto-row')`, 60000);
  await page.waitFor(has("Yes. Checkout is fixed", frame));
  const text = await page.eval(`${frame}.body.innerText`);
  for (const wanted of ["1 of 2 done", "Computer running", "Morning summary", "Daily 08:00", "Check-ins", "Paused", "Sent by Grace in #releases · Slack", "Release captain reacted 👍", "Keep main green."]) assert.ok(text.includes(wanted), `missing: ${wanted}`);
  for (const hidden of ["SECRET", "Introduce yourself"]) assert.ok(!text.includes(hidden), `shown: ${hidden}`);
  assert.equal(await page.eval(`${frame}.querySelector('.cmp-editor textarea, textarea')?.placeholder`), "Message your Zapper…");
  await shot("06-open");
  await press("Review", frame);
  await page.waitFor(has("When a check fails on main", frame));
  await shot("07-automation");
  await press("Turn on", frame);
  await page.waitFor(`document.querySelector('iframe').contentWindow.${sent("ZapperAutomations").replace("zappers.", "zappers.")}?.action === 'list'`);

  // A thread runs on another computer, so the app around the frame opens it.
  await page.eval("document.querySelector('iframe').contentWindow.zappers.thread()");
  await page.waitFor("document.querySelector('iframe')?.src.includes('task-w9')");
  await shot("08-thread");
  console.log(`cloud Zapper checks passed; pictures in ${out}`);
} catch (error) {
  if (page) { await shot("failed").catch(() => {}); console.error(await page.eval("document.body.innerText").catch(() => "")); console.error(await page.eval("document.querySelector('iframe')?.contentDocument?.body?.innerText ?? ''").catch(() => "")); }
  throw error;
} finally {
  await page?.close();
  await server.close();
}
