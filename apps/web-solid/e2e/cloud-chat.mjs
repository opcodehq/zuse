// Starts a cloud chat and talks in it, over stand-in replies, checking what is sent and photographing each state.
// Run: node e2e/cloud-chat.mjs [dark|light]   (ZUSE_PREVIEW_OUT sets the folder)
import { createServer } from "vite";
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const theme = process.argv[2] === "light" ? "light" : "dark";
const out = `${process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/cloud-chat", import.meta.url).pathname}/${theme}`;
mkdirSync(out, { recursive: true });
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, logLevel: "error", server: { host: "127.0.0.1", port: 0, hmr: false, watch: null } });
await server.listen();
const base = `http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/cloud-chat.html`;
let page;
const has = text => `document.body.innerText.includes(${JSON.stringify(text)})`;
const button = label => `[...document.querySelectorAll('button,[role=option],[role=menuitemradio]')].filter(b => b.offsetParent).find(b => b.textContent.trim() === ${JSON.stringify(label)} || b.getAttribute('aria-label') === ${JSON.stringify(label)})`;
const press = async label => { await page.waitFor(`(() => { const b = ${button(label)}; return !!b && !b.disabled; })()`); await page.eval(`${button(label)}.click()`); };
const shot = async name => { await new Promise(r => setTimeout(r, 300)); await page.screenshot(`${out}/${name}.png`); };
const write = async text => { await page.eval("document.querySelector('.cmp-input').focus()"); await page.type(text); await page.waitFor(`document.querySelector('.cmp-input').value.includes(${JSON.stringify(text)})`); };
const asked = method => page.eval(`chat.asked(${JSON.stringify(method)})`);
const attach = (name, size) => page.eval(`(() => { const input = document.querySelector('input[type=file]'); const data = new DataTransfer(); data.items.add(new File([new Uint8Array(${size})], ${JSON.stringify(name)})); input.files = data.files; input.dispatchEvent(new Event('change', { bubbles: true })); })()`);
const open = async hash => {
  page = await openBrowser(`${base}${hash}`, { width: 1280, height: 860 });
  await page.waitFor("!!window.chat && !!document.querySelector('.cmp-input')", 60000);
  await page.eval(`document.documentElement.dataset.theme = '${theme}'`);
};
const step = async (name, run) => { await run(); console.log(`ok  ${name}`); };
try {
  await open("");
  await step("the launch offers accounts, credits, sizes and a branch", async () => {
    await page.waitFor(`!!document.querySelector('.cmp-model')?.getAttribute('aria-label')?.includes('GPT-5.5')`);
    await page.eval("document.querySelector('.cmp-model').click()");
    await page.waitFor(has("ada@acme.dev"));
    await page.eval("[...document.querySelectorAll('button')].find(b => b.offsetParent && /^All\\b/.test(b.textContent.trim() || b.getAttribute('aria-label') || '')).click()");
    await page.waitFor(has("GLM 5"));
    await shot("01-launch-models");
    await page.eval("[...document.querySelectorAll('.cmp-model-row')].find(r => r.textContent.includes('GPT-5.5 Mini')).click()");
    await press("Computer size");
    await page.waitFor(has("8 vCPU · 32 GB"));
    await shot("02-launch-size");
    await page.eval("document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))");
    await press("Start from branch");
    await page.waitFor("!!document.querySelector('[aria-label=\"Branch name\"]')");
    await page.eval("(() => { const e = document.querySelector('[aria-label=\"Branch name\"]'); e.focus(); e.select(); })()");
    await page.type("release");
    await press("Start from release");
  });
  await step("a file waits for its chat, then uploads after the chat is accepted", async () => {
    await write("Fix the cart total");
    await attach("cart.png", 700_000);
    await page.waitFor("!!document.querySelector('.cmp-attachments')");
    await shot("03-launch-file");
    await press("Send message");
    await page.waitFor(has("Uploading cart.png"));
    await shot("04-uploading");
    await page.eval("chat.server.holdUploads = false");
    const [create] = await asked("CloudCreate");
    assert.deepEqual([create.agent, create.model, create.reasoning, create.agentConnectionId, create.sizeId, create.baseRef, create.initialMessageDelivery, create.providerId], ["codex", "gpt-5.5-mini", "medium", "c1", "default", "release", "server-admitted-v2", "boxd"]);
    assert.deepEqual(create.attachmentTransfers, []);
    assert.equal(create.pendingAttachments[0].sizeBytes, 700_000);
    await page.waitFor(`!${has("Uploading cart.png")}`);
    assert.deepEqual((await asked("CloudTaskAsset")).map(call => call.method).sort(), ["UploadChunk", "UploadChunk", "UploadCommit"]);
  });
  await step("the computer's stages and failures show", async () => {
    await page.waitFor(has("Starting computer"));
    await page.eval("Object.assign(chat.server.status, { startupPhase: 'syncing-repository' })");
    await page.waitFor(has("Syncing repository"));
    await shot("05-starting");
  });
  await step("sharing a team chat", async () => {
    await press("Share");
    await page.waitFor(has("Grace Hopper"));
    await page.eval("document.querySelector('.ct-share-search').focus()");
    await page.type("alan");
    await page.waitFor(has("Alan Turing"));
    await page.eval("document.querySelector('.ct-share-add').click()");
    await page.waitFor("document.querySelectorAll('.ct-share-select').length === 3");
    const [update] = await asked("CloudChatSharingUpdate");
    assert.deepEqual([update.expectedRevision, update.grants.map(row => row.membershipId)], [1, ["m2", "m3"]]);
    await shot("06-share");
  });
  await step("a failed start names its cause", async () => {
    await page.eval("(() => { Object.assign(chat.server.status, { state: 'failed', startupPhase: null, statusCode: 'cloud_provider_rejected', allocationRecovery: { state: 'rejected', errorCode: 'cloud_provider_rejected', retryAvailable: true, operationId: 'op1' } }); chat.chats([chat.server.status]); })()");
    await page.waitFor(has("Computer start was rejected"));
    await shot("07-failed");
    await press("Retry original start");
    await page.waitFor("chat.asked('CloudAllocationRetry').length === 1");
  });
  await page.close?.();

  await open(`?computer-frame=task-ws1#cloud=${encodeURIComponent(JSON.stringify({ workspaceId: "ws1", accountId: "user_ada", organizationId: "org_acme" }))}`);
  await page.waitFor(has("I fixed the sum"));
  const commands = async () => (await asked("CloudTaskCommand")).map(call => call.request);
  const sends = async () => (await commands()).filter(request => ["queue", "submit"].includes(request.action.type));
  const refresh = change => page.eval(`(() => { ${change}; chat.server.queue.items = []; chat.publishQueue(); chat.live(true); chat.live(false); })()`);
  const pending = "document.querySelectorAll('[data-pending]').length";
  await step("a message is shown at once, thinks while its computer sleeps, and hands over to the transcript", async () => {
    await page.eval("chat.server.held = 'computer-asleep'");
    await write("Now the tax");
    await press("Send message");
    await page.waitFor(`${pending} === 1 && !!document.querySelector('.t-working')`);
    await shot("08-asleep");
    const [request] = await sends();
    assert.deepEqual([request.action.type, request.wake, request.action.holdForTurnEnd, request.commandId === request.action.messageId], ["queue", "explicit-resume", false, true]);
    assert.deepEqual([request.action.input.text, request.action.input.runSelection.model, request.action.input.runSelection.plan], ["Now the tax", "gpt-5.5", false]);
    await page.eval(`chat.transcript({ reset: [{ id: ${JSON.stringify(request.action.messageId)}, role: 'user', parts: [{ kind: 'text', id: 't', text: 'Now the tax' }], createdAt: 1, deviceId: 'box' }] })`);
    await page.waitFor(`${pending} === 0`);
    await page.eval("(() => { chat.server.held = null; chat.server.messages = []; })()");
  });
  await step("a message written without a connection waits for one, and goes as the same message", async () => {
    await page.eval("chat.connected(false)");
    const before = (await sends()).length;
    await write("One more thing");
    await press("Send message");
    await page.waitFor(`${pending} === 1`);
    await shot("09-offline");
    assert.equal((await sends()).length, before);
    await page.eval("chat.connected(true)");
    await page.waitFor(`chat.asked('CloudTaskCommand').filter(c => c.request.action.type === 'queue').length === ${before + 1}`);
    await refresh("chat.server.messages = []");
  });
  await step("text alone joins the running turn; a file waits for the next one", async () => {
    await page.eval("chat.live(true)");
    await write("Also check rounding");
    await press("Queue message");
    await page.waitFor("chat.asked('CloudTaskCommand').some(c => c.request.action.joinTurn)");
    await attach("a.txt", 20);
    await page.waitFor("!!document.querySelector('.cmp-thumb[data-state=ready]')");
    assert.equal((await asked("UploadChunk"))[0].computer, true);
    await press("Queue message");
    await page.waitFor("chat.asked('CloudTaskCommand').some(c => c.request.action.holdForTurnEnd)");
    const last = (await sends()).at(-1);
    assert.match(last.action.input.computerFiles[0], /^\/data\/uploads\//);
    await refresh("chat.server.messages = []");
  });
  await step("a changed model is saved for everyone in the chat and goes with the message", async () => {
    await page.eval("document.querySelector('.cmp-model').click()");
    await page.waitFor(has("GPT-5.5 Mini"));
    await shot("10-chat-models");
    await page.eval("[...document.querySelectorAll('.cmp-model-row')].find(r => r.textContent.includes('GPT-5.5 Mini')).click()");
    await page.waitFor("document.querySelector('.cmp-model').getAttribute('aria-label').includes('Mini') && chat.asked('PickConversationSettings').length > 0");
    assert.equal((await asked("PickConversationSettings"))[0].pick.model.model, "gpt-5.5-mini");
    assert.equal((await asked("Mutate")).filter(call => call.op === "setChatConfig").length, 0);
    await write("Use the new model");
    await press("Send message");
    await page.waitFor(`${pending} === 1`);
    assert.equal((await sends()).at(-1).action.input.runSelection.model, "gpt-5.5-mini");
    // Somebody else in the chat picked another one.
    await refresh("chat.server.messages = []; chat.server.settings = { ...chat.server.settings, revision: 9, settings: { ...chat.server.settings.settings, model: 'gpt-5.5' } }");
    await page.waitFor("!document.querySelector('.cmp-model').getAttribute('aria-label').includes('Mini')");
  });
  const waiting = "[{ messageId: 'm1', queueId: 'q1', sessionId: 'chat1', state: 'held', heldReason: 'turn-running', attempt: 1, position: 1, acceptedAt: 1, input: { text: 'Then update the changelog', attachments: [] }, revision: 4 }]";
  await step("the queue names the row's version and says why it waits", async () => {
    await refresh(`chat.server.messages = ${waiting}`);
    await page.waitFor(has("Then update the changelog"));
    await shot("11-queue");
    await press("Edit");
    await page.waitFor(has("Editing in composer"));
    assert.equal((await asked("BeginQueuedMessageEdit"))[0].revision, 4);
    await press("Save to queue");
    await page.waitFor("chat.asked('FinishQueuedMessageEdit').length === 1");
    await press("Remove");
    await page.waitFor("chat.asked('CloudTaskCommand').some(c => c.request.action.type === 'delete')");
    const removed = (await commands()).find(request => request.action.type === "delete");
    assert.deepEqual([removed.action.queueId, removed.action.revision, removed.wake], ["q1", 4, "preserve-sleep"]);
    await page.waitFor(`!${has("Then update the changelog")}`);
    await refresh(`chat.server.messages = ${waiting.replace("turn-running", "plan-or-credits-needed")}`);
    await page.waitFor(has("needs a paid plan or credits"));
    await shot("12-held");
  });
  await step("an interrupted message offers Retry, as the same message", async () => {
    await refresh("chat.server.messages = [{ messageId: 'gone', sessionId: 'chat1', state: 'interrupted', outcomeCode: 'runtime_lost', attempt: 4, noticeOpen: true, canRetry: true, revision: 7, acceptedAt: 5, input: { text: 'Now the tax', attachments: [] } }]");
    await page.waitFor(has("Computer lost this turn"));
    await shot("13-interrupted");
    await press("Retry");
    await page.waitFor("chat.asked('CloudTaskCommand').some(c => c.request.action.type === 'retry')");
    assert.equal((await commands()).at(-1).action.messageId, "gone");
    await page.waitFor(`!${has("Computer lost this turn")}`);
    await refresh("chat.server.messages = []");
  });
  await step("a refused message comes back to the composer", async () => {
    await page.eval("chat.server.fail.CloudTaskCommand = 'capability error: cloud_task_rejected:Pick another model.'");
    await write("Refuse this");
    await press("Send message");
    await page.waitFor(`${has("Pick another model.")} && document.querySelector('.cmp-input').value === 'Refuse this'`);
    await shot("14-refused");
    await page.eval("(() => { chat.server.fail.CloudTaskCommand = undefined; const e = document.querySelector('.cmp-input'); e.focus(); e.select(); document.execCommand('delete'); })()");
  });
  await step("a server without records still takes, reviews and retries messages", async () => {
    await refresh("chat.server.records = false; chat.server.admissions = [{ commandId: 'lost', messageId: 'gone2', text: 'And the tip', attachments: [], executionState: 'outcome-unknown', createdAt: 5 }]");
    await page.waitFor(has("This message was interrupted"));
    await press("Retry");
    await page.waitFor("chat.asked('CloudTaskCommand').some(c => c.request.action.type === 'review-unknown')");
    await write("Hello again");
    await press("Send message");
    await page.waitFor("chat.asked('CloudTaskCommand').some(c => c.request.action.type === 'submit')");
    const run = (await sends()).at(-1);
    assert.deepEqual([run.action.payload.kind, run.action.payload.request.cwd, run.wake, "plan" in run.action.payload.request], ["run", ".", "explicit-resume", false]);
    await refresh("chat.server.records = true; chat.server.admissions = []");
  });
  await step("a credits failure can be retried", async () => {
    await page.eval("chat.transcript({ reset: [{ id: 'u', role: 'user', parts: [{ kind: 'text', id: 't', text: 'Hi' }], createdAt: 1, deviceId: 'box' }, { id: 'e', role: 'assistant', parts: [{ kind: 'error', id: 'x', message: 'Zuse credits are temporarily unavailable. Try again.' }], createdAt: 2, deviceId: 'box', status: 'complete' }] })");
    await page.waitFor(has("Run failed"));
    await page.waitFor(`!!${button("Retry")}`);
    await shot("15-credits");
  });
  console.log(`Photographs in ${out}`);
} catch (error) {
  await page?.screenshot(`${out}/failure.png`).catch(() => {});
  console.error(await page?.eval('JSON.stringify(chat.requests.slice(-6))').catch(() => ''), page?.errors);
  throw error;
} finally { await page?.close?.(); await server.close(); }
process.exit(0);
