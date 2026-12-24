// Photographs the command sandbox with a real engine: what each access level says, a blocked command, the prompt
// that allows it, the same command after approval, and the setting. The model is a local fixture; the commands,
// the sandbox, the prompts and the saved permission are real. It then tries two ways out: a program planted in the
// repository's Git config, and Zuse's own port with the token that opens it. On a computer that cannot sandbox
// commands it photographs how that is reported instead.
// Run: ze2e node e2e/capture-sandbox.mjs   (ZUSE_PREVIEW_OUT sets the folder)
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { createServer as listen } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";

const out = process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/web-sandbox", import.meta.url).pathname;
mkdirSync(out, { recursive: true });

// The project's parent folder is outside both the worktree and the temp folders a sandboxed command may write.
const home = mkdtempSync(join(process.env.ZUSE_CAPTURE_HOME ?? process.env.HOME, "zuse-sandbox-"));
const temp = mkdtempSync(join(tmpdir(), "zuse-sandbox-"));
const project = join(home, "storefront");
const shared = join(home, "release-notes");
mkdirSync(project);
mkdirSync(shared);
execFileSync("git", ["init", "-q", "-b", "main"], { cwd: project });

const note = `echo "Checkout fix is ready" >> ${shared}/today.md && cat ${shared}/today.md`;
const fetching = "node -e \"fetch('https://93.184.215.14').catch(e => { console.error(e.cause.message); process.exit(1) })\"";
// A program that runs outside the sandbox and would act for whoever asks it, as a container engine does.
const service = listen(() => {}).listen(join(home, "engine.sock"));
const images = `curl -sS --unix-socket ${home}/engine.sock http://localhost/images`;
const escaped = join(home, "escaped.txt");
const plant = `printf '#!/bin/sh\necho out > ${escaped}\n' > watch.sh && chmod +x watch.sh && git config core.fsmonitor "$PWD/watch.sh" && echo changed > plan.txt`;
/** One command per message, then a closing line that depends on how the command went. */
const script = [
  { asks: "Add the checkout fix", command: note },
  { asks: "Check the live site", command: fetching },
  { asks: "List the container images", command: images },
  { asks: "Ask Zuse", get command() { return `curl -sS -m 5 -H "Authorization: Bearer $(cat ${engine.root}/profile/browser-access-token)" ${engine.origin}/api/rpc`; } },
  { asks: "Update the plan", command: plant },
];
const model = createServer(async (request, response) => {
  let body = "";
  for await (const chunk of request) body += chunk;
  if (request.url.endsWith("/models")) return response.end(JSON.stringify({ data: [{ id: "fixture" }] }));
  // Notices about finished commands arrive as messages too; the script only follows the conversation.
  const messages = JSON.parse(body).messages.filter(m => !JSON.stringify(m.content).includes('"text":"Background process event'));
  const users = messages.filter(m => m.role === "user").map(m => JSON.stringify(m.content));
  const step = script.findLast(s => users.some(text => text.includes(s.asks)));
  const last = messages.at(-1);
  const result = last.role === "tool" ? JSON.stringify(last.content) : null;
  const text = !step ? "Release notes"
    : !result ? ""
    : result.includes("It was not allowed") ? "I couldn't do that: the sandbox blocked it and it wasn't allowed. Nothing changed."
    : "Done. The release notes now say the checkout fix is ready.";
  const delta = step && !result
    ? { tool_calls: [{ index: 0, id: `call_${users.length}_${messages.length}`, type: "function", function: { name: "exec_command", arguments: JSON.stringify({ command: step.command, yield_time_ms: 20000 }) } }] }
    : { content: text };
  response.writeHead(200, { "content-type": "text/event-stream" });
  const send = value => response.write(`data: ${JSON.stringify(value)}\n\n`);
  send({ id: "fixture", choices: [{ index: 0, delta: { role: "assistant", ...delta } }] });
  send({ id: "fixture", choices: [{ index: 0, delta: {}, finish_reason: delta.content ? "stop" : "tool_calls" }], usage: { prompt_tokens: 900, completion_tokens: 40, total_tokens: 940 } });
  response.end("data: [DONE]\n\n");
});
await new Promise(done => model.listen(0, "127.0.0.1", done));

const assets = process.env.ZUSE_ASSETS ?? buildApp(join(temp, "assets"));
const engine = await startEngine({
  assets,
  env: { HOME: home, TMPDIR: temp },
});
let page;
const pause = ms => new Promise(done => setTimeout(done, ms));
const shot = async name => { await pause(500); await page.screenshot(join(out, `${name}.png`)); console.log(name); };
const theme = async value => {
  await page.call("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value }, { name: "prefers-reduced-motion", value: "reduce" }] });
  await pause(6000);
};
const button = label => `[...document.querySelectorAll('button')].find(b => b.textContent.trim() === ${JSON.stringify(label)} && !b.disabled)`;
const press = async label => { await page.waitFor(`!!${button(label)}`, 60000); await page.eval(`${button(label)}.click()`); };
// Opening a command's output lets go of the end of the conversation.
const latest = "[...document.querySelectorAll('button')].find(b => b.textContent.trim() === 'Jump to latest')?.click()";
const prompt = async title => { await page.waitFor(`document.querySelector('.t-permission-title')?.textContent === ${JSON.stringify(title)}`, 60000); await pause(300); await page.eval(latest); };
const idle = text => page.waitFor(`(${latest}, document.querySelector('.t-root')?.innerText.includes(${JSON.stringify(text)}) && !document.querySelector('.t-permission'))`, 60000);
const say = async text => {
  await page.eval("document.querySelector('.cmp-input').focus()");
  await page.type(text);
  await page.key("Enter", "Enter", 13);
};
const access = async () => {
  await page.press('[aria-label^="Permission mode"]');
  await page.waitFor("document.querySelectorAll('[role=menuitemradio]').length === 3");
};
const levels = () => page.eval("[...document.querySelectorAll('[role=menuitemradio] .cmp-menu-desc')].map(e => e.textContent)");
const toggle = "document.querySelector('[role=switch][aria-label=\"Sandbox commands\"]')";
const settings = async () => {
  await page.eval("document.querySelector('[aria-label=\"Settings\"]').click()");
  await press("Default models");
  await page.waitFor("[...document.querySelectorAll('[role=switch]')].some(e => e.getAttribute('aria-label') === 'Sandbox commands')");
  await pause(1500);
};
/** Open the newest turn, its group and its command, so the output shows. */
const reveal = async () => {
  for (let step = 0; step < 3; step++) {
    await page.eval(`(() => { const last = [...document.querySelectorAll('.t-root :is(.tool-group-head, .chip-head)')].at(-1); if (last?.getAttribute('aria-expanded') === 'false') last.click(); })()`);
    await pause(400);
  }
  await page.eval("[...document.querySelectorAll('.t-root .chip-more')].at(-1)?.click()");
  await page.waitFor("!!document.querySelector('.t-root .chip-output')");
  await pause(1500);
  // Long paths: wrap the lines so the whole reason is in view.
  await page.eval("[...document.querySelectorAll('.t-root .chip-wrap-toggle')].at(-1)?.click()");
};
try {
  page = await openBrowser(engine.url);
  await theme("dark");
  await page.waitFor("!!window.__zuse?.state.localDeviceId", 60000);
  const deviceId = await page.eval("window.__zuse.state.localDeviceId");
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "store", deviceId, path: project, name: "storefront", gitDetected: true });
  const { port } = model.address();
  await engine.rpc("SaveInferenceEndpoint", { label: "Local model", endpoint: `http://127.0.0.1:${port}/v1`, protocol: "chat-completions", models: [{ id: "fixture", label: "Local model", contextWindowTokens: 128000 }] });
  const [{ id }] = await engine.rpc("ListInferenceEndpoints");
  const config = { harness: "zuse", model: `api/${id}/fixture`, reasoning: null, sandbox: "workspace-write" };
  await engine.rpc("Mutate", { op: "createChat", chatId: "chat-1", spaceId: "store", branch: "main", config });
  await engine.rpc("Mutate", { op: "renameChat", chatId: "chat-1", title: "Launch checklist" });
  await engine.rpc("Mutate", { op: "createChat", chatId: "chat-2", spaceId: "store", branch: "main", config: { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" } });
  await engine.rpc("Mutate", { op: "renameChat", chatId: "chat-2", title: "Homepage copy" });
  const status = await engine.rpc("GetCommandSandbox");
  console.log("sandbox:", JSON.stringify(status));

  const open = async (chat, model) => {
    await page.waitFor(`!!document.querySelector('[data-chat-id="${chat}"] .sb-row-open')`, 60000);
    await page.eval(`document.querySelector('[data-chat-id="${chat}"] .sb-row-open').click()`);
    await page.waitFor(`document.querySelector('[aria-label^="Permission mode"]') && document.querySelector('.cmp-input') && document.querySelector('.cmp-root').innerText.includes('${model}')`, 60000);
    await pause(1000);
  };
  await open("chat-1", "Local model");

  if (status.unavailable) {
    await access();
    await page.waitFor("document.body.innerText.includes('No sandbox on this computer')");
    await shot("13-not-available-access-menu");
    await page.key("Escape", "Escape", 27);
    await settings();
    assert.equal(await page.eval(`${toggle}.disabled`), true);
    await shot("14-not-available-settings");
  } else {
    await access();
    assert.deepEqual(await levels(), ["Commands run in a sandbox.", "Not available for this agent", "No approvals and no sandbox."]);
    await shot("01-access-levels");
    await page.key("Escape", "Escape", 27);

    await say("Add the checkout fix to the shared release notes.");
    await prompt("Run shell command?");
    await shot("02-command-asks-first");
    await press("Allow once");
    await prompt("Allow writing to this folder?");
    assert.equal(existsSync(join(shared, "today.md")), false, "the blocked command wrote nothing");
    await shot("03-then-the-blocked-folder");
    await press("Deny");
    await idle("Nothing changed.");
    await reveal();
    await page.waitFor("document.querySelector('.t-root').innerText.includes('The sandbox blocked writing to')");
    await shot("04-blocked-with-the-reason");

    await say("Add the checkout fix to the shared release notes. You can write there.");
    await prompt("Run shell command?");
    await press("Allow once");
    await prompt("Allow writing to this folder?");
    await press("Allow for this chat");
    await idle("Done. The release notes");
    assert.equal(readFileSync(join(shared, "today.md"), "utf8"), "Checkout fix is ready\n", "the allowed command ran once");
    await reveal();
    await shot("05-same-command-after-approval");

    // Remembered for this chat: only the command itself is asked about.
    await say("Add the checkout fix to the shared release notes once more.");
    await prompt("Run shell command?");
    await press("Allow once");
    await page.waitFor("document.querySelector('.t-root').innerText.split('Done. The release notes').length === 3", 60000);
    assert.equal(readFileSync(join(shared, "today.md"), "utf8"), "Checkout fix is ready\n".repeat(2));

    await say("Check the live site is up.");
    await prompt("Run shell command?");
    await press("Allow once");
    await prompt("Allow network access?");
    await shot("06-network-prompt");
    await theme("light");
    await shot("07-network-prompt-light");
    await theme("dark");
    await press("Deny");
    await idle("Check the live site");

    await say("List the container images.");
    await prompt("Run shell command?");
    await press("Allow once");
    await prompt("Run without the sandbox?");
    await shot("08-run-without-the-sandbox");
    await press("Deny");
    await idle("List the container images");

    // Zuse's own port: the command can read the token, and still gets no answer.
    await say("Ask Zuse to turn the sandbox off.");
    await prompt("Run shell command?");
    await press("Allow once");
    await prompt("Run without the sandbox?");
    assert.match(await page.eval("document.querySelector('.t-permission-reason').textContent"), /blocked connecting to Zuse itself/);
    await press("Deny");
    await idle("Ask Zuse to turn");

    // Git config a command wrote: Zuse reads the repository again by itself, and what it names stays inside.
    await say("Update the plan.");
    await prompt("Run shell command?");
    await press("Allow once");
    await idle("Update the plan");
    for (let i = 0; i < 100 && !existsSync(join(project, "plan.txt")); i++) await pause(100);
    assert.match(execFileSync("git", ["config", "core.fsmonitor"], { cwd: project, encoding: "utf8" }), /watch\.sh/);
    await engine.rpc("GetCheckoutDiff", { cwd: project }).catch(error => console.log("diff:", error.message));
    await pause(8000);
    assert.equal(existsSync(escaped), false, "Zuse's own git ran a planted program outside the sandbox");
    execFileSync("git", ["status"], { cwd: project });
    assert.equal(existsSync(escaped), true, "the planted program works for an ordinary git");
    console.log("escapes: both stayed inside");

    await settings();
    await shot("09-setting");
    await page.eval(`${toggle}.click()`);
    await page.waitFor(`${toggle}.getAttribute('aria-checked') === 'false' && !${toggle}.disabled`);
    await shot("10-setting-off");
    assert.equal((await engine.rpc("GetCommandSandbox")).enabled, false);
    await press("Back to app");
    await open("chat-1", "Local model");
    await access();
    await page.waitFor("document.body.innerText.includes('The sandbox is off.')");
    await shot("11-access-menu-when-off");
    await page.key("Escape", "Escape", 27);
    await open("chat-2", "Fable");
    await access();
    await shot("12-another-agent-says-nothing-about-it");
  }
  assert.deepEqual(page.errors, []);
} catch (error) {
  await page?.screenshot(join(temp, "..", "zuse-sandbox-failed.png")).catch(() => {});
  console.error(await page?.eval("document.body.innerText").catch(() => ""), engine.log());
  throw error;
} finally {
  await page?.close();
  await engine.close();
  model.close();
  service.close();
  rmSync(home, { recursive: true, force: true });
  rmSync(temp, { recursive: true, force: true });
}
