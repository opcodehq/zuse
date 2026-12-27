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
const open = n => page.eval(`[...document.querySelectorAll('.sb-row-open')].find(item => item.querySelector('.sb-row-title')?.innerText.trim() === 'Chat number ${n}').click()`);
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
const LOADERS = /Connecting to|Authentication|Reconnecting|Loading your account|Starting computer|Paused|not connected/;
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
  await step("a sleeping computer's chat lists its models, and the next message runs with the one picked", async () => {
    const click = selector => page.eval(`${frame}.contentDocument.querySelector(${JSON.stringify(selector)}).click()`);
    hosted.world.offers = { offers: [] };
    await open(3);
    await within(2000, reads("Reply 11 of chat 3"), "the chat");
    await click(".cmp-model");
    await within(1500, reads("Couldn't load models."), "a list that did not come");
    const offers = [["gpt-5.5", "GPT-5.5"], ["gpt-6.1-sol", "GPT-6.1 Sol"]].map(([id, label]) => ({ id, label, reasoningLevels: ["low", "medium", "high"] }));
    hosted.world.offers = { offers: [{ id: "codex:c1", agent: "codex", name: "Codex", payer: { kind: "connection", connectionId: "c1" }, defaultModel: "gpt-5.5", models: offers }] };
    await page.eval(`[...${frame}.contentDocument.querySelectorAll('button')].find(item => item.innerText.trim() === 'Retry').click()`);
    await within(1500, inFrame("[...view.querySelectorAll('#cmp-model-list [role=option]')].some(row => row.innerText.includes('GPT-6.1 Sol'))"), "the models");
    assert.ok(!hosted.world.awake.has(3), "the computer was still asleep");
    await shot("01-models-asleep");
    await page.eval(`[...${frame}.contentDocument.querySelectorAll('#cmp-model-list [role=option]')].find(row => row.innerText.includes('GPT-6.1 Sol')).click()`);
    await page.waitFor(inFrame("view.querySelector('.cmp-model').innerText.includes('GPT-6.1 Sol')"));
    await page.eval(`(() => { const view = ${frame}.contentWindow; view.focus(); view.document.querySelector('.cmp-input').focus(); })()`);
    await page.type("Use the new one");
    await page.key("Enter");
    const sent = () => hosted.world.requests.find(row => row.method === "SubmitMessage" && row.params.submit.content.text === "Use the new one");
    for (const until = Date.now() + 5000; Date.now() < until && !sent();) await new Promise(done => setTimeout(done, 50));
    assert.equal(sent()?.params.submit.settings?.model, "gpt-6.1-sol");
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
  await step("an open page asks for nothing until something changed", async () => {
    await page.waitFor(`${frame}.contentWindow.__zuse.state.connection.kind === "connected"`, WAKE + 5000);
    await new Promise(done => setTimeout(done, 3000));
    const from = hosted.world.requests.length;
    const since = () => hosted.world.requests.slice(from).map(row => row.method);
    // Longer than the timers its lists and panels had.
    await new Promise(done => setTimeout(done, 20_000));
    assert.deepEqual(since(), []);
    hosted.rows[7].title = "Renamed elsewhere";
    hosted.changed("workspace");
    await within(1500, "document.querySelector('.app-sidebar').innerText.includes('Renamed elsewhere')", "a change made elsewhere");
    await new Promise(done => setTimeout(done, 1500));
    assert.equal(since().filter(method => method === "CloudWorkspaces").length, 1, since().join(" "));
    console.log(`    read for one change: ${since().join(" ")}`);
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
    await page.waitFor(inFrame("Object.keys(view.defaultView.__zuse.state.chats).length === 2"));
    assert.equal(await page.eval(`${frame}.contentDocument.querySelectorAll("[role=tab]").length`), 1, "the chat's one conversation is its one tab");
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
    await page.eval("[...document.querySelectorAll('button')].find(item => item.innerText.trim().startsWith('New thread')).click()");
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
    assert.equal(await page.eval("localStorage.getItem('zuse.web.start.v1')"), "signed-out");
    await shot("05-signed-out");
  });
  await step("a signed-out person sees the sign-in page before the cloud answers, and nothing before it", async () => {
    hosted.world.latency = 1500;
    await page.call("Page.addScriptToEvaluateOnNewDocument", { source: `window.shown = []; setInterval(() => { const now = document.body?.innerText.trim(); if (now && now !== window.shown.at(-1)) window.shown.push(now); }, 10);` });
    await reload();
    await within(1400, fresh("document.body.innerText.includes('Sign in to Zuse')"), "the sign-in page");
    await new Promise(done => setTimeout(done, 3500));
    assert.equal((await page.eval("window.shown")).length, 1, "one page, from the first moment on");
    await shot("06-sign-in");
  });
  await step("coming back from signing in never asks to sign in again", async () => {
    hosted.world.latency = 600;
    await page.call("Page.navigate", { url: `${hosted.origin}/app/?code=a&state=b` });
    await page.waitFor("document.body?.innerText.includes('Signing you in')", 5000);
    await shot("07-signing-in");
    await page.waitFor(listed, 15_000);
    assert.equal((await page.eval("window.shown")).some(text => text.includes("Sign in to Zuse")), false);
    await quiet();
  });
  await step("a connection that does not come up is one quiet line, with a way to try again", async () => {
    await page.eval("localStorage.setItem('zuse.web.start.v1', 'signed-out')");
    const dropping = setInterval(() => hosted.drop(), 100);
    await reload();
    await page.waitFor(fresh("document.body.innerText.includes(\"Can't reach Zuse\")"), 15_000);
    clearInterval(dropping);
    await shot("08-unreachable");
    await page.waitFor("window.__zuse.state.connection.kind === 'connected'", 20_000);
    await page.waitFor("!document.body.innerText.includes(\"Can't reach Zuse\")");
  });
  assert.deepEqual([...new Set(page.errors)], [], "the page reported errors");
} catch (error) {
  await page.screenshot(`${out}/failed.png`).catch(() => {});
  console.error(`On screen: ${await page.eval(`document.body.innerText + "\\n----\\n" + (${frame}?.contentDocument?.body?.innerText ?? "")`).catch(() => "")}\nErrors: ${JSON.stringify(page.errors.slice(0, 5))}`);
  throw error;
} finally { await page.close(); await hosted.close(); if (own) rmSync(build, { recursive: true, force: true }); }
