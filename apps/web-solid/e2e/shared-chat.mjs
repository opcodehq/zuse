// Opens a chat link in a browser against a stand-in relay: live messages, the kept copy, a lost connection, stopped.
// Run: node e2e/shared-chat.mjs   (ZUSE_PREVIEW_OUT sets the folder)
import { createServer } from "vite";
import { WebSocketServer } from "ws";
import assert from "node:assert/strict";
import { hkdfSync, createCipheriv, randomBytes } from "node:crypto";
import { mkdirSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { openBrowser } from "./harness.mjs";
import { startHosted } from "./hosted-stand-in.mjs";

const root = new URL("..", import.meta.url).pathname;
const out = process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/shared-chat", import.meta.url).pathname;
mkdirSync(out, { recursive: true });

const SHARE = "0e6b1a52-54cf-4a43-b6bd-2f5a0f3c9d11";
const secret = randomBytes(32);
const derive = info => Buffer.from(hkdfSync("sha256", secret, "", info, 32));
const token = derive("zuse shared chat: view token v1").toString("base64url");
const key = derive("zuse shared chat: content key v1");
/** Seals a frame the way crates/engine/src/shared_chats/seal.rs does. */
function seal(kind, stream, seq, body) {
  const header = Buffer.alloc(17);
  header[0] = kind;
  header.fill(stream, 1, 9);
  header.writeBigUInt64BE(BigInt(seq), 9);
  const nonce = randomBytes(12);
  const cipher = createCipheriv("aes-256-gcm", key, nonce);
  cipher.setAAD(Buffer.concat([Buffer.from(SHARE.replaceAll("-", ""), "hex"), header]));
  return Buffer.concat([header, nonce, cipher.update(gzipSync(JSON.stringify(body))), cipher.final(), cipher.getAuthTag()]);
}

const relay = new WebSocketServer({ host: "127.0.0.1", port: 0, handleProtocols: () => "zuse.shared-chat.v1" });
await new Promise(done => relay.once("listening", done));
const hellos = [];
let viewer = null;
/** What the relay does with whoever hasn't said their name, or turns someone away. */
const refuse = async message => { await until("someone to turn away", () => viewer && hellos.length); say(message); return hellos.pop(); };
relay.on("connection", socket => {
  viewer = null;
  socket.once("message", data => { hellos.push(JSON.parse(data.toString())); viewer = socket; });
});
const cloud = await startHosted(root, { latency: 0 });
cloud.world.signedIn = false;
// Built the way code.zuse.sh is.
process.env.VITE_ZUSE_HOSTED = "1";
const server = await createServer({
  root, configFile: `${root}/vite.config.ts`, logLevel: "error",
  // What cloudflare/worker.js does.
  plugins: [{ name: "links", configureServer(vite) { vite.middlewares.use((request, _, next) => { if (request.url.startsWith("/j/")) request.url = "/share.html"; else if (request.url.startsWith("/app/")) request.url = "/index.html"; next(); }); } }],
  server: { host: "127.0.0.1", port: 0, hmr: false, watch: null, proxy: { "/v1": { target: `ws://127.0.0.1:${relay.address().port}`, ws: true }, "/api": { target: cloud.origin, ws: true } } },
});
await server.listen();
const until = async (what, check) => {
  for (let n = 0; n < 200; n++) { if (check()) return; await new Promise(done => setTimeout(done, 50)); }
  throw new Error(`Timed out: ${what}`);
};
const has = text => `document.body.innerText.includes(${JSON.stringify(text)})`;
/** Not anywhere on the page: a message can say it too. */
const live = `document.querySelector(".shared-chat-state")?.textContent === "Live"`;
const say = message => viewer.send(JSON.stringify(message));
const entry = (id, role, parts, status = "complete") => ({ id, role, parts, createdAt: Date.now(), deviceId: "", status });
/** In pieces, the way the relay sends every frame. */
const send = frame => { for (let at = 0; at < frame.length; at += 65536) viewer.send(Buffer.concat([Buffer.from([at + 65536 < frame.length ? 1 : 0]), frame.subarray(at, at + 65536)])); };
const text = (id, value) => ({ kind: "text", id, text: value });
const pages = [];
const open = async (address, size) => { const page = await openBrowser(address, size); pages.push(page); return page; };
try {
  const base = `http://127.0.0.1:${server.httpServer.address().port}`;
  const link = `${base}/j/${SHARE}#${secret.toString("base64url")}`;
  const page = await open(link, { width: 1100, height: 760 });
  assert.deepEqual(await refuse({ type: "name" }), { token }, "only the token leaves the page");
  await page.waitFor(has("Someone shared a chat with you"));
  await page.screenshot(`${out}/name.png`);
  const join = async (tab, name) => {
    viewer = null;
    await tab.eval(`(() => { const field = document.querySelector("#viewer-name"); field.value = ${JSON.stringify(name)}; field.dispatchEvent(new Event("input", { bubbles: true })); })()`);
    await tab.eval(`setTimeout(() => document.querySelector(".shared-chat-notice form").requestSubmit(), 50)`);
    await until("a name", () => viewer && hellos.length);
  };
  await join(page, " Ada ");
  assert.deepEqual(hellos.pop(), { token, name: "Ada" });

  say({ type: "state", online: true, current: false });
  const chat = { title: "Fix the login redirect", agent: "codex" };
  // Large and hard to compress, so it takes more than one piece.
  const long = entry("long", "user", [text("t", randomBytes(90_000).toString("base64"))]);
  const history = [
    entry("ask", "user", [text("t", "Signing in sends people to the wrong page. Can you fix it?")]),
    entry("work", "assistant", [
      text("t", "The redirect drops the page they came from."),
      { kind: "tool", id: "read", call: { kind: "readFile", path: "~/app/src/login.ts" }, resolved: true },
      { kind: "tool", id: "run", call: { kind: "exec", command: "npm test" }, resolved: true },
      text("u", "I'm keeping it in the"),
    ], "streaming"),
  ];
  send(seal(1, 7, 1, { chat, reset: [long, ...history] }));
  await page.waitFor(has("Signing in sends people"));
  await page.waitFor(has("Fix the login redirect"));
  assert.equal(await page.eval(live), false, "nothing says yet that this is how the chat is now");
  say({ type: "state", online: true, current: true });
  await page.waitFor(live);
  send(seal(2, 7, 2, { append: [{ entry: "work", part: "u", text: " session now.", len: 34 }], count: 3 }));
  await page.waitFor(has("I'm keeping it in the session now."));
  await page.screenshot(`${out}/live.png`);
  for (const action of ["textarea:not(#own-prompt)", "[aria-label='Fork chat']", "[aria-label='Copy prompt link']", "[aria-label='Send message']"]) assert.equal(await page.eval(`document.querySelectorAll(${JSON.stringify(action)}).length`), 0, action);
  await page.waitFor("!!document.querySelector('.t-working')");
  say({ type: "state", online: false, current: false });
  await page.waitFor("!document.querySelector('.t-working')");
  // The computer is back, but nothing says yet that this is how the chat is now.
  say({ type: "state", online: true, current: false });
  await page.waitFor(has("Catching up"));
  assert.equal(await page.eval("!!document.querySelector('.t-working')"), false, "nobody is known to be working");
  say({ type: "state", online: true, current: true });
  await page.waitFor("!!document.querySelector('.t-working')");
  console.log("ok  the chat shows live, and there is nothing to write with");

  viewer.terminate();
  await page.waitFor(has("Reconnecting"));
  await until("a second connection", () => viewer && hellos.length);
  assert.deepEqual(hellos.pop().have, { stream: "07".repeat(8), seq: 2 }, "a reconnect asks only for the rest");
  say({ type: "state", online: true, current: true });
  // A change went missing: the page must not show a chat with a hole in it.
  send(seal(2, 7, 9, { append: [{ entry: "work", part: "u", text: "!", len: 35 }], count: 2 }));
  await until("the page to start over", () => viewer && hellos.length);
  assert.equal(hellos.pop().have, undefined);
  history[1] = entry("work", "assistant", [text("u", "Done. People land where they started.")]);
  send(seal(1, 8, 1, { chat, cut: true, reset: history }));
  say({ type: "state", online: false, current: false, asOf: Date.UTC(2026, 11, 28, 9) });
  await page.waitFor(has("People land where they started"));
  await page.waitFor(`document.querySelector(".shared-chat-own .cmp-tray")?.textContent.includes("This chat's computer is offline")`);
  await page.waitFor(has("earliest messages aren't shown"));
  await page.screenshot(`${out}/offline.png`);
  console.log("ok  a lost connection continues, and an offline computer shows the kept copy");

  history.push(entry("q", "assistant", [{ kind: "input", id: "i", requestId: "", questions: [{ id: "q", header: "Choice", question: "Keep the old page too?", options: ["Yes", "No"] }], resolved: false }]));
  send(seal(1, 8, 2, { chat, reset: history }));
  await page.waitFor(has("Keep the old page too?"));
  console.log("ok  an open question is shown, without a way to answer");

  say({ type: "ended" });
  await page.waitFor(has("This link doesn't work"));
  assert.equal(await page.eval(has("People land where they started")), false, "a stopped chat is gone from the page");
  await page.screenshot(`${out}/ended.png`);
  await new Promise(done => setTimeout(done, 1500));
  assert.equal(hellos.length, 0, "a stopped link isn't asked for again");
  console.log("ok  a stopped link shows nothing");

  const own = await page.eval(`(() => { const field = document.querySelector("#own-prompt"); return field === null; })()`);
  assert.ok(own, "nothing to write in once the chat is gone");

  const phone = await open(link, { width: 500, height: 800 });
  await refuse({ type: "notInvited", email: "eve@example.com" });
  await phone.waitFor(has("You're signed in as eve@example.com"));
  await phone.screenshot(`${out}/not-invited.png`);
  viewer = null;
  await phone.eval("location.reload()");
  await refuse({ type: "expired" });
  await phone.waitFor(has("This link has run out"));
  viewer = null;
  await phone.eval(`document.querySelector(".shared-chat-choices button").click()`);
  await refuse({ type: "name" });
  await phone.waitFor("!!document.querySelector('#viewer-name')");
  await join(phone, "Ada");
  hellos.length = 0;
  say({ type: "state", online: true, current: true });
  send(seal(1, 8, 1, { chat, reset: history }));
  await phone.waitFor(has("People land where they started"));
  assert.ok(await phone.eval("document.documentElement.scrollWidth <= innerWidth"));
  await phone.screenshot(`${out}/phone.png`);
  console.log("ok  it fits a small screen");

  await phone.eval(`window.open = address => { window.opened = address; }; (() => { const field = document.querySelector("#own-prompt"); field.value = "Build a shop"; field.dispatchEvent(new Event("input", { bubbles: true })); })()`);
  await phone.eval(`setTimeout(() => document.querySelector(".shared-chat-own .cmp-send").click(), 50)`);
  await phone.waitFor("window.opened === '/app/#new?prompt=Build%20a%20shop'");
  console.log("ok  whoever watches can start a chat of their own");

  // Signing in happens in the app, and leads back to the chat.
  const guest = await open(link, { width: 1100, height: 760 });
  await refuse({ type: "signIn" });
  await guest.waitFor(has("Sign in to watch this chat"));
  await guest.screenshot(`${out}/sign-in.png`);
  await guest.eval(`setTimeout(() => document.querySelector(".shared-chat-choices button").click(), 50)`);
  await until("the sign-in page", () => cloud.world.askedToSignIn);
  viewer = null;
  await guest.goto(`${base}/app/?code=c&state=s`);
  await until("the chat again", () => viewer && hellos.length);
  assert.equal(await guest.eval("location.pathname + location.hash"), link.slice(base.length));
  assert.equal(await guest.eval("sessionStorage.getItem('zuse.sharedChat.return')"), null);
  console.log("ok  signing in leads back to the chat");

  // A browser that was signed in before opens the app on the account it remembers.
  // The server takes a moment to say that nobody is signed in there anymore.
  Object.assign(cloud.world, { signedIn: false, askedToSignIn: false, latency: 400 });
  viewer = null;
  const returning = await open(link, { width: 1100, height: 760 });
  await refuse({ type: "signIn" });
  await returning.waitFor(has("Sign in to watch this chat"));
  await returning.eval(`localStorage.setItem("zuse.web.start.v1", JSON.stringify({ account: { user: { id: "user_1", name: "Ada", email: "ada@acme.dev" }, orgId: null }, team: [], lists: {} }))`);
  viewer = null;
  hellos.length = 0;
  await returning.eval(`setTimeout(() => document.querySelector(".shared-chat-choices button").click(), 50)`);
  await until("the app to decide", () => cloud.world.askedToSignIn || hellos.length);
  assert.equal(hellos.length, 0, "it doesn't go back before anyone signed in");
  await returning.goto(`${base}/app/?code=c&state=s`);
  await until("the chat again", () => viewer && hellos.length);
  assert.equal(await returning.eval("location.pathname + location.hash"), link.slice(base.length));
  console.log("ok  a remembered account that is signed out has to sign in again");
} finally {
  for (const page of pages) await page.close?.();
  await server.close();
  await cloud.close();
  relay.close();
}
process.exit(0);
