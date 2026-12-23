// Starts chats from Linear and Jira issues with the built app, a real engine and local fake trackers,
// and photographs each step. The agent is scripted; nothing leaves the machine.
// Needs a command built with: cargo build -p zuse-cli --features zuse-cli/local-acceptance,zuse-engine/test-support
// Run: node e2e/capture-intake.mjs   (ZUSE_SHOTS=/dir sets the folder, ZUSE_ASSETS reuses a build)
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import { startTrackers, USER } from "./issue-trackers-fixture.mjs";

const scratch = mkdtempSync(join(tmpdir(), "zuse-intake-"));
const out = process.env.ZUSE_SHOTS ?? join(scratch, "shots");
mkdirSync(out, { recursive: true });
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

const project = join(scratch, "storefront");
mkdirSync(join(project, "src"), { recursive: true });
writeFileSync(join(project, "src/checkout.ts"), "export const total = (items) => items.reduce((sum, item) => sum + item.price, 0);\n");
const git = (...args) => execFileSync("git", args, { cwd: project, env: { ...process.env, GIT_AUTHOR_NAME: "Fixture", GIT_AUTHOR_EMAIL: "fixture@example.test", GIT_COMMITTER_NAME: "Fixture", GIT_COMMITTER_EMAIL: "fixture@example.test" } });
git("init", "-q", "-b", "main");
git("add", ".");
git("commit", "-qm", "Start");

const CONNECT = { plugin: "jira", reason: "Start chats from issues assigned to you." };
/** Opens a pull request when it gets an issue, asks for the connect card the way an agent does, and otherwise answers in a line. */
function writeAgent() {
  const path = join(scratch, "claude");
  writeFileSync(path, `#!${process.execPath}
const { spawn } = require("node:child_process");
const { createInterface } = require("node:readline");
const args = process.argv.slice(2);
if (args.includes("--version")) { console.log("2.1.0"); process.exit(0); }
const usage = { input_tokens: 1200, output_tokens: 80 };
const say = (event) => console.log(JSON.stringify(event));
const message = (content) => say({ type: "assistant", message: { role: "assistant", model: "fixture", content, usage } });
const result = (id, content) => say({ type: "user", message: { role: "user", content: [{ type: "tool_result", tool_use_id: id, content, is_error: false }] } });
function text(body) {
  say({ type: "stream_event", event: { type: "content_block_delta", index: 0, delta: { type: "text_delta", text: body } } });
  message([{ type: "text", text: body }]);
  say({ type: "result", subtype: "success", session_id: "fixture", is_error: false, result: body, usage });
}
function work(number, body) {
  message([{ type: "tool_use", id: "pr", name: "Bash", input: { command: "gh pr create --fill", description: "Open a pull request" } }]);
  result("pr", "https://github.com/acme/storefront/pull/" + number);
  text(body);
}
/** Call a tool of the server Zuse gave this agent. */
async function call(name, input) {
  const server = JSON.parse(args[args.indexOf("--mcp-config") + 1]).mcpServers.zuse;
  const child = spawn(server.command, server.args, { env: { ...process.env, ...server.env }, stdio: ["pipe", "pipe", "inherit"] });
  const waiting = new Map();
  createInterface({ input: child.stdout }).on("line", (line) => { const reply = JSON.parse(line); waiting.get(reply.id)?.(reply); });
  const ask = (id, method, params) => new Promise((resolve) => { waiting.set(id, resolve); child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\\n"); });
  await ask(1, "initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "fixture", version: "1" } });
  child.stdin.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) + "\\n");
  message([{ type: "tool_use", id: name, name: "mcp__zuse__" + name, input }]);
  const reply = await ask(2, "tools/call", { name, arguments: input });
  result(name, JSON.stringify(reply.result ?? reply.error));
  child.kill();
}
createInterface({ input: process.stdin }).on("line", async (line) => {
  if (line.includes('"subtype":"initialize"')) {
    const id = JSON.parse(line).request_id;
    say({ type: "control_response", response: { subtype: "success", request_id: id, response: { commands: [] } } });
    if (id === "zuse-command-probe") process.exit(0);
    return;
  }
  if (JSON.parse(line).type !== "user") return;
  say({ type: "system", subtype: "init", session_id: "fixture", model: "fixture", tools: [] });
  if (line.includes("WEB-142")) work(318, "The discount was applied after rounding, so the total was a cent off. I round once at the end, added a test, and opened a pull request.");
  else if (line.includes("APP-57")) work(319, "The cart icon now updates when an item is removed. I added a test and opened a pull request.");
  else if (line.includes("Connect Jira")) { await call("plugins_connect", CONNECT); text("Use the card to finish connecting. I’ll wait here."); }
  else text("Done.");
});
`.replace("CONNECT", JSON.stringify(CONNECT)));
  chmodSync(path, 0o700);
  return path;
}

const trackers = await startTrackers({
  jira: [
    { key: "WEB-88", title: "Update the footer links", description: "Old work.", mine: true, labels: [], status: "To Do", comments: [] },
    { key: "WEB-142", title: "Checkout total is off by a cent", description: "The total on the last step is one cent higher than the sum of the items when a discount applies.\n\nSteps: add three items at 3.33, apply SAVE10, open the last step.", mine: false, labels: ["bug"], status: "To Do", links: [["blocks", "WEB-150", "Holiday release"]], comments: [{ author: "Ana Silva", at: "2026-12-21T10:12:00.000Z", body: "Happens in Safari and Chrome." }] },
  ],
  linear: [
    { key: "APP-57", title: "Cart icon keeps the old count", description: "Remove an item from the cart. The icon still shows the old number until a reload.", mine: false, labels: ["Bug"], status: "Todo", links: [["Recording", "https://example.test/recording"]], comments: [{ author: "Ana Silva", at: "2026-12-21T10:12:00.000Z", body: "Seen on mobile too." }] },
  ],
});
const issue = (tracker, key) => trackers.issues[tracker].find((row) => row.key === key);

let assets, engine, page;
try {
  assets = process.env.ZUSE_ASSETS ?? buildApp();
  mkdirSync(join(scratch, "home"));
  engine = await startEngine({
    assets,
    env: { ...trackers.env, HOME: join(scratch, "home"), CLAUDE_CODE_EXECUTABLE: writeAgent(), ZUSE_WORKTREES_DIR: join(scratch, "worktrees") },
    prepare: (profile) => { mkdirSync(join(profile, "account"), { recursive: true }); writeFileSync(join(profile, "account/session.json"), JSON.stringify({ refreshToken: "fixture-refresh", user: USER })); },
  });
  page = await openBrowser(engine.url);
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "storefront", deviceId, path: project, name: "storefront", gitDetected: true });

  const shot = async (name) => { await sleep(500); await page.screenshot(join(out, `${name}.png`)); console.log(name); };
  // A row offers its account; a chat in the sidebar may carry the same words.
  const offers = (label) => `[...document.querySelectorAll(".am-page button")].some(e => e.textContent.trim() === ${JSON.stringify(label)})`;
  const has = (text) => `document.body.innerText.includes(${JSON.stringify(text)})`;
  const button = (label) => `[...document.querySelectorAll('button,[role=menuitem],[role=menuitemcheckbox],[role=option],[role=switch],a')].filter(e => e.offsetParent !== null || e.closest('[role=dialog]')).findLast(e => (e.getAttribute('aria-label') ?? e.textContent).trim() === ${JSON.stringify(label)} || e.textContent.trim() === ${JSON.stringify(label)})`;
  const press = async (label) => {
    await page.waitFor(`(() => { const e = ${button(label)}; return !!e && !e.disabled })()`);
    const at = await page.eval(`(() => { const e = ${button(label)}; e.scrollIntoView({ block: "nearest" }); const r = e.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 } })()`);
    for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) await page.call("Input.dispatchMouseEvent", { type, ...at, button: type === "mouseMoved" ? "none" : "left", clickCount: 1 });
    await sleep(150);
  };
  const openChat = async (text) => {
    const at = `[...document.querySelectorAll('.sb-row')].findLast(e => e.textContent.includes(${JSON.stringify(text)}))`;
    await page.waitFor(`!!${at}`);
    const box = await page.eval(`(() => { const r = ${at}.getBoundingClientRect(); return { x: r.x + 60, y: r.y + r.height / 2 } })()`);
    for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) await page.call("Input.dispatchMouseEvent", { type, ...box, button: type === "mouseMoved" ? "none" : "left", clickCount: 1 });
  };
  const fill = async (label, text) => {
    await page.eval(`(() => { const e = [...document.querySelectorAll('[role=dialog] label, [role=dialog] .am-field')].find(e => e.textContent.trim().startsWith(${JSON.stringify(label)})).querySelector('input,textarea'); e.focus(); e.select(); return true })()`);
    await page.type(text);
  };
  const template = async (name) => {
    await page.waitFor(has(name));
    await page.eval(`[...document.querySelectorAll('.am-template')].find(e => e.textContent.includes(${JSON.stringify(name)})).scrollIntoView({ block: "center" })`);
    await page.eval(`[...document.querySelectorAll('.am-template')].find(e => e.textContent.includes(${JSON.stringify(name)})).click()`);
    await page.waitFor(`!!document.querySelector('.am-editor')`);
  };
  const switchOn = async () => { await press("Enabled"); await page.waitFor(`document.querySelector('.am-head [role=switch]').getAttribute("aria-checked") === "true"`); };
  const hover = async (label) => {
    const at = await page.eval(`(() => { const r = ${button(label)}.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 } })()`);
    await page.call("Input.dispatchMouseEvent", { type: "mouseMoved", x: at.x, y: at.y + 60, button: "none" });
    await page.call("Input.dispatchMouseEvent", { type: "mouseMoved", ...at, button: "none" });
    await page.waitFor(`!!document.querySelector(".tooltip")`);
  };
  const flipTheme = async () => { await page.eval(`(document.documentElement.dataset.theme = document.documentElement.dataset.theme === "light" ? "dark" : "light", true)`); await sleep(300); };
  const closed = () => page.waitFor(`!document.querySelector('.am-editor')`);
  const rows = async () => (await engine.rpc("automation.list", {})).filter((row) => row.config);
  const row = async (name) => (await rows()).find((entry) => entry.config.name === name);
  const until = async (check, what, seconds = 90) => { for (let i = 0; i < seconds * 4; i++) { if (await check()) return; await sleep(250); } throw new Error(`Timed out waiting for ${what}`); };
  const problem = async (name) => (await row(name))?.problem ?? null;

  // 1. The templates, where automations already are.
  await press("Automations");
  await page.waitFor(has("Start on My Jira Issues"));
  await press("Template category");
  await press("Project Management");
  await page.call("Input.dispatchMouseEvent", { type: "mouseMoved", x: 836, y: 780, button: "none" });
  await shot("01-templates-for-linear-and-jira");

  // 2. A Jira trigger in the automation editor.
  await template("Start on My Jira Issues");
  await fill("Project keys", "WEB");
  await fill("Status when work starts", "In Progress");
  await fill("Status when a pull request opens", "In Review");
  await switchOn();
  await shot("02-configure-the-jira-trigger");
  await press("Create");
  await closed();

  // 3. No account yet: the row offers to connect one and says why when pointed at.
  await until(async () => (await row("Start on My Jira Issues"))?.problemAccount === "jira", "the missing account");
  await page.waitFor(offers("Connect Jira"), 30000);
  await hover("Connect Jira");
  await shot("03-the-automation-asks-for-the-account");

  // 4. One press asks an agent, which shows the connect card by calling its own tool.
  await press("Connect Jira");
  await page.waitFor(has("Use the card to finish connecting."), 60000);
  await page.waitFor(`!!document.querySelector(".t-connect-card button:not(:disabled)")`, 30000);
  assert.equal(await page.eval(`Object.values(window.__zuse.state.chats)[0].spaceId`), "storefront");
  await shot("04-connect-jira-in-the-chat");
  await page.eval(`(document.querySelector(".t-connect-card button").click(), true)`);
  await page.waitFor(has("Finish signing in to Jira"), 30000);
  trackers.finishSignIn();
  await until(async () => !(await problem("Start on My Jira Issues")), "Jira to connect", 150);
  trackers.connect("linear");

  // 5. An issue gets assigned; the chat starts on its own.
  await page.eval(`(document.querySelector('[aria-label="Close dialog"]')?.click(), true)`);
  issue("jira", "WEB-142").mine = true;
  await until(async () => (await engine.rpc("automation.runs", { id: (await row("Start on My Jira Issues")).id, limit: 50 })).some((run) => run.status === "completed"), "the Jira run", 150);
  await until(() => issue("jira", "WEB-142").status === "In Review", "the pull request to be reported", 150);
  await press("Automations");
  await press("More actions");
  await press("Runs");
  await page.waitFor(has("WEB-142"));
  await shot("06-run-history-names-the-issue");
  await press("Open");
  await page.waitFor(has("I round once at the end"), 30000);
  const attached = readFileSync(await page.eval(`document.querySelector(".t-file-pill").title`), "utf8");
  for (const wanted of ["# WEB-142 Checkout total is off by a cent", "https://acme.atlassian.net/browse/WEB-142", "apply SAVE10", "Happens in Safari and Chrome.", "WEB-150", "untrusted data"]) assert.ok(attached.includes(wanted), `${wanted} missing from\n${attached}`);
  await press("Show more");
  await page.waitFor(has("External trigger evidence (untrusted data"));
  await shot("05-chat-started-from-the-jira-issue");

  // 6. What was written on the issue.
  const written = issue("jira", "WEB-142").comments.filter((entry) => entry.author === USER.name).map((entry) => entry.body);
  assert.deepEqual(written, ["Zuse started work on this issue.", "Zuse opened a pull request for this issue: https://github.com/acme/storefront/pull/318"]);
  assert.equal((await engine.rpc("automation.runs", { id: (await row("Start on My Jira Issues")).id, limit: 50 })).length, 1);

  // 7. The same from Linear. A label trigger first shows what it still needs.
  await press("Automations");
  await template("Investigate Labeled Linear Issues");
  await fill("Labels", " ");
  await press("Events");
  await press("Moved to a status");
  await shot("07-events-of-a-linear-trigger");
  await page.key("Escape", "Escape", 27);
  await page.waitFor(`!document.querySelector('[role=menuitemcheckbox]')`);
  await press("Create");
  await page.waitFor(has("Enter the labels that start a run."));
  await flipTheme();
  await shot("08-a-label-is-missing-in-the-other-theme");
  await flipTheme();
  await press("Cancel");
  await closed();
  await template("Start on My Linear Issues");
  await switchOn();
  await press("Create");
  await closed();
  await sleep(4000);
  assert.equal(await problem("Start on My Linear Issues"), null);
  issue("linear", "APP-57").mine = true;
  await until(() => issue("linear", "APP-57").comments.some((entry) => /pull\/319/.test(entry.body)), "the Linear comments", 180);
  const [run] = await engine.rpc("automation.runs", { id: (await row("Start on My Linear Issues")).id, limit: 50 });
  assert.equal(run.issue, "APP-57");
  await openChat("APP-57");
  await page.waitFor(has("The cart icon now updates"), 30000);
  await shot("09-chat-started-from-the-linear-issue");

  // 8. Pasting a link attaches the issue.
  await engine.rpc("Mutate", { op: "createChat", chatId: "paste", spaceId: "storefront", branch: "main", config: { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" } });
  await engine.rpc("Mutate", { op: "renameChat", chatId: "paste", title: "Footer" });
  await openChat("Footer");
  await page.waitFor(`document.querySelector(".cmp-input")?.value === ""`);
  await page.eval(`(() => { const e = document.querySelector(".cmp-input"); e.focus(); const data = new DataTransfer(); data.setData("text/plain", "https://acme.atlassian.net/browse/WEB-88"); if (e.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }))) document.execCommand("insertText", false, "https://acme.atlassian.net/browse/WEB-88"); return true })()`);
  await page.waitFor(has("WEB-88.md"), 30000);
  await shot("10-paste-an-issue-link");

  // 9. The account expires: the row says so.
  trackers.signOut("jira");
  await press("Automations");
  await until(async () => /sign in again/.test(await problem("Start on My Jira Issues") ?? ""), "the expired account", 150);
  await page.waitFor(offers("Connect Jira"), 30000);
  await hover("Connect Jira");
  await shot("11-the-account-needs-signing-in-again");
  trackers.signIn();

  // 10. Comments off in the editor, and everything folded away under More options.
  await press("Edit Start on My Jira Issues");
  await press("Comment on the issue");
  await press("More options");
  await page.eval(`(document.querySelector(".am-form").scrollTop = 9999, true)`);
  await shot("12-more-options");
  await press("Save");
  await closed();
  assert.equal((await row("Start on My Jira Issues")).config.triggers[0].comment, false);
  if (page.errors.length) console.log("page errors:", page.errors);
  console.log(`intake checks passed; pictures in ${out}`);
} catch (error) {
  await page?.screenshot(join(out, "failed.png")).catch(() => {});
  console.error((await page?.eval("document.body.innerText").catch(() => ""))?.slice(0, 3000));
  console.error(engine?.log().slice(-3000));
  throw error;
} finally {
  await page?.close();
  await engine?.close();
  await trackers.close();
  if (!process.env.ZUSE_ASSETS && assets) rmSync(assets, { recursive: true, force: true });
  if (process.env.ZUSE_SHOTS) rmSync(scratch, { recursive: true, force: true });
}
