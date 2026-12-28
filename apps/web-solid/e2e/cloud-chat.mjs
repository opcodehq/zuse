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
  await step("a computer that starts says nothing about it", async () => {
    const reads = (await asked("CloudWorkspace")).length;
    await page.eval("Object.assign(chat.server.status, { startupPhase: 'syncing-repository' })");
    await page.waitFor(`chat.asked("CloudWorkspace").length > ${reads + 1}`);
    assert.doesNotMatch(await page.eval("document.body.innerText"), /Starting computer|Syncing repository/);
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
  await step("the home page, with no computer open, sends what another page left unanswered", async () => {
    const left = { messageId: "left-1", conversation: "ws1/chat1", createdAt: 1, content: { text: "Left behind", attachments: [], fileRefs: [], skillRefs: [], annotations: [], asGoal: false }, settings: null, intent: "run", draft: null, pick: null, files: [] };
    const account = await page.eval("chat.account()");
    await page.eval(`localStorage.setItem(${JSON.stringify(`zuse.web.outbox.v2:${account}:org_acme`)}, ${JSON.stringify(JSON.stringify([left]))})`);
    await page.eval("location.reload()");
    await new Promise(done => setTimeout(done, 500));
    await page.waitFor("!!window.chat && chat.asked('SubmitMessage').some(c => c.submit.messageId === 'left-1' && c.workspaceId === 'ws1' && c.sessionId === 'chat1')", 60000);
    await page.waitFor("Object.keys(localStorage).filter(key => key.startsWith('zuse.web.outbox.')).length === 0");
    assert.deepEqual(await page.eval("chat.server.messages.map(item => item.input.text)"), ["Left behind"]);
  });
  await page.close?.();

  await open(`?computer-frame=task-ws1#cloud=${encodeURIComponent(JSON.stringify({ workspaceId: "ws1", accountId: "user_ada", organizationId: "org_acme" }))}`);
  await page.waitFor(has("I fixed the sum"));
  const sends = async () => (await asked("SubmitMessage")).map(call => call.submit);
  const acts = async () => (await asked("ActOnMessage")).map(call => ({ messageId: call.messageId, ...call.act }));
  const refresh = change => page.eval(`(() => { ${change}; chat.server.queue.items = []; chat.publishQueue(); chat.live(true); chat.live(false); })()`);
  const pending = "document.querySelectorAll('[data-pending]').length";
  await step("a message is shown at once, thinks while its computer sleeps, and hands over to the transcript", async () => {
    await page.eval("chat.server.held = 'computer-asleep'");
    await write("Now the tax");
    await press("Send message");
    await page.waitFor(`${pending} === 1 && !!document.querySelector('.t-working')`);
    await shot("08-asleep");
    const [submit] = await sends();
    assert.deepEqual([submit.intent, submit.content.text, submit.settings.model, submit.settings.plan], ["run", "Now the tax", "gpt-5.5", false]);
    assert.equal(await page.eval("Object.keys(localStorage).filter(key => key.startsWith('zuse.web.outbox.')).length"), 0, "answered, so nothing is left to send");
    await page.eval(`chat.transcript({ reset: [{ id: ${JSON.stringify(submit.messageId)}, role: 'user', parts: [{ kind: 'text', id: 't', text: 'Now the tax' }], createdAt: 1, deviceId: 'box' }] })`);
    await page.waitFor(`${pending} === 0`);
    await refresh("chat.server.held = null; chat.settle()");
  });
  await step("a message written without a connection waits for one, and goes as the same message", async () => {
    await page.eval("chat.connected(false)");
    const before = (await sends()).length;
    await write("One more thing");
    await press("Send message");
    await page.waitFor(`${pending} === 1`);
    await shot("09-offline");
    assert.equal((await sends()).length, before);
    const saved = await page.eval("JSON.parse(localStorage.getItem(Object.keys(localStorage).find(key => key.startsWith('zuse.web.outbox.'))))[0].messageId");
    await page.eval("chat.connected(true)");
    await page.waitFor(`chat.asked('SubmitMessage').length === ${before + 1}`);
    assert.equal((await sends()).at(-1).messageId, saved);
    await refresh("chat.settle()");
  });
  await step("text alone joins the running turn; a file waits for the next one", async () => {
    await page.eval("chat.live(true)");
    await write("Also check rounding");
    await press("Queue message");
    await page.waitFor("chat.asked('SubmitMessage').some(c => c.submit.intent === 'join-turn')");
    await attach("a.txt", 20);
    await page.waitFor("!!document.querySelector('.cmp-thumb[data-state=ready]')");
    assert.equal((await asked("UploadChunk"))[0].computer, true);
    await press("Queue message");
    await page.waitFor("chat.asked('SubmitMessage').some(c => c.submit.intent === 'queue')");
    assert.match((await sends()).at(-1).content.computerFiles[0], /^\/data\/uploads\//);
    await refresh("chat.settle()");
  });
  // The last Stop asked for: which message it names, "" for whatever runs.
  const stops = () => page.eval(`[...chat.asked('CloudTaskCommand').filter(c => c.request.action.payload?.kind === 'interrupt').map(c => c.request.action.messageId === c.request.commandId ? '' : c.request.action.messageId), ...chat.asked('QueueCommand').map(() => 'unnamed')]`);
  const stopShown = `(() => { const b = ${button("Stop")}; return b ? (b.disabled ? 'asking' : 'ready') : 'none'; })()`;
  await step("a Stop names its message and ends with its answer: the next message has a Stop of its own", async () => {
    const run = (id, change = {}) => `chat.put('${id}', ${JSON.stringify({ state: "started", startedAt: 1, input: { text: id, attachments: [] }, ...change })})`;
    await refresh(`chat.settle(); ${run("first")}`);
    await page.eval("chat.server.holdStop = true; chat.live(true)");
    await press("Stop");
    await page.waitFor(`${stopShown} === 'asking'`);
    await page.eval(`${button("Stop")}.click()`);
    await page.eval("chat.server.holdStop = false");
    // The next message runs before this page sees the chat at rest.
    await page.eval(`chat.put('first', { state: 'interrupted', outcomeCode: 'stopped' }); ${run("second", { acceptedAt: Date.now() + 1 })}`);
    await page.waitFor(`${stopShown} === 'ready'`, 5000);
    await press("Stop");
    await page.waitFor(`${stopShown} === 'ready'`);
    assert.deepEqual(await stops(), ["first", "second"], "pressed twice while it was asked, asked once");
    // An Intern's own turn has no message: that Stop is for whatever runs.
    await page.eval("chat.settle()");
    await press("Stop");
    await page.waitFor(`${stopShown} === 'ready'`);
    assert.deepEqual(await stops(), ["first", "second", ""]);
    await refresh("chat.settle()");
  });
  await step("a message stopped before its turn began leaves nothing working, and the next one works again", async () => {
    await write("Never begun");
    await press("Send message");
    await page.waitFor(`${pending} === 1 && !!document.querySelector('.t-working')`);
    const { messageId } = (await sends()).at(-1);
    await refresh(`chat.put(${JSON.stringify(messageId)}, { state: 'interrupted', outcomeCode: 'stopped', noticeOpen: true, canRetry: true })`);
    await page.waitFor(`${pending} === 0 && !document.querySelector('.t-working') && ${stopShown} === 'none' && ${has("Never begun")}`);
    await write("Begun");
    await press("Send message");
    await page.waitFor(`${pending} === 1 && !!document.querySelector('.t-working')`);
    await refresh("chat.settle()");
  });
  await step("a changed model is the composer's own until a message carries it", async () => {
    const before = (await sends()).length;
    await page.eval("document.querySelector('.cmp-model').click()");
    await page.waitFor(has("GPT-5.5 Mini"));
    await shot("10-chat-models");
    await page.eval("[...document.querySelectorAll('.cmp-model-row')].find(r => r.textContent.includes('GPT-5.5 Mini')).click()");
    await page.waitFor("document.querySelector('.cmp-model').getAttribute('aria-label').includes('Mini')");
    assert.equal(await page.eval("chat.server.settings.settings.model"), "gpt-5.5", "nobody else sees a pick");
    assert.deepEqual([(await sends()).length, (await asked("Mutate")).filter(call => call.op === "setChatConfig").length], [before, 0]);
    await write("Use the new model");
    await press("Send message");
    await page.waitFor(`${pending} === 1`);
    assert.equal((await sends()).at(-1).settings.model, "gpt-5.5-mini");
    await page.waitFor("chat.server.settings.settings.model === 'gpt-5.5-mini' && document.querySelector('.cmp-model').getAttribute('aria-label').includes('Mini')");
    // Somebody else in the chat sent a message with another one.
    await refresh("chat.settle(); chat.server.settings = { ...chat.server.settings, revision: ++chat.server.revision, settings: { ...chat.server.settings.settings, model: 'gpt-5.5' } }");
    await page.waitFor("!document.querySelector('.cmp-model').getAttribute('aria-label').includes('Mini')");
  });
  const waiting = reason => `chat.put('m1', { queueId: 'q1', state: 'held', intent: 'queue', heldReason: '${reason}', position: 1, input: { text: 'Then update the changelog', attachments: [] } })`;
  await step("a waiting message sent now joins the running turn, with a file or without, and never stops it", async () => {
    for (const [files, tip] of [[[], "Send at the next turn (this agent cannot steer mid-turn)|Steer (keep current work running)"], [["/data/uploads/shot.png"], "Send now"]]) {
      await refresh(waiting("turn-running").replace("attachments: []", `attachments: [], computerFiles: ${JSON.stringify(files)}`));
      await page.waitFor(has("Then update the changelog"));
      await page.waitFor(`document.querySelectorAll('.cmp-queue-meta[aria-label$=attachments]').length === ${files.length}`);
      const primary = "document.querySelector('.cmp-queue-action[data-primary]')";
      assert.ok(tip.split("|").includes(await page.eval(`${primary}.title`)), await page.eval(`${primary}.title`));
      const before = (await acts()).length;
      await page.eval(`${primary}.click()`);
      await page.waitFor(`chat.asked('ActOnMessage').length > ${before}`);
      assert.deepEqual((await acts()).slice(before).map(({ messageId, verb }) => ({ messageId, verb })), [{ messageId: "m1", verb: "join-turn" }]);
      await shot(files.length ? "11-send-now-file" : "11-send-now");
      await refresh("chat.settle()");
    }
  });
  await step("the queue changes a message at the version on screen and says why it waits", async () => {
    await refresh(waiting("turn-running"));
    await page.waitFor(has("Then update the changelog"));
    await shot("11-queue");
    const revision = await page.eval("chat.server.messages.find(item => item.messageId === 'm1').revision");
    await press("Edit");
    await page.waitFor(has("Editing in composer"));
    await press("Save to queue");
    await page.waitFor("chat.asked('ActOnMessage').some(c => c.act.verb === 'edit')");
    const edit = (await acts()).find(act => act.verb === "edit");
    assert.deepEqual([edit.messageId, edit.revision, edit.content.text], ["m1", revision, "Then update the changelog"]);
    await page.waitFor(`!${has("Editing in composer")}`);
    // Nothing is locked for an edit: the revision alone guards it.
    for (const lease of ["BeginQueuedMessageEdit", "RenewQueuedMessageEdit", "FinishQueuedMessageEdit"]) assert.deepEqual(await asked(lease), []);
    await press("Remove");
    await page.waitFor("chat.asked('ActOnMessage').some(c => c.act.verb === 'cancel')");
    assert.deepEqual((await acts()).at(-1), { messageId: "m1", verb: "cancel" });
    // Removed, it is gone: nothing comes back to the composer.
    await page.waitFor(`!${has("Then update the changelog")}`);
    assert.equal(await page.eval("document.querySelector('.cmp-input').value"), "");
    await refresh(waiting("plan-or-credits-needed").replace("'m1'", "'m2'").replace("'q1'", "'q2'"));
    await page.waitFor(has("A plan or more credits are needed to run this. (plan-or-credits-needed) Reference: "));
    await page.waitFor(`!!${button("Copy reference")}`);
    await shot("12-held");
    // Placed to run and held for a person: no queue row, and its reason under the message, to copy.
    await refresh("chat.settle(); chat.put('m3', { state: 'held', intent: 'run', heldReason: 'computer-needs-attention', input: { text: 'And the footer', attachments: [] } })");
    await page.waitFor(has("Waiting for you") + " && " + has("(computer-needs-attention) Reference: "));
    await page.waitFor(`!!${button("Copy reference")} && !${button("Edit")} && !${button("Remove")}`);
    await shot("12-needs-person");
  });
  await step("an interrupted message offers Retry, as the same message", async () => {
    await refresh("chat.settle(); chat.put('gone', { state: 'interrupted', outcomeCode: 'runtime_lost', attempt: 4, noticeOpen: true, canRetry: true, input: { text: 'Now the tax', attachments: [] } })");
    await page.waitFor(has("Computer lost this turn") + " && " + has("(runtime_lost) Reference: "));
    await page.waitFor(`!!${button("Copy reference")}`);
    await shot("13-interrupted");
    await press("Retry");
    await page.waitFor("chat.asked('ActOnMessage').some(c => c.act.verb === 'retry')");
    assert.deepEqual((await acts()).at(-1), { messageId: "gone", verb: "retry" });
    await page.waitFor(`!${has("Computer lost this turn")}`);
    await refresh("chat.settle()");
  });
  await step("a refused message comes back to the composer with the reason", async () => {
    await page.eval("chat.server.refuse = { reason: 'model-not-offered', code: 'cloud_task_model_not_installed' }");
    await write("Refuse this");
    await press("Send message");
    await page.waitFor(`${has("not available on this computer. (model-not-offered) Reference: ")} && document.querySelector('.cmp-input').value === 'Refuse this'`);
    await page.waitFor(`!!${button("Copy reference")}`);
    await shot("14-refused");
    assert.equal(await page.eval("Object.keys(localStorage).filter(key => key.startsWith('zuse.web.outbox.')).length"), 0);
    await page.eval("(() => { chat.server.refuse = null; const e = document.querySelector('.cmp-input'); e.focus(); e.select(); document.execCommand('delete'); })()");
  });
  await step("a cancelled message's draft keeps its file, and sending it again uploads nothing", async () => {
    // Without its computer a chat's file waits here and goes to the cloud with the message.
    await page.eval("chat.connected(false)");
    await write("With a picture");
    await attach("shot.png", 300);
    await page.waitFor("!!document.querySelector('.cmp-thumb[data-state=ready]')");
    await page.eval("chat.server.hang = true; chat.server.holdUploads = false; chat.connected(true)");
    await press("Send message");
    await page.waitFor("chat.asked('SubmitMessage').some(c => c.submit.content.text === 'With a picture')");
    const first = (await sends()).at(-1);
    const commits = (await asked("CloudTaskAsset")).filter(call => call.method === "UploadCommit").length;
    assert.equal(first.content.attachments[0].originalName, "shot.png");
    // No answer comes; after a while the person takes the message back.
    await page.waitFor(has("Still sending"), 60000);
    await page.waitFor(`!!${button("Copy reference")}`);
    await shot("15-still-sending");
    await page.eval("chat.server.hang = false");
    await press("Cancel");
    await page.waitFor("document.querySelector('.cmp-input').value === 'With a picture' && !!document.querySelector('.cmp-thumb[data-state=ready]')");
    await page.waitFor("Object.keys(localStorage).filter(key => key.startsWith('zuse.web.outbox.')).length === 0");
    assert.deepEqual(await page.eval(`[${pending}, !!document.querySelector('.t-working'), ${stopShown}]`), [0, false, "none"], "taken back, so nothing works");
    await shot("15-draft-with-file");
    await press("Send message");
    await page.waitFor(`chat.asked('SubmitMessage').some(c => c.submit.messageId !== ${JSON.stringify(first.messageId)} && c.submit.content.text === 'With a picture')`);
    const second = (await sends()).at(-1);
    assert.deepEqual(second.content.attachments, first.content.attachments, "the same file, named again");
    assert.equal((await asked("CloudTaskAsset")).filter(call => call.method === "UploadCommit").length, commits, "nothing uploaded again");
    await page.waitFor("!document.querySelector('.cmp-thumb')");
    await refresh("chat.settle()");
  });
  await step("a message outlives its tab: the page reloads mid-send and sends it once, as the same message", async () => {
    await page.eval("chat.server.hang = true");
    await write("Before the tab closed");
    await press("Send message");
    await page.waitFor("chat.asked('SubmitMessage').some(c => c.submit.content.text === 'Before the tab closed')");
    const before = (await sends()).at(-1);
    await page.eval("location.reload()");
    await new Promise(done => setTimeout(done, 500));
    await page.waitFor("!!window.chat && chat.asked('SubmitMessage').length === 1", 60000);
    assert.deepEqual((await sends())[0], before, "the same bytes after the reload");
    await page.waitFor(`${pending} === 1 && Object.keys(localStorage).filter(key => key.startsWith('zuse.web.outbox.')).length === 0`);
    assert.equal(await page.eval("chat.server.messages.length"), 1);
    await shot("15-reloaded");
    await refresh("chat.settle()");
  });
  await step("a conversation the server does not know says so instead of looking empty", async () => {
    await refresh("chat.settle(); chat.server.gone = { reason: 'conversation-unavailable', code: 'cloud_task_session_not_registered' }");
    await page.waitFor(has("(conversation-unavailable)"));
    assert.equal(await page.eval(has("Reference:")), false, "a read is about no message");
    await shot("15-unavailable");
    await refresh("chat.server.gone = null");
    await page.waitFor(`!${has("(conversation-unavailable)")}`);
  });
  await step("a waiting message an older app is editing takes every act: the act wins", async () => {
    const edited = () => refresh(`${waiting("being-edited")}; chat.put('m9', { queueId: 'q9', state: 'held', intent: 'queue', heldReason: 'turn-running', position: 2, input: { text: 'And the readme', attachments: [] } })`);
    const row = `[...document.querySelectorAll('.cmp-queue-row')].find(row => row.textContent.includes('Then update the changelog'))`;
    const last = async (verb, action) => {
      const before = (await acts()).length;
      await page.eval(action);
      await page.waitFor(`chat.asked('ActOnMessage').length > ${before}`);
      const made = (await acts()).slice(before);
      assert.deepEqual(made.map(act => [act.messageId, act.verb]), [["m1", verb]]);
    };
    await edited();
    await page.waitFor(`!!(${row})`);
    await shot("15-edited-elsewhere");
    assert.equal(await page.eval(`[...(${row}).querySelectorAll('button')].filter(b => !b.disabled).length`), 3);
    await last("join-turn", `(${row}).querySelector('[data-primary]').click()`);
    await last("move", `(${row}).querySelector('.cmp-queue-handle').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', altKey: true, bubbles: true }))`);
    await page.eval(`(${row}).querySelector('[aria-label=Edit]').click()`);
    await page.waitFor(has("Editing in composer"));
    await last("edit", `document.querySelector('[aria-label="Save to queue"]').click()`);
    await page.waitFor(`!${has("Editing in composer")}`);
    await edited();
    await page.waitFor(`!!(${row})`);
    await last("cancel", `(${row}).querySelector('[aria-label=Remove]').click()`);
    await refresh("chat.settle()");
  });
  await step("a message that ran on the chat's own model says so quietly, and the picker shows that model", async () => {
    const sentence = "That model isn't available. This message ran on the chat's current one.";
    const model = "document.querySelector('.cmp-model').getAttribute('aria-label')";
    const own = await page.eval(model);
    assert.ok(!own.includes("Mini"), own);
    // A word this app does not know says the same.
    for (const [index, word] of ["model-not-offered", "phase-of-the-moon"].entries()) {
      await refresh(`chat.settle(); chat.server.kept = '${word}'`);
      await page.eval("chat.live(true)");
      await page.eval("document.querySelector('.cmp-model').click()");
      await page.waitFor(has("GPT-5.5 Mini"));
      await page.eval("[...document.querySelectorAll('.cmp-model-row')].find(r => r.textContent.includes('GPT-5.5 Mini')).click()");
      await page.waitFor(`${model}.includes('Mini')`);
      const before = (await sends()).length;
      await write(`Steer with it ${index}`);
      await press("Queue message");
      await page.waitFor(`chat.asked('SubmitMessage').length === ${before + 1}`);
      const { messageId, settings } = (await sends()).at(-1);
      assert.equal(settings.model, "gpt-5.5-mini");
      await page.waitFor(`${model} === ${JSON.stringify(own)}`);
      await page.eval(`chat.transcript({ reset: [{ id: 'other', role: 'user', parts: [{ kind: 'text', id: 't', text: 'Another message' }], createdAt: 1, deviceId: 'box' }, { id: ${JSON.stringify(messageId)}, role: 'user', parts: [{ kind: 'text', id: 't', text: 'Steer with it ${index}' }], createdAt: 2, deviceId: 'box' }] })`);
      await page.waitFor(`document.querySelectorAll('.t-kept').length === 1`);
      assert.deepEqual(await page.eval("[...document.querySelectorAll('.t-entry')].map(entry => entry.querySelector('.t-kept')?.textContent ?? null)"), [null, sentence]);
      for (const extra of [word, "settings-kept", "Reference:"]) assert.equal(await page.eval(has(extra)), false, extra);
      assert.equal(await page.eval("document.querySelectorAll('.cmp-tray [role=alert]').length"), 0);
      await shot(`16-settings-kept-${index}`);
    }
    await refresh("chat.settle(); chat.server.kept = null");
  });
  await step("messages that ended without running stay in the chat, each with its reason, Reference and Retry", async () => {
    const lost = "(() => { const lost = (id, at, text, more) => chat.put(id, { state: 'interrupted', noticeOpen: true, canRetry: true, outcomeCode: 'runtime_lost', acceptedAt: at, input: { text, attachments: [] }, ...more });"
      + " lost('lost1', 20, 'Now the shipping', { input: { text: 'Now the shipping', attachments: [{ assetId: 'a9', mimeType: 'image/png', originalName: 'cart.png', sizeBytes: 3, sha256: 'x' }] } });"
      + " lost('lost2', 21, 'And the taxes', { state: 'failed', canRetry: false, outcomeCode: 'not_started' }); })()";
    const row = (id, role, at, text) => `{ id: '${id}', role: '${role}', parts: [{ kind: 'text', id: 't', text: '${text}' }], createdAt: ${at}, deviceId: 'box', status: 'complete' }`;
    const talk = `chat.transcript({ reset: [${row("u1", "user", 10, "Fix the total")}, ${row("r1", "assistant", 11, "Fixed.")}, ${row("u2", "user", 30, "Thanks")}, ${row("r2", "assistant", 31, "Any time.")}] })`;
    const shown = "[...document.querySelectorAll('.t-entry')].map(e => (e.querySelector('.t-bubble-text') ?? e).textContent.trim().split('\\n')[0])";
    const inOrder = `(() => { const t = document.querySelector('.t-list').innerText; const at = ['Fix the total', 'Fixed.', 'Now the shipping', 'And the taxes', 'Thanks', 'Any time.'].map(s => t.indexOf(s)); return at.every((n, i) => n >= 0 && (!i || n > at[i - 1])); })()`;
    const ended = "[...document.querySelectorAll('.t-ended')]";
    const check = async () => {
      await page.waitFor(`${ended}.length === 2`);
      assert.equal(await page.eval(inOrder), true, JSON.stringify(await page.eval(shown)));
      const said = await page.eval(`${ended}.map(e => e.innerText)`);
      assert.match(said[0], /Computer lost this turn.*\(runtime_lost\) Reference: [0-9A-Z]{8}/s);
      assert.match(said[1], /Agent didn't start.*\(not_started\) Reference: [0-9A-Z]{8}/s);
      assert.deepEqual(await page.eval(`${ended}.map(e => [...e.querySelectorAll('button')].map(b => b.textContent).join())`), ["Retry,Dismiss,Copy reference", "Dismiss,Copy reference"]);
      assert.deepEqual(await page.eval("[...document.querySelectorAll('.t-file-pill')].map(e => e.textContent.trim())"), ["cart.png"]);
      assert.equal(await page.eval("document.querySelectorAll('.cmp-tray [role=alert]').length"), 0, "the tray does not say it a second time");
    };
    await refresh(`chat.settle(); ${talk}; ${lost}`);
    await check();
    await shot("17-unrun");
    await page.eval("location.reload()");
    await new Promise(done => setTimeout(done, 500));
    await page.waitFor("!!window.chat && !!document.querySelector('.cmp-input')", 60000);
    await refresh(`${talk}; ${lost}`);
    await check();
    // Dismissed: nothing is asked any more, and what the person wrote stays.
    await page.eval(`[...${ended}[1].querySelectorAll('button')].find(b => b.textContent === 'Dismiss').click()`);
    await page.waitFor(`!${ended}[1].querySelector('button[data-act]')`);
    assert.equal(await page.eval(inOrder), true);
    assert.deepEqual((await acts()).at(-1), { messageId: "lost2", verb: "dismiss" });
    // The transcript has it after all: once.
    await page.eval(`chat.transcript({ reset: [${row("u1", "user", 10, "Fix the total")}, ${row("lost2", "user", 21, "And the taxes")}] })`);
    await page.waitFor(`${ended}.length === 1`);
    assert.equal(await page.eval("document.querySelector('.t-list').innerText.split('And the taxes').length"), 2);
    await page.eval(`[...${ended}[0].querySelectorAll('button')].find(b => b.textContent === 'Retry').click()`);
    await page.waitFor("chat.asked('ActOnMessage').at(-1)?.act.verb === 'retry'");
    assert.deepEqual((await acts()).at(-1), { messageId: "lost1", verb: "retry" });
    await page.waitFor(`${ended}.length === 0 && ${has("Now the shipping")}`);
    await refresh("chat.settle()");
  });
  await step("a worker thread's report waiting for the Intern is not the person's: no queue row, no Retry", async () => {
    const sender = (name, extra = {}) => `[Message from Zapper ${JSON.stringify({ zapperId: "z1", chatId: "w1", name, avatar: null, activity: true, ...extra })}]\\n\\n`;
    const held = (id, position, text, origin) => `chat.put('${id}', { state: 'held', intent: 'queue', heldReason: 'turn-running', position: ${position}, origin: '${origin}', input: { text: '${text}', attachments: [] } })`;
    const rows = "[...document.querySelectorAll('[data-queue-id]')].map(row => row.dataset.queueId).join()";
    await page.eval("chat.transcript({ reset: [{ id: 'u', role: 'user', parts: [{ kind: 'text', id: 't', text: 'Start the audit' }], createdAt: 1, deviceId: 'box' }] })");
    await refresh(`chat.settle(); ${held("zapper-report-4f2a-message", 0, `${sender("Audit titles")}Status: completed`, "report")}; ${held("mine", 1, "Then open a pull request", "app")}; ${held("mine too", 2, "And tell Grace", "app")}; ${held("from chat", 3, "Can you check the footer?", "chat")}`);
    await page.waitFor(has("And tell Grace"));
    assert.equal(await page.eval(rows), "mine,mine too,from chat");
    assert.equal(await page.eval(has("[Message from")), false);
    await shot("18-internal-hidden");
    await page.eval("document.querySelector('[data-queue-id=\"mine too\"] .cmp-queue-handle').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowUp', altKey: true, bubbles: true }))");
    await page.waitFor("chat.asked('ActOnMessage').at(-1)?.act.verb === 'move'");
    assert.deepEqual((({ messageId, toIndex }) => ({ messageId, toIndex }))((await acts()).at(-1)), { messageId: "mine too", toIndex: 1 });
    // It is still the first in line, so its reason is why the listed ones wait.
    await refresh(`${held("zapper-report-4f2a-message", 0, "Status", "report").replace("turn-running", "paused-by-person")}`);
    await page.waitFor(button("Resume"));
    // It failed: nobody wrote it, so nobody is asked about it.
    await refresh("chat.settle(); chat.put('zapper-report-4f2a-message', { state: 'failed', outcomeCode: 'runtime_lost', noticeOpen: true, canRetry: true })");
    await page.waitFor("document.querySelectorAll('[data-queue-id]').length === 0");
    await new Promise(done => setTimeout(done, 300));
    assert.equal(await page.eval(`!!${button("Retry")} || !!${button("Dismiss")} || ${has("Audit titles")} || ${has("Computer lost this turn")}`), false);
    await refresh("chat.settle()");
  });
  await step("another chat's message shows its name and its words, never its header", async () => {
    const from = words => JSON.stringify("[Message from Zuse chat Release notes (c-9). Reply to it with the Zuse `send_message` tool, chat c-9.]\n\n" + words);
    await page.eval(`chat.transcript({ reset: [{ id: 'from-chat', role: 'user', parts: [{ kind: 'text', id: 't', text: ${from("Is the build out?")} }], createdAt: 1, deviceId: 'box' }] })`);
    await refresh(`chat.settle(); chat.put('waits', { state: 'held', intent: 'queue', heldReason: 'turn-running', position: 0, origin: 'thread', input: { text: ${from("Then tell Grace")}, attachments: [] } })`);
    await page.waitFor(has("Then tell Grace"));
    await shot("19-from-another-chat");
    assert.equal(await page.eval("document.querySelector('.t-entry[data-role=user] .t-bubble-text').innerText.trim()"), "Is the build out?");
    assert.equal(await page.eval("document.querySelector('.zp-message-sender')?.innerText.trim()"), "Release notes");
    assert.equal(await page.eval("document.querySelector('.cmp-queue-text').innerText.trim()"), "Release notes: Then tell Grace");
    // Nor when it failed, in what the notice or the chat says about it.
    await refresh(`chat.settle(); chat.put('waits', { state: 'failed', noticeOpen: true, canRetry: true, origin: 'thread', input: { text: ${from("Then tell Grace")}, attachments: [] } })`);
    await page.waitFor(button("Retry"));
    assert.equal(await page.eval("/Message from Zuse|c-9/.test(document.body.innerHTML)"), false);
    await refresh("chat.settle()");
  });
  await step("a cloud agent's message shows as an Intern's, never its header", async () => {
    await page.eval(`chat.transcript({ reset: [{ id: 'cloud', role: 'user', parts: [{ kind: 'text', id: 't', text: '[Message from cloud workspace ws-9, session s-9.]\\n\\nCheck the footer too' }], createdAt: 1, deviceId: 'box' }] })`);
    await page.waitFor(has("Check the footer too"));
    await shot("22-cloud-agent");
    assert.equal(await page.eval("document.querySelector('.t-bubble-text').innerText.trim()"), "Check the footer too");
    assert.equal(await page.eval("document.querySelector('.zp-message-sender')?.innerText.trim()"), "Intern");
    // Its chat is on another computer, so there is nothing here to open.
    assert.equal(await page.eval("!!document.querySelector('button.zp-message-sender') || /ws-9|s-9/.test(document.querySelector('.t-entry').innerHTML)"), false);
  });
  await step("a worker thread's report is one line, never the report its Intern reads", async () => {
    const report = JSON.stringify(`[Message from Zapper ${JSON.stringify({ zapperId: "z1", chatId: "w1", name: "Audit titles", avatar: null, activity: true })}]\n\nStatus: completed\nTurn: t-1\nDelivery: d-2`);
    await page.eval(`chat.transcript({ reset: [{ id: 'u', role: 'user', parts: [{ kind: 'text', id: 't', text: 'Start the audit' }], createdAt: 1, deviceId: 'box' }, { id: 'report', role: 'user', parts: [{ kind: 'text', id: 't', text: ${report} }], createdAt: 2, deviceId: 'box' }] })`);
    await page.waitFor("document.querySelectorAll('.t-entry').length === 2");
    await shot("20-report");
    assert.equal(await page.eval("[...document.querySelectorAll('.t-entry')].at(-1).innerText.replace(/\\s+/g, ' ').trim()"), "Audit titles finished");
    assert.equal(await page.eval("/Message from Zapper|Turn: |Delivery: /.test(document.body.innerHTML)"), false);
    // Nobody typed it, so neither Retry nor the list of sent prompts puts it in the composer.
    assert.equal(await page.eval("import('/src/features/composer/send.ts').then(({ lastPrompt }) => lastPrompt())"), null);
    assert.deepEqual(await page.eval("import('/src/features/composer/Lists.tsx').then(({ sentEntries }) => sentEntries().map(entry => entry.text))"), ["Start the audit"]);
    // A thread its Intern lists goes by its name there, and opens.
    const listed = on => page.eval(`(async () => {
      const [{ setInternsEnabled }, { setState }] = await Promise.all([import('/src/core/experiments.ts'), import('/src/core/store.ts')]);
      // The setting is the signed-in person's, and this page has not read its account.
      setState(draft => { draft.accountEpoch = ${on} ? draft.epoch : -1; draft.account = ${on} ? { user: { id: 'user_ada' } } : null; draft.interns = ${on} ? [{ id: 'z1', status: 'active', coordinatorChatId: 'z1-chat', previousCoordinatorChats: [], config: { name: 'Ada', repositories: [] }, decisions: [], issues: [], workers: [{ chatId: 'w1', deviceId: 'box', spaceId: '', objective: 'Audit every page title', followups: 0 }] }] : []; });
      await Promise.resolve();
      if (${on}) setInternsEnabled(true);
    })()`);
    await listed(true);
    await page.waitFor("document.querySelector('button.t-report')");
    await shot("21-report-opens");
    assert.equal(await page.eval("document.querySelector('button.t-report').innerText"), "Audit every page title finished · Open");
    await page.eval("document.querySelector('button.t-report').click()");
    // Beside the conversation, which stays in front.
    await page.waitFor("document.querySelector('.zp-inspector .zp-page-tab[data-active]')?.innerText.includes('Audit every page title')");
    assert.equal(await page.eval("import('/src/core/view.ts').then(({ view }) => view.selectedChatId)"), "z1-chat");
    await listed(false);
    await page.eval("import('/src/core/view.ts').then(({ openChat }) => openChat('chat1'))");
    await page.waitFor("document.querySelector('.cmp-input')");
  });
  await step("a credits failure can be retried", async () => {
    await page.eval("chat.transcript({ reset: [{ id: 'u', role: 'user', parts: [{ kind: 'text', id: 't', text: 'Hi' }], createdAt: 1, deviceId: 'box' }, { id: 'e', role: 'assistant', parts: [{ kind: 'error', id: 'x', message: 'Zuse credits are temporarily unavailable. Try again.' }], createdAt: 2, deviceId: 'box', status: 'complete' }] })");
    await page.waitFor(has("Run failed"));
    await page.waitFor(`!!${button("Retry")}`);
    await shot("16-credits");
  });
  await step("a command for the person's own computer asks, runs with a Stop, and leaves nothing behind", async () => {
    const above = text => `[...document.querySelectorAll('.cmp-root button')].find(b => b.textContent.trim() === '${text}')`;
    assert.equal(await page.eval(`!!${above("Computers")}`), false);
    await page.eval("chat.server.commands.pending = [{ id: 'run1', computerName: \"Ada's Mac\", osUser: 'ada', shell: 'zsh', cwd: '/work', command: 'make test' }]");
    await page.waitFor(`!!${above("Allow once")}`, 10_000);
    await shot("22-computer-asks");
    await page.eval(`${above("Allow once")}.click()`);
    await page.waitFor(`!!${above("Stop")} && !${above("Allow once")}`);
    await shot("23-computer-runs");
    await page.eval(`${above("Stop")}.click()`);
    await page.waitFor(`!${above("Stop")} && !document.querySelector('.cmp-root').innerText.includes('make test')`);
    await shot("24-computer-done");
  });
  const pill = "document.querySelector('.cmp-model').getAttribute('aria-label')";
  const tabs = "[...document.querySelectorAll('.cmp-rail-tab')]";
  const chooseAccount = async (name, model) => {
    await page.eval("document.querySelector('.cmp-model').click()");
    await page.waitFor(`${tabs}.some(tab => tab.title.startsWith(${JSON.stringify(name)}))`);
    await page.eval(`${tabs}.find(tab => tab.title.startsWith(${JSON.stringify(name)})).click()`);
    await page.waitFor("document.querySelectorAll('.cmp-model-row').length === 1");
    await page.eval(`[...document.querySelectorAll('.cmp-model-row')].find(r => r.textContent.includes(${JSON.stringify(model)})).click()`);
  };
  await page.close();
  await open("?chatgpt");
  await step("a new chat starts on the picked ChatGPT account", async () => {
    await page.waitFor(`${pill}.includes('Work')`);
    await chooseAccount("Codex · Home", "GPT-6 Luna");
    await page.waitFor(`${pill}.includes('Home')`);
    await write("Fix the cart total");
    await press("Send message");
    await page.waitFor("chat.asked('CloudCreate').length === 1");
    const [create] = await asked("CloudCreate");
    assert.deepEqual([create.agent, create.model, create.agentConnectionId], ["codex", "chatgpt/gpt-6-luna", "connection_b"]);
  });
  await page.close();
  await open(`?chatgpt&computer-frame=task-ws1#cloud=${encodeURIComponent(JSON.stringify({ workspaceId: "ws1", accountId: "user_ada", organizationId: "org_acme" }))}`);
  await step("an open chat moves to another ChatGPT account, and credits name none", async () => {
    const settings = async () => (await asked("SubmitMessage")).at(-1).submit.settings;
    const say = async (text, count) => { await write(text); await page.key("Enter"); await page.waitFor(`chat.asked('SubmitMessage').length === ${count}`); };
    await page.waitFor(`${pill}.includes('Work')`);
    await chooseAccount("Codex · Home", "GPT-6 Luna");
    await page.waitFor(`${pill}.includes('Home')`);
    await page.eval("document.querySelector('.cmp-model').click()");
    await page.waitFor("document.querySelectorAll('.cmp-model-row[aria-selected=true]').length === 1");
    await shot("25-chatgpt-accounts");
    await page.key("Escape", "Escape", 27);
    await say("On the other account", 1);
    assert.deepEqual([(await settings()).model, (await settings()).modelOptions.zuseAgentAccount], ["chatgpt/gpt-6-luna", "connection_b"]);
    await chooseAccount("Zuse", "GLM 5");
    await page.waitFor(`${pill}.includes('GLM 5') && !${pill}.includes('Home') && !${pill}.includes('unavailable')`);
    await say("On credits", 2);
    assert.deepEqual([(await settings()).model, (await settings()).modelOptions.zuseAgentAccount], ["managed/glm-5", undefined]);
  });
  console.log(`Photographs in ${out}`);
} catch (error) {
  await page?.screenshot(`${out}/failure.png`).catch(() => {});
  console.error(await page?.eval('JSON.stringify(chat.requests.slice(-6))').catch(() => ''), page?.errors);
  throw error;
} finally { await page?.close?.(); await server.close(); }
process.exit(0);
