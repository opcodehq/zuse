// The built hosted app over a slow line to a stand-in cloud (hosted-stand-in.mjs) whose computers sleep: the lists and
// the chats are there at once, and nothing a person did is lost on the way between them.
// Run: node e2e/hosted-chats.mjs   (ZUSE_HOSTED_BUILD names a finished hosted build; ZUSE_PREVIEW_OUT the pictures)
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { openBrowser } from "./harness.mjs";
import { startHosted } from "./hosted-stand-in.mjs";

const app = new URL("..", import.meta.url).pathname;
const out = process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/hosted-chats", import.meta.url).pathname;
mkdirSync(out, { recursive: true });
let build = process.env.ZUSE_HOSTED_BUILD;
const own = !build;
if (own) {
  build = mkdtempSync(join(tmpdir(), "zuse-hosted-"));
  execFileSync(process.execPath, [join(app, "node_modules/vite/bin/vite.js"), "build", "--logLevel", "error"], { cwd: app, env: { ...process.env, VITE_ZUSE_HOSTED: "1", ZUSE_WEB_BASE: "/", ZUSE_WEB_OUT: build }, stdio: "inherit" });
}
const LATENCY = 230;
/** Longer than any check here waits: whatever shows before it did not need the computer. */
const WAKE = 6000;
const hosted = await startHosted(build, { latency: LATENCY, wake: WAKE });
const page = await openBrowser(`${hosted.origin}/`, { width: 1280, height: 860 });
const frame = "[...document.querySelectorAll('iframe')].find(item => item.checkVisibility({ visibilityProperty: true }))";
const inFrame = expression => `(() => { const view = ${frame}?.contentDocument; return !!view?.body && (${expression}); })()`;
const reads = text => inFrame(`view.body.innerText.includes(${JSON.stringify(text)})`);
const listed = "document.querySelector('.app-sidebar')?.innerText.includes('Chat number 1')";
const open = n => page.eval(`[...document.querySelectorAll('.sb-row-open')].find(item => item.innerText.trim() === 'Chat number ${n}').click()`);
/** Waits for `expression` and fails when it took longer than `most` ms. */
const within = async (most, expression, what) => {
  const from = Date.now();
  await page.waitFor(expression, 20_000);
  const took = Date.now() - from;
  console.log(`    ${what}: ${took} ms`);
  assert.ok(took <= most, `${what} took ${took} ms, more than ${most}`);
};
const shot = async name => { await new Promise(done => setTimeout(done, 200)); await page.screenshot(`${out}/${name}.png`); };
/** Loads the page again; nothing on the old one counts any more. */
const reload = async () => { await page.eval("window.before = true"); await page.call("Page.reload"); };
const fresh = expression => `!window.before && (${expression})`;
const step = async (name, run) => { await run(); console.log(`ok  ${name}`); };
const LOADERS = /Connecting to your|Loading your account|Starting computer|Paused|not connected/;
const quiet = async () => assert.doesNotMatch(await page.eval(`document.body.innerText + "\\n" + (${frame}?.contentDocument?.body?.innerText ?? "")`), LOADERS);
try {
  await step("a first visit shows the chats", async () => { await within(4000, listed, "the first list"); await quiet(); });
  await step("a sleeping computer's chat shows its messages and takes one", async () => {
    await open(1);
    await within(2000, reads("Reply 11 of chat 1"), "the chat");
    await quiet();
    await page.eval(`(() => { const view = ${frame}.contentWindow; view.focus(); view.document.querySelector('.cmp-input').focus(); })()`);
    await page.type("Wake up and look at this");
    await page.key("Enter");
    await within(1000, inFrame("[...view.querySelectorAll('[data-pending]')].some(row => row.innerText.includes('Wake up and look at this'))"), "the sent message");
    await page.waitFor(inFrame("view.querySelector('.cmp-input').value === ''"));
    assert.ok(!hosted.world.awake.has(1), "the computer was still asleep");
    for (const until = Date.now() + 5000; Date.now() < until && !hosted.world.requests.some(row => row.method === "SubmitMessage");) await new Promise(done => setTimeout(done, 50));
    assert.equal(hosted.world.requests.filter(row => row.method === "SubmitMessage").length, 1);
    await quiet();
    await shot("01-asleep");
  });
  await step("going between chats is instant and keeps a draft", async () => {
    await open(2);
    await within(2000, reads("Reply 11 of chat 2"), "the second chat");
    await page.eval(`(() => { const view = ${frame}.contentWindow; view.focus(); view.document.querySelector('.cmp-input').focus(); })()`);
    await page.type("Half a thought");
    await open(1);
    await within(200, reads("Reply 11 of chat 1"), "back to the first");
    await open(2);
    await within(200, reads("Reply 11 of chat 2"), "back to the second");
    assert.equal(await page.eval(`${frame}.contentDocument.querySelector('.cmp-input').value`), "Half a thought");
    await quiet();
    await shot("02-back");
  });
  await step("only chats just looked at keep their computers awake", async () => {
    await open(3);
    await within(2000, reads("Reply 11 of chat 3"), "the third chat");
    await new Promise(done => setTimeout(done, 300));
    assert.deepEqual([...new Set(hosted.watched())].sort(), [2, 3]);
    assert.equal(hosted.world.sockets, 1, "every chat works over the page's own connection");
  });
  await step("a chat left long enough picks its computer up again", async () => {
    await open(1);
    await within(200, reads("Reply 11 of chat 1"), "the chat");
    await page.waitFor(`${frame}.contentWindow.__zuse.state.connection.kind === "connected"`, WAKE + 5000);
    assert.ok(hosted.watched().includes(1));
    await quiet();
  });
  await step("a dropped connection comes back by itself", async () => {
    hosted.drop();
    await page.waitFor("__zuse.state.connection.kind !== 'connected'");
    assert.ok(await page.eval(reads("Reply 11 of chat 1")));
    await page.waitFor(`__zuse.state.connection.kind === "connected" && ${frame}.contentWindow.__zuse.state.connection.kind === "connected"`, 15_000);
    assert.equal(await page.eval("__zuse.state.uncertainMutation"), false);
    await quiet();
  });
  await step("a connection dropped while a computer wakes comes back by itself", async () => {
    await open(5);
    await page.waitFor(reads("Reply 11 of chat 5"));
    assert.ok(!hosted.world.awake.has(5), "the computer was still asleep");
    hosted.drop();
    await page.waitFor("__zuse.state.connection.kind !== 'connected'");
    await page.waitFor(`${frame}.contentWindow.__zuse.state.connection.kind === "connected"`, 20_000);
    assert.ok(hosted.world.awake.has(5));
    await quiet();
    await open(1);
  });
  await step("a reload shows the list and the open chat before the cloud answers", async () => {
    hosted.world.latency = 1500;
    await reload();
    await within(1400, fresh(listed), "the list");
    await quiet();
    await shot("03-reload");
    hosted.world.latency = LATENCY;
    await page.waitFor(reads("Reply 11 of chat 1"), 15_000);
    await quiet();
  });
  await step("a new thread is ready to write at once", async () => {
    hosted.world.latency = 1500;
    await page.eval("[...document.querySelectorAll('button')].find(item => item.innerText.trim() === 'New thread').click()");
    await reload();
    await within(1400, fresh("document.querySelector('.app-chat')?.innerText.includes('What should we build') && !document.querySelector('.app-chat').innerText.includes('Loading')"), "the new thread");
    await shot("04-new-thread");
    hosted.world.latency = LATENCY;
  });
  await step("a signed-out session leaves nothing on screen or in the browser", async () => {
    await page.waitFor("__zuse.state.connection.kind === 'connected'", 15_000);
    hosted.world.signedIn = false;
    await reload();
    await page.waitFor(fresh("document.body.innerText.includes('Sign in to Zuse')"), 15_000);
    assert.equal(await page.eval(`!!(${listed})`), false);
    await new Promise(done => setTimeout(done, 500));
    assert.equal(await page.eval("localStorage.getItem('zuse.web.start.v1')"), null);
    await shot("05-signed-out");
  });
  assert.deepEqual([...new Set(page.errors)], [], "the page reported errors");
} catch (error) {
  await page.screenshot(`${out}/failed.png`).catch(() => {});
  console.error(`On screen: ${await page.eval(`document.body.innerText + "\\n----\\n" + (${frame}?.contentDocument?.body?.innerText ?? "")`).catch(() => "")}\nErrors: ${JSON.stringify(page.errors.slice(0, 5))}`);
  throw error;
} finally { await page.close(); await hosted.close(); if (own) rmSync(build, { recursive: true, force: true }); }
