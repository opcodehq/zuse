// The built web app in headless Chromium, on a fixture person's engine of the loopback real stack
// (scripts/acceptance/team-live): a real cloud chat is started, opened from the sidebar, a message is typed and sent in
// the composer and the computer's reply is read off the screen.
//
//   ZUSE_WEB_OUT=<folder> node node_modules/vite/bin/vite.js build      (the web app)
//   python3 e2e/real-stack/engine.py alice <folder>                      (Alice's engine, serving it)
//   ZUSE_REAL_STACK=$ZUSE_TEAM_LIVE_STATE node e2e/real-stack/cloud-chat.mjs
//
// ZUSE_PREVIEW_OUT sets where the screenshots go. This is a headless, scripted-model run: it is not the real-app
// walk-through on staging.
import assert from "node:assert/strict";
import { mkdirSync, readFileSync } from "node:fs";
import { openBrowser } from "../harness.mjs";

const stack = process.env.ZUSE_REAL_STACK;
if (!stack) { console.error("Set ZUSE_REAL_STACK to the loopback stack's state folder."); process.exit(2); }
const person = process.env.ZUSE_REAL_PERSON ?? "alice";
const { origin, browserToken } = JSON.parse(readFileSync(`${stack}/clients.json`, "utf8"))[person];
const out = process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../../artifacts/real-stack-cloud-chat", import.meta.url).pathname;
mkdirSync(out, { recursive: true });

const has = text => `document.body.innerText.includes(${JSON.stringify(text)})`;
/** The page and the computers' frames inside it: a cloud chat is shown by its computer's own frame. */
const everywhere = "[document, ...[...document.querySelectorAll('iframe')].map(frame => frame.contentDocument).filter(Boolean)]";
/** The document showing a composer and `text`. */
const chat = text => `${everywhere}.find(view => view.querySelector(".cmp-input") && view.body.innerText.includes(${JSON.stringify(text)}))`;
/** The sidebar's row that reads `text`. */
const row = text => `[...document.querySelectorAll("a,button,[role=treeitem],[role=button],[role=link],li")].filter(item => item.offsetParent && item.innerText.includes(${JSON.stringify(text)})).at(-1)`;
const step = async (name, run) => { await run(); console.log(`ok  ${name}`); };
const page = await openBrowser(`${origin}/#token=${encodeURIComponent(browserToken)}`, { width: 1280, height: 860 });
// What the page and its frames ask about messages, and what they are told, for the report of a failed walk.
const traffic = [];
const asked = new Map();
const methods = new Map();
await page.call("Network.enable");
page.on("Network.webSocketFrameSent", ({ response }) => {
  try {
    const frame = JSON.parse(response.payloadData);
    const inner = frame.method === "CloudRpc" ? frame.params : frame;
    methods.set(inner.method, (methods.get(inner.method) ?? 0) + 1);
    if (!/Message|Queue|Transcript|Chats|Session/.test(inner.method)) return;
    asked.set(frame.id, inner.method);
    traffic.push(`> ${frame.id} ${inner.method} ${JSON.stringify({ sessionId: inner.params?.sessionId, chatId: inner.params?.chatId, since: inner.params?.since, messageId: inner.params?.submit?.messageId ?? inner.params?.messageId })}`);
  } catch { /* Not a request. */ }
});
page.on("Network.webSocketFrameReceived", ({ response }) => {
  for (const line of response.opcode === 1 ? response.payloadData.split("\n") : []) {
    try { const frame = JSON.parse(line); if (asked.has(frame.id)) traffic.push(`< ${frame.id} ${asked.get(frame.id)} ${line.slice(0, 700)}`); } catch { /* Not a reply. */ }
  }
});
const word = `w${Date.now().toString(36)}`;
const shot = async name => { await new Promise(done => setTimeout(done, 300)); await page.screenshot(`${out}/${name}.png`); };
/** One call on a socket of the page's own, as the signed-in owner. */
const ask = (method, params) => page.eval(`new Promise((resolve, reject) => {
  const socket = new WebSocket(location.origin.replace(/^http/, "ws") + "/api/rpc");
  socket.onopen = () => socket.send(JSON.stringify({ id: 1, method: ${JSON.stringify(method)}, params: ${JSON.stringify(params)} }));
  socket.onerror = () => reject(new Error("the engine's socket did not open"));
  socket.onmessage = event => {
    for (const line of String(event.data).split("\\n")) {
      if (!line.trim()) continue;
      const frame = JSON.parse(line);
      if (frame.id !== 1) continue;
      socket.close();
      if (frame.err !== undefined) reject(new Error(frame.err)); else resolve(frame.ok ?? frame.item);
    }
  };
})`);
let who;
let workspaceId;
let started;
try {
  await step("the app opens signed in on the engine", async () => {
    await page.waitFor("!location.hash.includes('token=')", 30000);
    const account = await ask("CloudAccountStatus", {});
    assert.ok(account.user?.id, "the engine is not signed in");
    who = { expectedAccountId: account.user.id, expectedOrganizationId: account.orgId ?? null };
    await shot("01-home");
  });
  await step("a cloud chat is started", async () => {
    const context = await ask("CloudContext", who);
    const agent = context.agentCatalog.providers[0];
    const paying = (await ask("CloudAgentConnections", who)).data.connections.find(row => row.state === "connected");
    const reply = await ask("CloudCreate", {
      ...who, projectId: context.projects[0].projectId, providerId: context.computerCapabilities.defaultProvider, baseRef: "main", initialMessageDelivery: "server-admitted-v2",
      agentConnectionId: paying.connectionId, agent: agent.id, model: agent.defaultModel, runtimeMode: "persistent", idempotencyKey: crypto.randomUUID(), firstMessage: `single word: ${word}`,
    });
    started = reply.workspace.workspace ?? reply.workspace;
    workspaceId = started.workspaceId;
    assert.ok(workspaceId);
  });
  await step("the chat opens from the sidebar and shows the first message's reply", async () => {
    await page.waitFor(row(`single word: ${word}`), 60000);
    await page.eval(`${row(`single word: ${word}`)}.click()`);
    await page.waitFor(`!!${chat(`${word} (answered by`)}`, 60000);
    await shot("02-first-reply");
  });
  await step("a message typed in the composer is sent and answered on screen", async () => {
    await page.eval(`(() => { const input = ${chat(`${word} (answered by`)}.querySelector(".cmp-input"); input.ownerDocument.defaultView.focus(); input.focus(); })()`);
    await page.type("single word: bravo");
    await page.waitFor(`${chat(`${word} (answered by`)}.querySelector(".cmp-input").value.includes("single word: bravo")`);
    await page.key("Enter");
    await page.waitFor(`!!${chat("bravo (answered by")}`, 120000);
    await page.waitFor(`${everywhere}.every(view => Object.keys(view.defaultView.localStorage).filter(key => key.startsWith("zuse.web.outbox.")).length === 0)`);
    // It went the one way a cloud message goes, named by the conversation's session.
    const sent = traffic.filter(line => line.includes(" SubmitMessage ") && line.startsWith(">"));
    assert.equal(sent.length, 1, `one submit, saw ${JSON.stringify(sent)}`);
    assert.ok(sent[0].includes(`"sessionId":"${started.initialSessionId}"`), sent[0]);
    assert.ok(traffic.some(line => line.startsWith(">") && line.includes(" ReadMessages ") && line.includes(`"sessionId":"${started.initialSessionId}"`)), "the page read the conversation's records");
    await shot("03-second-reply");
  });
  console.log(`Screenshots are in ${out}. Errors the page logged: ${JSON.stringify(page.errors.slice(0, 10))}`);
} catch (error) {
  await page.screenshot(`${out}/failed.png`).catch(() => {});
  console.error(`On screen: ${String(await page.eval(`${everywhere}.map(view => view.location.pathname + view.location.search + "\\n" + view.body.innerText).join("\\n----\\n")`).catch(() => "")).slice(0, 2500)}`);
  // What the server says of the conversation, under each of the chat's two names.
  for (const sessionId of started ? [started.initialSessionId, started.chatId] : []) {
    const read = await ask("ReadMessages", { ...who, workspaceId, sessionId }).then(body => body.records.map(record => `${record.messageId} ${record.state} ${record.heldReason ?? ""}`), error => `error: ${error.message}`);
    console.error(`ReadMessages ${sessionId}: ${JSON.stringify(read)}`);
  }
  console.error(`Message calls of the page:\n${traffic.slice(-40).join("\n")}\nEvery call: ${JSON.stringify([...methods])}`);
  console.error(`Errors the page logged: ${JSON.stringify(page.errors.slice(0, 10))}`);
  throw error;
} finally { await page.close?.(); }
