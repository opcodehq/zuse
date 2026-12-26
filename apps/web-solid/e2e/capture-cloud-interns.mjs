// Creates, opens and deletes cloud Interns in the hosted app, checking and photographing each page.
// Run: node e2e/capture-cloud-interns.mjs [dark|light]   (ZUSE_PREVIEW_OUT sets the folder)
import { createServer } from "vite";
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const theme = process.argv[2] === "light" ? "light" : "dark";
const out = `${process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/web-cloud-interns", import.meta.url).pathname}/${theme}`;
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
const sent = method => `interns.requests.filter(r => r.method === '${method}').at(-1)?.params`;
try {
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/cloud-interns.html`, { width: 1440, height: 900 });
  await page.waitFor("!!window.interns", 90000);
  await page.waitFor("document.querySelectorAll('.zp-sidebar .zp-row').length === 3");
  assert.equal(await page.eval(has("Interns unavailable")), false);
  // The controller has no Intern watch, so the hosted app must not ask for one.
  assert.equal(await page.eval("interns.requests.some(r => /Watch(Interns|Zappers|Zots)/.test(r.method))"), false);
  assert.equal(await page.eval(has("Computer failed to start")), true);
  // The rows are dressed before any Intern page has loaded.
  assert.equal(await page.eval("document.querySelector('.zp-sidebar .zp-row').getBoundingClientRect().height"), 52);
  await shot("01-list");

  await press("New Intern");
  await page.waitFor("!!document.querySelector('[aria-label=\"Works in\"]:not(:disabled)')");
  await press("Create Intern");
  await page.waitFor(has("Give this Intern a name"));
  await type("Name", "Docs keeper");
  await type("Purpose", "Keep the docs true.");
  await press("Create Intern");
  await page.waitFor(has("Choose a Cloud project"));
  await shot("02-new");
  await press("Automatic memory");
  await shot("03-new-options");
  await page.eval(`(() => { const t = document.querySelector('[aria-label="Works in"]'); t.focus(); t.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true })); })()`);
  await page.waitFor(`!!${button("github.com/acme/api")}`);
  // Menu items answer to the keyboard, not to a bare click event.
  await page.eval(`(() => { const item = ${button("github.com/acme/api")}; item.focus(); item.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true })); })()`);
  await page.waitFor(`document.querySelector('[aria-label="Works in"]').textContent.includes("acme/api")`);
  await press("Create Intern");
  await page.waitFor(has("Computer starting"));
  const body = await page.eval(sent("CloudCreate"));
  // Pre-rename names: servers and engines from before the rename read only these.
  const id = body.zapper.zapperId;
  assert.deepEqual([body.projectId, body.purpose, body.firstMessage, body.idempotencyKey, body.zapper.commandId, body.zapper.expectedRevision, body.agentConnectionId], ["acme/api", "zapper", null, `zapper:${id}`, `zapper-launch-${id}`, null, "c1"]);
  assert.deepEqual([body.zapper.action.config.autoMemory, body.zapper.action.config.coordinatorModel], [false, { harness: body.agent, model: body.model }]);
  await shot("04-starting");

  await press("Delete Intern");
  await page.waitFor(has("Its cloud computer is deleted with it."));
  await shot("05-delete");
  await page.eval(`[...document.querySelectorAll('[role=dialog] button')].find(b => b.textContent.trim() === 'Delete Intern').click()`);
  await page.waitFor("document.querySelectorAll('.zp-sidebar .zp-row').length === 3");
  assert.equal((await page.eval(sent("CloudInternComputerDelete"))).internId, id);

  await page.click('[data-intern-id="release"]');
  // Like desktop, the conversation opens alone and the Intern's name opens its panel.
  await page.waitFor(`!!document.querySelector('iframe')?.contentDocument?.querySelector('.zp-context-name')`, 60000);
  // Text can be read from a hidden frame, so ask what a person would see.
  await page.waitFor("getComputedStyle(document.querySelector('iframe')).visibility === 'visible'");
  assert.equal(await page.eval(`!!${frame}.querySelector('.zp-inspector')`), false);
  await page.eval(`${frame}.querySelector('.zp-context-name').click()`);
  await page.waitFor(`!!document.querySelector('iframe')?.contentDocument?.querySelector('.zp-auto-row')`, 60000);
  await page.waitFor(has("Yes. Checkout is fixed", frame));
  const text = await page.eval(`${frame}.body.innerText`);
  for (const wanted of ["1 of 2 done", "Computer running", "Morning summary", "Daily 08:00", "Check-ins", "Paused", "Sent by Grace in #releases · Slack", "Release captain reacted 👍", "Keep main green."]) assert.ok(text.includes(wanted), `missing: ${wanted}`);
  for (const hidden of ["SECRET", "Introduce yourself"]) assert.ok(!text.includes(hidden), `shown: ${hidden}`);
  assert.equal(await page.eval(`${frame}.querySelector('.cmp-root textarea')?.placeholder`), "Message your Intern…");
  await shot("06-open");
  await press("Review", frame);
  await page.waitFor(has("When a check fails on main", frame));
  await shot("07-automation");
  await press("Turn on", frame);
  await page.waitFor(`document.querySelector('iframe').contentWindow.${sent("InternAutomations").replace("interns.", "interns.")}?.action === 'list'`);

  // A thread runs on another computer, so the app around the frame opens it.
  await page.eval("document.querySelector('iframe').contentWindow.interns.thread()");
  await page.waitFor("document.querySelector('iframe')?.src.includes('task-w9')");
  await shot("08-thread");
  console.log(`cloud Intern checks passed; pictures in ${out}`);
} catch (error) {
  if (page) { await shot("failed").catch(() => {}); console.error(await page.eval("document.body.innerText").catch(() => "")); console.error(await page.eval("document.querySelector('iframe')?.contentDocument?.body?.innerText ?? ''").catch(() => "")); }
  throw error;
} finally {
  await page?.close();
  await server.close();
}
