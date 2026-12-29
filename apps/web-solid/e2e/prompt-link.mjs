// Opens prompt links in the hosted app over a stand-in cloud: signed out, as a draft, beside another draft, and refused.
// Needs the link module (scripts/build-wasm.mjs). Run: node e2e/prompt-link.mjs [dark|light]   (ZUSE_PREVIEW_OUT sets the folder)
import { createServer } from "vite";
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const theme = process.argv[2] === "light" ? "light" : "dark";
const out = `${process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/web-prompt-link", import.meta.url).pathname}/${theme}`;
mkdirSync(out, { recursive: true });
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, logLevel: "error", server: { host: "127.0.0.1", port: 0, hmr: false, watch: null } });
await server.listen();
let page;
const has = text => `document.body.innerText.includes(${JSON.stringify(text)})`;
const button = label => `[...document.querySelectorAll('button, a.btn')].find(b => b.textContent.trim() === ${JSON.stringify(label)} && !b.disabled)`;
const press = async label => { await page.waitFor(`!!${button(label)}`); await page.eval(`${button(label)}.click()`); };
const shot = async name => { await new Promise(r => setTimeout(r, 350)); await page.screenshot(`${out}/${name}.png`); };
const fragment = values => `#new?${Object.entries(values).map(([name, value]) => `${name}=${encodeURIComponent(value)}`).join("&")}`;
const follow = values => page.eval(`location.hash = ${JSON.stringify(fragment(values))}`);
const draft = () => page.eval("document.querySelector('.cmp-input')?.value ?? null");
const noDialog = "!document.querySelector('.pl-dialog')";
const prompt = "Find out why the checkout total ignores discount codes, and fix it.\n\nAdd a test that covers two codes on the same order.";
try {
  // Signed out: the whole prompt is readable before signing in, and it waits for the app.
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/hosted.html${fragment({ prompt, repo: "acme/storefront", agent: "codex", access: "full", branch: "main" })}`, { width: 1440, height: 900 });
  await page.waitFor("!!window.hosted", 60000);
  await page.eval(`document.documentElement.dataset.theme = '${theme}'`);
  await page.waitFor(has("Open this prompt in Zuse"));
  assert.equal(await page.eval("document.querySelector('.pl-prompt').textContent"), prompt);
  assert.equal(await page.eval("location.hash"), "", "the prompt leaves the address");
  assert.match(await page.eval(`${button("Open in the app")}.getAttribute('href')`), /^zuse:\/\/new\?prompt=Find%20out/);
  await shot("link-opened");
  await press("Continue in browser");
  await page.eval(`hosted.account({ signedIn: true, org: 'org_acme', subscribed: true, revision: 3, image: { state: 'ready' }, github: true, agents: ['claude', 'codex'], projects: ['acme/storefront', 'acme/api'],
    workspaces: [{ id: 'org_acme', name: 'Acme', role: 'owner' }] })`);
  await page.waitFor(`document.querySelector('.cmp-input')?.value === ${JSON.stringify(prompt)}`, 30000);
  await page.waitFor(has("storefront"));
  await shot("draft");
  console.log("ok  a link followed while signed out becomes the draft after signing in");

  // Another link never touches a draft without asking.
  const second = "Write a short changelog entry for this branch.";
  await follow({ prompt: second });
  await press("Continue in browser");
  await page.waitFor(has("You have an unsent draft"));
  assert.equal(await draft(), prompt);
  await shot("draft-waits");
  await press("Cancel");
  await page.waitFor(noDialog);
  assert.equal(await draft(), prompt);
  await follow({ prompt: second });
  await press("Continue in browser");
  await press("Add to draft");
  await page.waitFor(noDialog);
  assert.equal(await draft(), `${prompt}\n${second}`);
  await follow({ prompt: second });
  await press("Continue in browser");
  await press("Replace text");
  await page.waitFor(noDialog);
  assert.equal(await draft(), second);
  console.log("ok  a waiting draft is kept, added to or replaced, as the person picks");

  // Hidden characters go, and an agent and project that aren't here are named.
  await follow({ prompt: "Update\u200b the\u202e docs.\u{e0041}", repo: "acme/unknown", agent: "cursor" });
  await page.waitFor(has("3 invisible characters were removed."));
  assert.equal(await page.eval("document.querySelector('.pl-prompt').textContent"), "Update the docs.");
  await shot("hidden-characters");
  await press("Continue in browser");
  await press("Replace text");
  await page.waitFor(has("acme/unknown isn't connected to Cloud."));
  await page.waitFor(has("Cursor isn't available here, so the default is used."));
  await shot("not-here");
  // The notices leave the message box free, on a phone's width too.
  const clear = async () => {
    const [notices, box, width] = await page.eval("[...['.toast-region', '.cmp-surface'].map(name => { const r = document.querySelector(name).getBoundingClientRect(); return [r.left, r.right, r.top, r.bottom]; }), innerWidth]");
    assert.ok(notices[0] >= 0 && notices[1] <= width && notices[3] < box[2], JSON.stringify({ notices, box, width }));
  };
  await clear();
  await page.call("Emulation.setDeviceMetricsOverride", { width: 390, height: 800, deviceScaleFactor: 1, mobile: false });
  await clear();
  await shot("not-here-narrow");
  await page.call("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  console.log("ok  hidden characters are removed and counted, and what isn't here is named");

  // Refused links change nothing.
  for (const [values, message, name] of [
    [{ prompt: "a".repeat(8001) }, "This link's prompt is over 8,000 characters, so it wasn't opened.", "too-long"],
    [{ agent: "codex" }, "This link has no prompt in it."],
    [{ prompt: "\u200b" }, "This link's prompt has no visible text, so it wasn't opened."],
    [{ prompt: "Hello", repo: "../../etc" }, "This link names a repository Zuse can't read, so it wasn't opened."],
  ]) {
    await follow(values);
    await page.waitFor(has(message));
    if (name) await shot(name);
    await press("OK");
    await page.waitFor(`!${has("Couldn't open this link")}`);
  }
  assert.equal(await draft(), "Update the docs.");
  console.log("ok  a link that can't be read says why and changes nothing");

  // The draft as a link again.
  await page.eval("navigator.clipboard.writeText = async text => { window.copied = text; }");
  await page.eval("document.querySelector('.cmp-input').focus()");
  await page.key("k", "KeyK", 75, 2);
  await page.waitFor("!!document.querySelector('[role=dialog] input')");
  await page.type("prompt link");
  await page.waitFor(has("Copy prompt link with project and model"));
  await shot("palette");
  await page.key("Enter");
  await page.waitFor("!!window.copied");
  assert.equal(await page.eval("copied"), "https://code.zuse.sh/app/#new?prompt=Update%20the%20docs.");
  await page.waitFor(has("Prompt link copied"));
  console.log("ok  the palette copies the draft as a link");

  assert.equal(await page.eval("hosted.requests.filter(r => ['CloudCreate', 'QueueCommand', 'SendMessage'].includes(r.method)).length"), 0, "nothing is sent");
  assert.deepEqual(page.errors, []);
} catch (error) {
  await page?.screenshot(`${out}/failure.png`).catch(() => {});
  throw error;
} finally { await page?.close?.(); await server.close(); }
process.exit(0);
