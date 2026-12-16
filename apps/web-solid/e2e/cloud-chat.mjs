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
    await page.waitFor(has("Upgrade to Cloud Max"));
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
  const sent = async () => (await asked("QueueCommand")).at(-1);
  await step("a follow-up names the task's directory and keeps plan mode out", async () => {
    await write("Now the tax");
    await press("Send message");
    await page.waitFor("chat.asked('QueueCommand').length === 1");
    const { command, wake, commandId } = await sent();
    assert.deepEqual([command.kind, command.request.cwd, command.request.model, command.request.reasoning, wake], ["run", ".", "gpt-5.5", "high", "explicit-resume"]);
    assert.ok(commandId && command.messageId && !("plan" in command.request));
  });
  await step("text alone steers the running turn; a file waits for the next one", async () => {
    await page.eval("chat.live(true)");
    await write("Also check rounding");
    await press("Queue message");
    await page.waitFor("chat.asked('QueueCommand').length === 2");
    assert.equal((await sent()).command.kind, "steer");
    await attach("a.txt", 20);
    await page.waitFor("!!document.querySelector('.cmp-thumb[data-state=ready]')");
    assert.equal((await asked("UploadChunk"))[0].computer, true);
    await press("Queue message");
    await page.waitFor("chat.asked('QueueMessage').length === 1");
    assert.match((await asked("QueueMessage"))[0].attachments[0], /^\/data\/uploads\//);
  });
  await step("a changed model is never saved by itself; it goes with the message", async () => {
    await page.eval("document.querySelector('.cmp-model').click()");
    await page.waitFor(has("GPT-5.5 Mini"));
    await shot("10-chat-models");
    await page.eval("[...document.querySelectorAll('.cmp-model-row')].find(r => r.textContent.includes('GPT-5.5 Mini')).click()");
    await page.waitFor("document.querySelector('.cmp-model').getAttribute('aria-label').includes('Mini')");
    assert.equal((await asked("Mutate")).filter(call => call.op === "setChatConfig").length, 0);
    await write("Use the new model");
    await press("Queue message");
    await page.waitFor("chat.asked('QueueMessage').length === 2");
    const [, queued] = await asked("QueueMessage");
    assert.deepEqual([queued.runSelection.model, queued.holdForTurnEnd, queued.queueId === queued.commandId], ["gpt-5.5-mini", true, true]);
  });
  await step("queue changes name the row's version, and a held queue says why", async () => {
    await page.eval("(() => { Object.assign(chat.server.queue, { items: [{ id: 'q1', text: 'Then update the changelog', revision: 4 }, { id: 'q2', text: 'And open a pull request', revision: 2 }], queueError: 'cloud_task_queue_computer_asleep' }); chat.publishQueue(); })()");
    await page.waitFor(has("Waiting: sends when the computer wakes"));
    await press("Remove");
    await page.waitFor("chat.asked('RemoveQueuedMessage').length === 1");
    assert.equal((await asked("RemoveQueuedMessage"))[0].revision, 4);
    await press("Edit");
    await page.waitFor(has("Editing in composer"));
    assert.equal((await asked("BeginQueuedMessageEdit"))[0].revision, 4);
    await press("Save to queue");
    await page.waitFor("chat.asked('FinishQueuedMessageEdit').length === 1");
    assert.equal((await asked("FinishQueuedMessageEdit"))[0].revision, 4);
    await page.eval("(() => { chat.server.queue.queuePaused = true; chat.publishQueue(); })()");
    await page.waitFor(has("Queue paused"));
    await page.eval("chat.transcript({ threadGoal: { objective: 'Ship the cart fix', status: 'active' } })");
    await page.waitFor(has("Ship the cart fix"));
    await shot("11-queue");
    await press("Resume");
    await page.waitFor(`!${has("Queue paused")}`);
  });
  await step("a message the server lost can be retried, and an unreachable one keeps its identity", async () => {
    await page.eval("(() => { chat.server.queue.items = []; chat.publishQueue(); chat.server.admissions = [{ commandId: 'lost', messageId: 'gone', text: 'Now the tax', attachments: [], executionState: 'outcome-unknown', createdAt: 5 }]; chat.live(false); })()");
    await page.waitFor(has("Didn't go through"));
    await shot("12-lost");
    const before = (await asked("QueueCommand")).length;
    await press("Retry");
    await page.waitFor(`chat.asked('QueueCommand').length === ${before + 1}`);
    assert.equal((await asked("CloudTaskCommand")).filter(call => call.request.action.type === "review-unknown").length, 1);
    assert.equal((await sent()).command.request.prompt, "Now the tax");
    await page.waitFor(`!${has("Didn't go through")}`);
    await page.eval("chat.server.fail.QueueCommand = 'transport: gone'");
    await write("One more thing");
    await press("Send message");
    await page.waitFor(has("Couldn't reach the cloud"));
    await shot("13-unreachable");
    const first = (await sent()).commandId;
    await page.eval("chat.server.fail.QueueCommand = undefined");
    await press("Send message");
    await page.waitFor(`chat.asked('QueueCommand').length === ${before + 3}`);
    assert.equal((await sent()).commandId, first);
  });
  await step("a credits failure can be retried", async () => {
    await page.eval("chat.transcript({ reset: [{ id: 'u', role: 'user', parts: [{ kind: 'text', id: 't', text: 'Hi' }], createdAt: 1, deviceId: 'box' }, { id: 'e', role: 'assistant', parts: [{ kind: 'error', id: 'x', message: 'Zuse credits are temporarily unavailable. Try again.' }], createdAt: 2, deviceId: 'box', status: 'complete' }] })");
    await page.waitFor(has("Run failed"));
    await page.waitFor(`!!${button("Retry")}`);
    await shot("14-credits");
  });
  console.log(`Photographs in ${out}`);
} catch (error) {
  await page?.screenshot(`${out}/failure.png`).catch(() => {});
  console.error(await page?.eval('JSON.stringify(chat.requests.slice(-6))').catch(() => ''), page?.errors);
  throw error;
} finally { await page?.close?.(); await server.close(); }
process.exit(0);
