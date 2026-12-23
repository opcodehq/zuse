// Budgets and spend limits, checked and photographed.
//   1. A real engine with a scripted agent whose turns cost what this script says: the local budget from "none" to
//      warned, paused and raised, then an Intern automation stopped by its spend limit.
//   2. Workspace and member budgets over the account-service stand-in (e2e/web-parity/workspace.tsx).
// Run: node e2e/capture-budgets.mjs   (ZUSE_PREVIEW_OUT sets the folder, ZUSE_ASSETS reuses a build)
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createServer } from "vite";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const out = process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/web-budgets", import.meta.url).pathname;
mkdirSync(out, { recursive: true });
const scratch = mkdtempSync(join(tmpdir(), "zuse-budgets-"));
const sleep = ms => new Promise(done => setTimeout(done, ms));
const q = JSON.stringify;
let page, count = 0;
const shot = async name => { await sleep(400); await page.screenshot(join(out, `${String(++count).padStart(2, "0")}-${name}.png`)); console.log(`- ${name}`); };
const button = (label, scope = "document") => `[...${scope}.querySelectorAll('button, [role=menuitem], [role=tab], [role=switch]')].find(b => b.textContent.trim() === ${q(label)} || b.getAttribute('aria-label') === ${q(label)})`;
const press = async (label, scope) => {
  await page.waitFor(`(() => { const b = ${button(label, scope)}; return !!b && !b.disabled; })()`);
  await page.eval(`(() => { document.querySelectorAll('[data-press]').forEach(e => e.removeAttribute('data-press')); const b = ${button(label, scope)}; b.scrollIntoView({ block: 'nearest' }); b.setAttribute('data-press', ''); })()`);
  await page.press("[data-press]");
};
const type = async (label, text) => {
  const field = `document.querySelector('[aria-label=${q(label)}]')`;
  await page.waitFor(`!!${field} && !${field}.disabled`);
  await page.eval(`(() => { ${field}.focus(); ${field}.select(); })()`);
  await page.type(text);
};
const says = (text, timeout) => page.waitFor(`document.body.innerText.includes(${q(text)})`, timeout);
const silent = async (text, where) => assert.equal(await page.eval(`document.body.innerText.includes(${q(text)})`), false, `${where} says nothing about ${text}`);
const reveal = selector => page.eval(`${selector}.scrollIntoView({ block: 'center' })`);

// The agent: every turn writes the log a real one would, with the cost and pause this script chose.
const turn = join(scratch, "turn.json");
const next = value => writeFileSync(turn, q({ cost: 0, hold: 0, reply: "Done.", ...value }));
const agent = `#!${process.execPath}
const fs = require("fs"), path = require("path"), crypto = require("crypto");
const args = process.argv.slice(2);
if (args.includes("--version")) { console.log("2.1.0"); process.exit(0); }
const session = args.find(a => a.startsWith("--resume="))?.slice(9) ?? crypto.randomUUID();
const say = event => process.stdout.write(JSON.stringify(event) + "\\n");
let started = false, chain = Promise.resolve();
require("readline").createInterface({ input: process.stdin }).on("line", line => {
  const message = JSON.parse(line);
  if (message.type === "control_request") {
    say({ type: "control_response", response: { subtype: "success", request_id: message.request_id, response: { commands: [] } } });
    if (message.request_id === "zuse-command-probe") process.exit(0);
    return;
  }
  if (message.type !== "user") return;
  // The real CLI says how far it got with each message; the engine ends a turn on that.
  const at = state => message.uuid && say({ type: "command_lifecycle", command_uuid: message.uuid, state });
  at("queued");
  chain = chain.then(async () => {
    at("started");
    const { cost, hold, reply } = JSON.parse(fs.readFileSync(${q(turn)}, "utf8"));
    if (!started) { started = true; say({ type: "system", subtype: "init", session_id: session, model: "claude-opus-5", tools: [] }); }
    const usage = { input_tokens: 40000, output_tokens: 900 };
    const folder = path.join(process.env.CLAUDE_CONFIG_DIR, "projects", "fixture");
    fs.mkdirSync(folder, { recursive: true });
    fs.appendFileSync(path.join(folder, session + ".jsonl"), JSON.stringify({ type: "assistant", sessionId: session, cwd: process.cwd(), timestamp: new Date().toISOString(), requestId: crypto.randomUUID(), costUSD: cost, message: { id: crypto.randomUUID(), role: "assistant", model: "claude-opus-5", usage } }) + "\\n");
    await new Promise(done => setTimeout(done, hold));
    for (const text of reply.match(/.{1,12}/gs)) say({ type: "stream_event", event: { type: "content_block_delta", index: 0, delta: { type: "text_delta", text } } });
    say({ type: "assistant", message: { role: "assistant", model: "claude-opus-5", content: [{ type: "text", text: reply }], usage } });
    say({ type: "result", subtype: "success", session_id: session, is_error: false, result: reply, usage, modelUsage: { "claude-opus-5": { contextWindow: 200000 } } });
    at("completed");
  });
}).on("close", () => chain.then(() => process.exit(0)));
`;

async function local() {
  const project = join(scratch, "storefront");
  const home = join(scratch, "home"), claude = join(home, ".claude");
  mkdirSync(claude, { recursive: true });
  mkdirSync(project);
  writeFileSync(join(project, "README.md"), "# storefront\n");
  const git = (...args) => execFileSync("git", ["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", ...args], { cwd: project, stdio: "ignore" });
  git("init", "-q", "-b", "main"); git("add", "."); git("commit", "-qm", "init");
  next({});
  const assets = process.env.ZUSE_ASSETS ?? buildApp();
  // No real agent, account or service is reachable from here.
  const engine = await startEngine({ assets, env: { HOME: home, CLAUDE_CONFIG_DIR: claude, PATH: "/usr/local/bin:/usr/bin:/bin", DATABASE_URL: "", DATABASE_URL_PROD: "", ZUSE_WORKTREES_DIR: join(scratch, "worktrees") } });
  try {
    const cli = join(engine.root, "bin", "claude");
    writeFileSync(cli, agent);
    chmodSync(cli, 0o700);
    page = await openBrowser(engine.url);
    await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced`);
    const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
    const config = { harness: "claude-code", model: "claude-opus-5", reasoning: null, sandbox: "danger-full-access", approval: "never" };
    await engine.rpc("Mutate", { op: "createSpace", spaceId: "shop", deviceId, path: project, name: "storefront", gitDetected: true });
    await engine.rpc("Mutate", { op: "createChat", chatId: "tax", spaceId: "shop", branch: "main", config });
    await engine.rpc("Mutate", { op: "renameChat", chatId: "tax", title: "Tax on gift cards" });
    const leaveSettings = async () => {
      if (await page.eval(`window.__zuse.view.route.kind`) !== "settings") return;
      await press("Back to app");
      await page.waitFor(`window.__zuse.view.route.kind !== "settings"`);
    };
    const budgetSettings = async () => { await press("Settings"); await page.waitFor(`!!document.querySelector('#settings-tab-general')`); await page.press("#settings-tab-general"); };
    const open = async () => {
      await leaveSettings();
      await page.waitFor(`!!document.querySelector('.sb-row[data-chat-id="tax"] .sb-row-open')`);
      await page.press('.sb-row[data-chat-id="tax"] .sb-row-open');
      await page.waitFor(`!!document.querySelector('.cmp-input') && window.__zuse.view.selectedChatId === "tax"`);
    };
    const settled = () => page.waitFor(`!["running", "starting"].includes(window.__zuse.state.sessions.tax?.status)`, 30000);
    const send = async text => { await page.eval(`document.querySelector('.cmp-input').focus()`); await page.type(text); await page.key("Enter", "Enter", 13); };
    const replied = text => page.waitFor(`window.__zuse.state.transcript?.messages.some(m => m.role === "assistant" && m.parts.some(p => p.text?.includes(${q(text)})))`, 30000);

    // Nobody set a budget: work, the composer and Usage are as they always were.
    await open();
    next({ cost: 7.4, reply: "Gift cards are now left out of the taxable total, and the receipt shows them as a payment." });
    await send("Gift cards are being taxed at checkout. Fix it.");
    await replied("left out of the taxable total");
    await settled();
    assert.equal((await engine.rpc("Budgets")).workspace.limitMicros, undefined);
    await silent("budget", "the composer");
    await press("Usage limits");
    await press("Full usage");
    await says("Plan limits", 60000);
    await press("Refresh usage");
    await says("$7.40");
    await silent("Budgets", "Usage");
    await shot("local-no-budget");

    // Set one.
    await budgetSettings();
    await type("Monthly budget", "20");
    await press("Pause new work");
    await reveal(`document.querySelector('[aria-label="Monthly budget"]')`);
    await shot("set-local-budget");
    await press("Save");
    await says("$7.40 used this month");

    // 80%, once.
    await open();
    next({ cost: 9.1, reply: "Added tests for a cart with only gift cards, a mixed cart and a refund." });
    await send("Add tests for mixed carts too.");
    await replied("a mixed cart and a refund");
    await says("Monthly budget is 82% used");
    await shot("eighty-percent-warning");
    await press("Dismiss");
    await page.waitFor(`!document.body.innerText.includes("Monthly budget is")`);
    await page.call("Page.reload", {});
    await sleep(500);
    await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced`);
    await open();
    await sleep(1500);
    await silent("Monthly budget is", "a dismissed warning after a reload");

    // 100%: the running turn finishes, the next message waits.
    next({ cost: 4.2, hold: 2500, reply: "The refund path now puts the amount back on the gift card first." });
    await send("Refunds should go back to the gift card first.");
    await replied("back on the gift card first");
    await says("Monthly budget reached");
    await settled();
    next({ cost: 0.3, reply: "Updated the changelog." });
    await send("Add a line to the changelog.");
    await sleep(2500);
    await settled();
    assert.equal(await page.eval(`window.__zuse.state.transcript.messages.some(m => m.parts.some(p => p.text?.includes("Updated the changelog")))`), false, "no turn starts while paused");
    await says("Add a line to the changelog.");
    await shot("paused-at-budget");

    // Raised: the waiting message runs without anyone sending it again.
    await press("Raise budget");
    await type("Monthly budget", "40");
    await page.key("Enter", "Enter", 13);
    await page.waitFor(`!document.querySelector('.ws-save')`);
    await open();
    await replied("Updated the changelog.");
    await silent("Monthly budget reached", "a raised budget");
    await shot("raised-and-resumed");

    await press("Usage limits");
    await press("Full usage");
    await press("Refresh usage");
    await page.waitFor(`document.querySelector('.us-budgets')?.innerText.includes("$21.00")`, 60000);
    await says("Estimated");
    await reveal(`document.querySelector('.us-budgets')`);
    await shot("usage-local-budget");

    // An Intern's automation with a limit a run.
    await page.eval(`localStorage.setItem("zuse.web.experimental.zappers:device:${deviceId}", "true")`);
    await engine.rpc("InternCommand", { internId: "scout", expectedRevision: null, commandId: crypto.randomUUID(), action: { type: "create", config: { name: "Scout", purpose: "Keeps an eye on the storefront.", homeDeviceId: deviceId, repositories: [{ deviceId, spaceId: "shop" }], coordinatorModel: { harness: "claude-code", model: "claude-opus-5" }, workerDeviceId: deviceId, maxConcurrentWorkers: 2, maxFollowups: 3 } } });
    await engine.rpc("InternAutomations", { internId: "scout", action: "save", automation: { name: "Dependency sweep", prompt: "Look for outdated dependencies and list the ones worth updating this week.", triggers: [{ _tag: "schedule", cron: "0 7 * * 1", timezone: "UTC" }], enabled: true } });
    await page.call("Page.reload", {});
    await sleep(500);
    await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.interns.some(i => i.id === "scout")`);
    await page.waitFor(`!!document.querySelector('[data-intern-id="scout"] button')`);
    await page.press('[data-intern-id="scout"] button');
    await says("Dependency sweep");
    await page.eval(`[...document.querySelectorAll('.zp-auto-head')].find(b => b.innerText.includes('Dependency sweep')).click()`);
    await type("Spend limit a run", "2");
    await page.key("Enter", "Enter", 13);
    await type("Spend limit a day", "6");
    await page.key("Enter", "Enter", 13);
    const rows = async () => (await engine.rpc("InternAutomations", { internId: "scout", action: "list" })).find(row => row.config.name === "Dependency sweep");
    for (let i = 0; i < 50 && !(await rows()).config.spendLimit?.perDayMicros; i++) await sleep(100);
    assert.deepEqual((await rows()).config.spendLimit, { perRunMicros: 2_000_000, perDayMicros: 6_000_000 });
    await reveal(`document.querySelector('.zp-limits')`);
    await shot("automation-spend-limit");

    // The run passes its limit while it works: it stops, and the automation turns off and says why.
    next({ cost: 2.35, hold: 60000, reply: "This never arrives." });
    await press("Run now");
    await page.waitFor(`document.querySelector('.zp-auto')?.innerText.includes("Reached the spend limit of $2.00 a run")`, 60000);
    const row = await rows();
    assert.equal(row.config.enabled, false);
    const runs = await engine.rpc("InternAutomations", { internId: "scout", action: "runs", id: row.id });
    console.log(q(runs[0]));
    await page.waitFor(`!!document.querySelector('.zp-auto-runs')`, 20000);
    await reveal(`document.querySelector('.zp-limits')`);
    await shot("automation-stopped-by-limit");
    const ignored = page.errors.filter(error => !/Failed to load resource/.test(error));
    assert.deepEqual(ignored, []);
  } catch (error) {
    await page?.screenshot(join(scratch, "../zuse-budgets", "failed.png")).catch(() => {});
    console.log(engine.log().slice(-2000));
    throw error;
  } finally {
    await page?.close();
    await engine.close();
    if (!process.env.ZUSE_ASSETS) rmSync(assets, { recursive: true, force: true });
  }
}

async function workspace() {
  const server = await createServer({ root, configFile: `${root}/vite.config.ts`, logLevel: "error", server: { host: "127.0.0.1", port: 0, hmr: false, watch: null } });
  await server.listen();
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/workspace.html`);
  const sent = () => page.eval(`fixture.requests.filter(r => r.method === "CloudBudgetsUpdate").map(r => ({ workspace: r.params.workspace, members: r.params.members, expectedRevision: r.params.expectedRevision }))`);
  const group = `document.querySelector('[aria-label="Workspace budget"]').closest('section, [role=region]')`;
  try {
    await page.waitFor("!!window.fixture", 60000);
    await page.eval(`(() => { fixture.start({}); fixture.theme("light"); })()`);
    await says("Ada Lovelace");
    await page.waitFor(`document.querySelectorAll('[aria-label^="Budget options"]').length === 3`);
    await type("Workspace budget", "200");
    await press("Pause new work", group);
    await reveal(group);
    await page.eval(`(() => { document.querySelector('[aria-label="Workspace budget"]').dataset.kept = "true"; })()`);
    // More spend arrives while the form is open: what was typed stays.
    await page.eval(`(() => { fixture.server.budgets.spent.om_kat = 1_000_000; void fixture.refresh(); })()`);
    await says("$1.00");
    assert.deepEqual(await page.eval(`(() => { const e = document.querySelector('[aria-label="Workspace budget"]'); return [e.value, e.dataset.kept]; })()`), ["200", "true"]);
    await page.eval(`(() => { fixture.server.budgets.spent.om_kat = 0; void fixture.refresh(); })()`);
    await says("$0.00");
    await shot("workspace-budget");
    await press("Save", group);
    await says("$135.65 used this month");
    assert.deepEqual((await sent())[0], { expectedRevision: 0, workspace: { limitMicros: 200_000_000, atLimit: "pause" }, members: [] });

    await press("Budget options for Ada Lovelace");
    await press("Set budget…");
    await type("Budget for Ada Lovelace", "250");
    await says("The workspace budget is $200, so work stops there first.");
    await reveal(group);
    await shot("member-budget-over-workspace");
    await type("Budget for Ada Lovelace", "150");
    await press("Save", group);
    await says("Stops at $138.60, where the workspace budget ends");
    await press("Budget options for Grace Hopper");
    await press("Set budget…");
    await type("Budget for Grace Hopper", "70");
    await press("Save", group);
    await page.waitFor("fixture.server.budgets.members.length === 2");
    await page.eval(`(() => { fixture.show("usage"); })()`);
    await press("Cloud");
    await page.waitFor(`document.querySelectorAll('.us-budget').length === 3`);
    await reveal(`document.querySelector('.us-budgets')`);
    await shot("usage-workspace-and-members");
    await page.eval(`fixture.theme("dark")`);
    await shot("usage-dark");
    await page.eval(`(() => { fixture.show("workspace"); fixture.theme("light"); })()`);

    // A developer sees their own numbers and no controls.
    await page.eval(`fixture.start({ role: "developer" })`);
    await says("Workspace");
    await sleep(500);
    assert.equal(await page.eval(`!!document.querySelector('[aria-label="Workspace budget"]')`), false, "members can't edit budgets");
    assert.deepEqual(page.errors, []);
  } catch (error) {
    await page.screenshot("/tmp/zuse-budgets/failed.png").catch(() => {});
    throw error;
  } finally {
    await page.close();
    await server.close();
  }
}

const parts = process.argv.slice(2);
try {
  if (!parts.length || parts.includes("local")) await local();
  if (!parts.length || parts.includes("workspace")) await workspace();
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
