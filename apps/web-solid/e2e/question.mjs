// Clicks through an agent's questions in an open cloud chat, over stand-in replies, checking the answers that are sent.
// Run: node e2e/question.mjs [dark|light]   (ZUSE_PREVIEW_OUT sets the folder)
import { createServer } from "vite";
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const out = process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/question", import.meta.url).pathname;
const theme = process.argv[2] === "light" ? "light" : "dark";
mkdirSync(out, { recursive: true });
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, logLevel: "error", server: { host: "127.0.0.1", port: 0, hmr: false, watch: null } });
await server.listen();
let page;
const has = text => `document.body.innerText.includes(${JSON.stringify(text)})`;
const button = label => `[...document.querySelectorAll('button')].filter(b => b.offsetParent).find(b => b.textContent.trim() === ${JSON.stringify(label)})`;
const press = async label => { await page.waitFor(`(() => { const b = ${button(label)}; return !!b && !b.disabled; })()`); await page.eval(`${button(label)}.click()`); };
try {
  const base = `http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity`;
  const chat = encodeURIComponent(JSON.stringify({ workspaceId: "ws1", accountId: "user_ada", organizationId: "org_acme" }));
  page = await openBrowser(`${base}/cloud-chat.html?computer-frame=task-ws1#cloud=${chat}`, { width: 1280, height: 860 });
  await page.waitFor("!!window.chat && !!document.querySelector('.cmp-input')", 60000);
  await page.waitFor(has("I fixed the sum"));
  // Every built-in agent marks its questions multiline.
  const ask = (requestId, ...questions) => page.eval(`chat.transcript({ reset: [{ id: 'ask', role: 'assistant', parts: [{ kind: 'input', id: 'i', requestId: '${requestId}', questions: ${JSON.stringify(questions.map((question, ix) => ({ id: `q${ix}`, header: "Choice", multiline: true, ...question })))}, resolved: false }], createdAt: 1, deviceId: 'box', status: 'streaming' }] })`);
  const click = label => page.eval(`[...document.querySelectorAll('.t-option')].find(o => o.querySelector('.t-option-label')?.textContent === ${JSON.stringify(label)}).click()`);
  const answers = `chat.asked('QueueCommand').filter(call => call.command.kind === 'respondInput').map(call => call.command)`;
  const answered = async requestId => {
    await page.waitFor(`${answers}.some(command => command.requestId === '${requestId}')`);
    const sent = (await page.eval(answers)).filter(command => command.requestId === requestId);
    assert.equal(sent.length, 1);
    return sent[0].answers;
  };
  const blocked = label => page.eval(`${button(label)}.disabled`);
  const first = { question: "Which readers move first?", options: ["Legacy CSV", "JSON API"] };

  await ask("one", first);
  await page.waitFor(has(first.question));
  await page.screenshot(`${out}/question.png`);
  await click("JSON API");
  assert.deepEqual(await answered("one"), [{ questionId: "q0", labels: ["JSON API"] }]);
  console.log("ok  a click on an option sends that option");

  await ask("two", first, { question: "And after that?", options: ["Stop", "Carry on"] });
  await page.waitFor(has("1 of 2"));
  await click("Legacy CSV");
  await page.waitFor(has("And after that?"));
  // Nothing typed and nothing picked: there is no answer to send.
  assert.equal(await blocked("Submit answer"), true);
  await click("Carry on");
  assert.deepEqual(await answered("two"), [{ questionId: "q0", labels: ["Legacy CSV"] }, { questionId: "q1", labels: ["Carry on"] }]);
  console.log("ok  two questions in a row take one click each");

  await ask("many", { ...first, multiSelect: true });
  await page.waitFor(has("Choose all that apply"));
  await click("Legacy CSV");
  await click("JSON API");
  await page.waitFor("document.querySelectorAll('.t-option[data-picked]').length === 2");
  await press("Submit answer");
  assert.deepEqual(await answered("many"), [{ questionId: "q0", labels: ["Legacy CSV", "JSON API"] }]);
  console.log("ok  several picked options are sent together");

  await ask("many-typed", { ...first, multiSelect: true });
  await page.waitFor("!!document.querySelector('.t-question-input') && !document.querySelector('.t-option[data-picked]')");
  await click("Legacy CSV");
  await page.eval("document.querySelector('.t-question-input').focus()");
  await page.type(" and XML");
  await press("Submit answer");
  assert.deepEqual(await answered("many-typed"), [{ questionId: "q0", labels: ["Legacy CSV", " and XML"] }]);
  console.log("ok  typed text is sent along with the ticked options");

  await ask("typed", first);
  await page.waitFor("!!document.querySelector('.t-question-input')");
  await page.eval("document.querySelector('.t-question-input').focus()");
  await page.type("  Neither ");
  await click("JSON API");
  await press("Submit answer");
  assert.deepEqual(await answered("typed"), [{ questionId: "q0", labels: ["  Neither "] }]);
  console.log("ok  typed text wins over a single choice, exactly as typed");

  const reach = label => ({ label, chatLabel: `Always allow in this chat: ${label}`, projectLabel: `Always allow in project: ${label}` });
  const approval = choices => ({
    header: "Approve Bash", question: "Allow this action?",
    options: ["Yes", "No", ...choices.flatMap(choice => [choice.chatLabel, choice.projectLabel])],
    approvalPrompt: { persistentAllowed: true, action: { kind: "command", command: "git show HEAD:src/sum.ts | sed -n 1,20p" }, allowLabel: "Yes", denyLabel: "No", choices },
  });
  const exact = { label: "Only this one", chatLabel: "Always allow in this chat", projectLabel: "Always allow in project" };
  const choices = [reach("git show, sed commands"), reach("All commands"), exact];
  const scope = "document.querySelector('.t-permission-scope > span')?.textContent";
  // What "This chat" and "Always" cover.
  const pick = async label => {
    await page.eval("document.querySelector('.t-permission-scope').focus()");
    await page.key("Enter");
    const rows = "[...document.querySelectorAll('.menu > *')]";
    await page.waitFor(`${rows}.length > 0`);
    assert.deepEqual(await page.eval(`${rows}.map(row => row.textContent.trim())`), choices.map(choice => choice.label));
    await page.screenshot(`${out}/permission-menu.png`);
    await page.eval(`(() => {
      const row = ${rows}.find(row => row.textContent.trim() === ${JSON.stringify(label)});
      for (const type of ["pointerdown", "pointerup"]) row.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }));
    })()`);
    await page.waitFor(`${scope} === ${JSON.stringify(label)}`);
  };
  await ask("kind", approval(choices));
  await page.waitFor(has("Run this command?"));
  await page.screenshot(`${out}/permission.png`);
  assert.equal(await page.eval(scope), "git show, sed commands");
  await press("Always");
  assert.deepEqual(await answered("kind"), [{ questionId: "q0", labels: ["Always allow in project: git show, sed commands"] }]);
  await ask("all", approval(choices));
  await pick("All commands");
  await press("This chat");
  assert.deepEqual(await answered("all"), [{ questionId: "q0", labels: ["Always allow in this chat: All commands"] }]);
  // An older engine names no choices.
  const older = approval([exact]);
  delete older.approvalPrompt.choices;
  await ask("older", older);
  await press("This chat");
  assert.deepEqual(await answered("older"), [{ questionId: "q0", labels: ["Always allow in this chat"] }]);
  // Nothing lasting is offered for a key or a sign-in.
  const forced = approval([]);
  forced.approvalPrompt.persistentAllowed = false;
  forced.approvalPrompt.action = { kind: "other", tool: "Read", summary: "/repo/.env" };
  forced.question = `Claude wants to use Read. Allow this action?\n\n${JSON.stringify({ file_path: "/repo/.env" })}`;
  await ask("forced", forced);
  await page.waitFor(has("Read this file?"));
  assert.equal(await page.eval("document.querySelector('.t-permission-detail').textContent"), "/repo/.env");
  assert.equal(await page.eval(`!!${button("This chat")} || !!${button("Always")} || !!${scope}`), false);
  await press("Allow once");
  assert.deepEqual(await answered("forced"), [{ questionId: "q0", labels: ["Yes"] }]);
  console.log("ok  an approval covers the kind of action that is picked, for the chat or the project");

  await page.eval(`document.documentElement.dataset.theme = '${theme}'`);
  // Gives the card files the way a person does: from the picker, the clipboard or a drag.
  const give = (how, ...names) => page.eval(`(async () => {
    const data = new DataTransfer();
    for (const name of ${JSON.stringify(names)}) {
      if (!name.endsWith('.png')) { data.items.add(new File(['spacing: 8'], name, { type: 'text/plain' })); continue; }
      const art = Object.assign(document.createElement('canvas'), { width: 320, height: 200 }), pen = art.getContext('2d');
      pen.fillStyle = '#f4f5f7'; pen.fillRect(0, 0, 320, 200);
      pen.fillStyle = '#2f6fed'; pen.fillRect(16, 16, 288, 36);
      pen.fillStyle = '#cfd6e4'; for (const [x, y] of [[16, 68], [168, 68], [16, 132], [168, 132]]) pen.fillRect(x, y, 136, 52);
      data.items.add(new File([await new Promise(done => art.toBlob(done))], name, { type: 'image/png' }));
    }
    if ('${how}' === 'pick') { const input = document.querySelector('.t-question input[type=file]'); input.files = data.files; input.dispatchEvent(new Event('change', { bubbles: true })); }
    else if ('${how}' === 'paste') document.querySelector('.t-question-input').dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
    else document.querySelector('.t-question').dispatchEvent(new DragEvent('drop', { dataTransfer: data, bubbles: true, cancelable: true }));
  })()`);
  const held = where => page.eval(`[...document.querySelectorAll('${where} .cmp-thumb')].map(tile => tile.title)`);
  const holds = (where, count) => page.waitFor(`document.querySelectorAll('${where} .cmp-thumb[data-state=ready]').length === ${count}`);
  const names = answer => (answer.attachments ?? []).map(path => path.replace(/^\/data\/uploads\/[0-9a-f]+-/, ""));
  const layout = { question: "What should the start page look like?", options: ["Cards", "A list"], takesFiles: true };
  const logo = { question: "Which logo should it use?", options: [], takesFiles: true };

  await ask("fixed", first);
  await page.waitFor(has(first.question));
  assert.equal(await page.eval("!!document.querySelector('.t-question input[type=file]')"), false);
  await give("paste", "sketch.png");
  assert.deepEqual(await held(".t-question"), []);
  console.log("ok  a question that takes no files offers none");

  await ask("files", layout, logo);
  await page.waitFor(has(layout.question));
  await page.screenshot(`${out}/files-none-${theme}.png`);
  await give("pick", "sketch.png");
  await give("paste", "notes.txt");
  await holds(".t-question", 2);
  await page.eval("document.querySelector('.t-question-input').focus()");
  await page.type("Like this sketch, with the spacing from my notes.");
  await page.waitFor(`!${button("Continue")}.disabled`);
  await page.screenshot(`${out}/files-${theme}.png`);
  await press("Continue");
  await page.waitFor(has(logo.question));
  assert.deepEqual(await held(".t-question"), []);
  assert.equal(await blocked("Submit answer"), true);
  await give("drop", "logo.png");
  await holds(".t-question", 1);
  await page.click("[aria-label='Previous question']");
  await holds(".t-question", 2);
  await press("Continue");
  await holds(".t-question", 1);
  assert.deepEqual(await held(".cmp-root"), []);
  console.log("ok  each question keeps its own files, and a file alone answers one");

  await page.eval("chat.server.fail.QueueCommand = 'The computer went away'");
  await press("Submit answer");
  await page.waitFor(has("The computer went away"));
  await page.waitFor(has(logo.question));
  await holds(".t-question", 1);
  await new Promise(settled => setTimeout(settled, 500));
  await page.screenshot(`${out}/files-failed-${theme}.png`);
  await page.click("[aria-label='Previous question']");
  await holds(".t-question", 2);
  assert.equal(await page.eval("document.querySelector('.t-question-input').value"), "Like this sketch, with the spacing from my notes.");
  await press("Continue");
  await page.eval("delete chat.server.fail.QueueCommand");
  const before = (await page.eval(answers)).length;
  await press("Submit answer");
  await page.waitFor(`${answers}.length > ${before}`);
  const [said, shown] = (await page.eval(answers)).at(-1).answers;
  assert.deepEqual([said.labels, names(said)], [["Like this sketch, with the spacing from my notes."], ["sketch.png", "notes.txt"]]);
  assert.deepEqual([shown.labels, names(shown)], [[], ["logo.png"]]);
  console.log("ok  a failed answer keeps its words and files, and goes again with them");

  await page.eval(`chat.transcript({ reset: [{ id: 'ask', role: 'assistant', parts: [{ kind: 'input', id: 'i', requestId: 'files', resolved: true, questions: ${JSON.stringify([layout, logo].map((question, ix) => ({ id: `q${ix}`, header: ["Layout", "Logo"][ix], ...question })))}, answers: ${JSON.stringify([said, shown])} }, { kind: 'text', id: 't', text: 'Thanks. I will build the cards from your sketch.' }], createdAt: 1, deviceId: 'box', status: 'complete' }] })`);
  await page.waitFor("document.querySelectorAll('.t-answer-files .t-thumb img').length === 2 && [...document.querySelectorAll('.t-answer-files .t-thumb img')].every(img => img.naturalWidth === 320)");
  assert.deepEqual(await held(".cmp-root"), []);
  await press("Show answer");
  await page.waitFor("[...document.querySelectorAll('.t-qa-answer')].map(row => row.textContent).join('|') === 'Like this sketch, with the spacing from my notes.'");
  // Opened, each answer has its own files.
  await page.waitFor("[...document.querySelectorAll('.t-qa-pair')].map(pair => pair.querySelectorAll('.t-thumb, .t-file-pill').length).join() === '2,1'");
  await page.waitFor("[...document.querySelectorAll('.t-qa .t-thumb img')].length === 2 && [...document.querySelectorAll('.t-qa .t-thumb img')].every(img => img.naturalWidth === 320)");
  await page.eval("[...document.querySelectorAll('button')].find(b => b.offsetParent && /dismiss|close/i.test(b.ariaLabel ?? '') && b.closest('[role=status],[role=alert],[class*=toast]'))?.click()");
  await page.waitFor(`!${has("The computer went away")}`);
  assert.equal(await page.eval(has("/data/uploads")), false);
  await page.screenshot(`${out}/files-answered-${theme}.png`);
  console.log("ok  the chat keeps the files with their answer");

  await ask("reload", logo);
  await page.waitFor(has(logo.question));
  await give("pick", "logo.png");
  await holds(".t-question", 1);
  await page.eval(`sessionStorage.setItem('transcript', JSON.stringify({ reset: [{ id: 'ask', role: 'assistant', parts: [{ kind: 'input', id: 'i', requestId: 'reload', questions: ${JSON.stringify([{ id: "q0", header: "Logo", ...logo }])}, resolved: false }], createdAt: 1, deviceId: 'box', status: 'streaming' }] })); window.chat = null; location.reload()`);
  await page.waitFor(`!!window.chat && ${has(logo.question)}`, 60000);
  await holds(".t-question", 1);
  assert.deepEqual(await held(".cmp-root"), []);
  await press("Submit answer");
  assert.deepEqual(names((await answered("reload"))[0]), ["logo.png"]);
  await page.eval("sessionStorage.removeItem('transcript')");
  console.log("ok  a reload keeps the files on their question");

  await ask("closed", logo);
  await page.waitFor(has(logo.question));
  await give("pick", "logo.png");
  await holds(".t-question", 1);
  await page.eval("chat.transcript({ reset: [{ id: 'gone', role: 'assistant', parts: [{ kind: 'text', id: 't', text: 'Never mind.' }], createdAt: 2, deviceId: 'box', status: 'complete' }] })");
  await holds(".cmp-root", 1);
  assert.deepEqual(await held(".cmp-root"), ["logo.png"]);
  console.log("ok  files of a question that closed move to the message box");
  await page.close();

  page = await openBrowser(`${base}/cloud-interns.html?computer-frame=task-w1#cloud=${encodeURIComponent(JSON.stringify({ workspaceId: "w1", accountId: "user_ada", organizationId: "org_acme" }))}`, { width: 1280, height: 860 });
  await page.waitFor("!!window.interns", 60000);
  await page.waitFor(has("Checkout is fixed"));
  await page.eval(`interns.ask({ kind: 'input', id: 'i', requestId: 'intern', questions: [${JSON.stringify({ id: "q0", header: "Choice", multiline: true, ...first })}], resolved: false })`);
  await page.waitFor(has("Something else"));
  assert.equal(await page.eval("document.querySelector('.t-question-input').hidden"), true);
  await page.screenshot(`${out}/intern-question.png`);
  await click("JSON API");
  const intern = "interns.requests.filter(r => r.method === 'QueueCommand').map(r => r.params.command)";
  await page.waitFor(`${intern}.length === 1`);
  assert.deepEqual((await page.eval(intern))[0].answers, [{ questionId: "q0", labels: ["JSON API"] }]);
  console.log("ok  an Intern's question offers its options first, and a click sends one");

  await page.eval(`document.documentElement.dataset.theme = '${theme}'`);
  await page.eval(`interns.ask({ kind: 'input', id: 'i', requestId: 'intern-files', questions: [${JSON.stringify({ id: "q0", header: "Layout", ...layout })}], resolved: false })`);
  await page.waitFor(has(layout.question));
  await give("drop", "sketch.png");
  await holds(".t-question", 1);
  assert.equal(await page.eval("document.querySelector('.t-question-input').hidden"), false);
  await page.waitFor("document.getAnimations().every(animation => animation.playState !== 'running' || animation.effect.getTiming().iterations === Infinity)");
  await page.screenshot(`${out}/intern-files-${theme}.png`);
  await press("Send");
  await page.waitFor(`${intern}.length === 2`);
  const [mine] = (await page.eval(intern))[1].answers;
  assert.deepEqual([mine.labels, names(mine)], [[], ["sketch.png"]]);
  console.log("ok  a file dropped on an Intern's question opens the answer and goes with it");
} catch (error) {
  await page?.screenshot(`${out}/failure.png`).catch(() => {});
  throw error;
} finally { await page?.close?.(); await server.close(); }
process.exit(0);
