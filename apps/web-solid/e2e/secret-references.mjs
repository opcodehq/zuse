// 1Password references in the web client's key fields, over stand-in replies: what the page says, checks and sends.
// Run: node e2e/secret-references.mjs   (ZUSE_PREVIEW_OUT sets the folder)
import { createServer } from "vite";
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const out = process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/secret-references", import.meta.url).pathname;
mkdirSync(out, { recursive: true });
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, logLevel: "error", server: { host: "127.0.0.1", port: 0, hmr: false, watch: null } });
await server.listen();
const REFERENCE = "op://Work/Example gateway/credential";
let page;
const has = text => `document.body.innerText.includes(${JSON.stringify(text)})`;
const button = (label, last = false) => `[...document.querySelectorAll('button')].filter(b => b.offsetParent && b.textContent.trim() === ${JSON.stringify(label)}).at(${last ? -1 : 0})`;
const press = async (label, last) => { await page.waitFor(`(() => { const b = ${button(label, last)}; return !!b && !b.disabled; })()`); await page.eval(`${button(label, last)}.click()`); };
const fill = async (selector, text) => { await page.waitFor(`!!document.querySelector(${JSON.stringify(selector)})`); await page.eval(`(() => { const e = document.querySelector(${JSON.stringify(selector)}); e.focus(); e.select(); })()`); await page.type(text); };
const said = async text => page.waitFor(`document.querySelector('.reference-check-text')?.textContent === ${JSON.stringify(text)}`);
const sent = async method => (await page.eval(`references.sent(${JSON.stringify(method)})`)).at(-1);
const shot = async name => { await new Promise(resolve => setTimeout(resolve, 250)); await page.screenshot(`${out}/${name}.png`); }; // The switches slide first.
const type = selector => page.eval(`document.querySelector(${JSON.stringify(selector)}).type`);
try {
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/fixtures/secret-references.html`, { width: 1280, height: 860 });
  await page.waitFor("!!window.references && references.ready()", 60000);

  await page.eval("references.theme('dark'); references.providers()");
  await page.waitFor(has("Inference endpoints"));
  await press("Add");
  const key = ".ie-dialog input[data-mono]";
  await fill(key, "made-up-plain-key");
  assert.equal(await type(key), "password");
  assert.equal(await page.eval("!!document.querySelector('.reference-check')"), false);
  await fill(key, REFERENCE);
  assert.equal(await type(key), "text");
  await said("Read from 1Password when needed, never saved.");
  await shot("endpoint-idle-dark");
  console.log("ok  a reference is readable while a key stays hidden");

  await page.eval("references.hold()");
  await press("Check");
  await said("Asking 1Password. Approve the request if it appears.");
  await shot("endpoint-checking-dark");
  await fill(key, REFERENCE + "s");
  await page.eval("references.answer({ problem: 'locked', message: '1Password is locked. Unlock it on the agent\\'s computer.' })");
  await press("Check");
  await said("1Password is locked. Unlock it on the agent's computer.");
  await shot("endpoint-locked-dark");
  await fill(key, REFERENCE);
  await page.eval("references.answer({})");
  await press("Check");
  await said("Found in 1Password.");
  await shot("endpoint-found-dark");
  assert.deepEqual((await sent("CheckSecretReference")).reference, REFERENCE);
  await press("Connect");
  await page.waitFor("!document.querySelector('.ie-dialog')");
  const endpoint = await sent("SaveInferenceEndpoint");
  assert.equal(endpoint.apiKey, REFERENCE);
  assert.equal(endpoint.cloudSync, false);
  console.log("ok  an endpoint keeps the reference and stays off Zuse Cloud");

  await page.eval("references.capable(false)");
  await press("Edit");
  await page.waitFor(`document.querySelector('.ie-dialog input[data-mono]')`);
  await press("Check");
  await said("Update Zuse on this computer to use 1Password references.");
  const saves = (await page.eval("references.sent('SaveInferenceEndpoint')")).length;
  await press("Connect");
  await page.waitFor("document.querySelector('.ie-dialog .st-error')");
  assert.equal((await page.eval("references.sent('SaveInferenceEndpoint')")).length, saves);
  console.log("ok  an older computer is never sent a reference as if it were a key");
  await page.eval("references.capable(true)");
  await press("Cancel");

  await page.eval(`[...document.querySelectorAll('#root button')].filter(b => b.textContent.trim() === 'Add').at(-1).click()`);
  const field = label => `(() => { const l = [...document.querySelectorAll('.st-form label')].find(l => l.querySelector('.st-label')?.textContent === '${label}'); l.querySelector('input').focus(); })()`;
  // Someone is in a field before the dialog chooses one, two frames after it opens.
  await page.waitFor(`!!${button("Custom command…")}`);
  const kept = await page.eval(`(async () => {
    const frame = () => new Promise(requestAnimationFrame);
    ${button("Custom command…")}.click();
    while (!document.querySelector('.st-form')) await frame();
    ${field("Executable")};
    const chosen = document.activeElement;
    for (let i = 0; i < 5; i++) await frame();
    return chosen.matches('.st-form input') && document.activeElement === chosen;
  })()`);
  assert.equal(kept, true, "a form that opens leaves the cursor in the field someone chose");
  console.log("ok  a form that opens leaves the cursor where someone put it");
  for (const [label, text] of [["Name", "Example agent"], ["Executable", "example-agent"], ["Environment", `EXAMPLE_API_KEY='${REFERENCE}' MODE=fast`]]) {
    await page.eval(field(label));
    await page.type(text);
  }
  await said("Read from 1Password when needed, never saved.");
  await press("Check");
  await said("Found in 1Password.");
  await shot("agent-environment-dark");
  await press("Save");
  await page.waitFor("references.sent('SetCustomAcpAgent').length === 1");
  assert.deepEqual((await sent("SetCustomAcpAgent")).agent.env, { EXAMPLE_API_KEY: REFERENCE, MODE: "fast" });
  console.log("ok  an agent's variable can be a reference");

  await page.eval("references.theme('light'); references.server()");
  await page.waitFor("document.querySelector('.pc-form')");
  await fill(".pc-form input[maxlength]", "Example tools");
  await fill(".pc-form input[type=url]", "https://mcp.example.com/mcp");
  await press("Bearer token");
  await fill(".pc-form input[type=password]", REFERENCE);
  await press("Check");
  await said("Found in 1Password.");
  await shot("mcp-server-light");
  await press("Add server", true);
  await page.waitFor("references.sent('Plugins').some(call => call.action === 'addLocalServer')");
  const added = (await page.eval("references.sent('Plugins')")).find(call => call.action === "addLocalServer");
  assert.deepEqual(added.headers, { Authorization: `Bearer ${REFERENCE}` });
  console.log("ok  an MCP server with a reference is reached from this computer");

  await page.eval("references.chat()");
  await fill(".t-question-input", REFERENCE);
  await shot("private-card-light");
  await page.eval("references.refuseSecret('This 1Password account has no such vault, item or field.')");
  await press("Approve and use");
  await page.waitFor("document.querySelector('.t-question-error')");
  assert.equal(await page.eval("document.querySelector('.t-question-input').value"), REFERENCE);
  await shot("private-card-error-light");
  await page.eval("references.refuseSecret(null)");
  await press("Approve and use");
  await page.waitFor("!document.querySelector('.t-question-input[type=text]')");
  console.log("ok  the private card stays open until the reference can be read");
} catch (error) {
  await page?.screenshot(`${out}/failure.png`).catch(() => {});
  throw error;
} finally { await page?.close?.(); await server.close(); }
process.exit(0);
