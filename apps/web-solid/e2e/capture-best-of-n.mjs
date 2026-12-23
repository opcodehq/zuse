// Screenshots of sending one prompt to several models, comparing the results and keeping one.
// A local engine and browser run for real; the agent is a script that edits files and never calls a provider.
// Usage: ze2e node e2e/capture-best-of-n.mjs [output directory]
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";

const out = process.argv[2] ?? "/home/vercel-sandbox/opcodehq-zuse/.context/screens/best-of-n";
mkdirSync(out, { recursive: true });
const work = mkdtempSync(join(tmpdir(), "zuse-best-of-n-"));
const repo = join(work, "acme-web");
const go = join(work, "go");
const usage = join(work, "claude");
const git = (...args) => execFileSync("git", args, { cwd: repo, encoding: "utf8" }).trim();

mkdirSync(join(repo, "src"), { recursive: true });
writeFileSync(join(repo, "src/login.ts"), `import { verify } from "./password";

export async function login(email: string, password: string) {
  const user = await verify(email, password);
  if (!user) return { ok: false, message: "Wrong email or password." };
  return { ok: true, user };
}
`);
writeFileSync(join(repo, "README.md"), "# Acme web\n");
git("init", "-q", "-b", "main");
git("config", "user.email", "dev@example.test");
git("config", "user.name", "Dev");
git("add", ".");
git("commit", "-qm", "Add login");

// The agent: answers the title request, then works per model. Every run waits for `go`; fable runs out of its limit.
const agent = join(work, "claude-fixture");
writeFileSync(agent, `#!/usr/bin/env node
const fs = require("node:fs"), path = require("node:path"), crypto = require("node:crypto");
const args = process.argv.slice(2);
if (args.includes("--version")) { console.log("2.1.0"); process.exit(0); }
const emit = event => fs.writeSync(1, JSON.stringify(event) + "\\n");
const at = args.indexOf("--model");
const model = at >= 0 ? args[at + 1] : "";
const session = crypto.randomUUID();
const stream = event => emit({ type: "stream_event", event });
const text = value => {
  stream({ type: "content_block_start", index: 0, content_block: { type: "text", text: "" } });
  stream({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: value } });
  stream({ type: "content_block_stop", index: 0 });
  emit({ type: "assistant", message: { role: "assistant", content: [{ type: "text", text: value }] } });
};
const LIMIT = "src/limit.ts";
const WORK = {
  opus: {
    seconds: 5, cost: 0.4182,
    files: {
      [LIMIT]: "const WINDOW_MS = 60_000;\\nconst MAX_ATTEMPTS = 5;\\nconst attempts = new Map<string, number[]>();\\n\\n/** Counts an attempt and says whether it is still allowed. */\\nexport function allow(key: string, now = Date.now()) {\\n  const recent = (attempts.get(key) ?? []).filter(at => now - at < WINDOW_MS);\\n  recent.push(now);\\n  attempts.set(key, recent);\\n  return recent.length <= MAX_ATTEMPTS;\\n}\\n",
      "src/limit.test.ts": "import { expect, test } from \\"bun:test\\";\\nimport { allow } from \\"./limit\\";\\n\\ntest(\\"the sixth attempt in a minute is refused\\", () => {\\n  for (let i = 0; i < 5; i++) expect(allow(\\"a\\", i)).toBe(true);\\n  expect(allow(\\"a\\", 6)).toBe(false);\\n  expect(allow(\\"a\\", 60_007)).toBe(true);\\n});\\n",
    },
    login: "  if (!allow(email)) return { ok: false, message: \\"Too many attempts. Try again in a minute.\\" };\\n",
    say: "Login now allows five attempts per email each minute, then asks the person to wait.\\n\\n- \`src/limit.ts\` counts attempts in a sliding window.\\n- \`src/login.ts\` checks it before the password, so a blocked attempt costs nothing.\\n- \`src/limit.test.ts\` covers the limit and the window passing.\\n\\nThe counter is in memory, so each server process has its own.\\n\\n**Worth knowing**\\n\\n- A successful login does not reset the count.\\n- Attempts with an unknown email count too, so the message never reveals which emails exist.\\n- The window slides, so a sixth attempt works again one minute after the first.",
  },
  sonnet: {
    seconds: 3, cost: 0.0917,
    files: {},
    login: "  if (++tries > 5) return { ok: false, message: \\"Too many attempts.\\" };\\n",
    head: "let tries = 0;\\n\\n",
    say: "Added a counter in \`src/login.ts\` that refuses logins after five tries. It counts all users together and resets when the server restarts.",
  },
};
const wait = () => { while (!fs.existsSync(${JSON.stringify(go)})) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 100); };
let buffer = "";
process.stdin.on("data", chunk => {
  buffer += chunk;
  let end;
  while ((end = buffer.indexOf("\\n")) >= 0) {
    const line = buffer.slice(0, end); buffer = buffer.slice(end + 1);
    let event; try { event = JSON.parse(line); } catch { continue; }
    if (event.type === "control_request") { emit({ type: "control_response", response: { subtype: "success", request_id: event.request_id, response: {} } }); continue; }
    if (event.type === "user") turn(JSON.stringify(event.message));
  }
});
function turn(prompt) {
  emit({ type: "system", subtype: "init", session_id: session, model, tools: [] });
  if (args.includes("--system-prompt")) {
    const result = JSON.stringify({ title: "Limit login attempts", branch: "limit-login-attempts" });
    text(result);
    emit({ type: "result", subtype: "success", session_id: session, is_error: false, result });
    process.exit(0);
  }
  if (prompt.includes("Count each email")) {
    text("I can count each email on its own. One thing to settle first.");
    const questions = [{ header: "Counter", question: "Where should the attempts be stored?", multiSelect: false, options: [{ label: "In memory", description: "Resets when the server restarts." }, { label: "In the database", description: "Shared by every server." }] }];
    emit({ type: "control_request", request_id: crypto.randomUUID(), request: { subtype: "can_use_tool", tool_name: "AskUserQuestion", input: { questions } } });
    return; // The question is never answered here: the choice stops this agent.
  }
  text("I'll look at how login works first.");
  const id = crypto.randomUUID();
  emit({ type: "assistant", message: { role: "assistant", content: [{ type: "tool_use", id, name: "Read", input: { file_path: path.resolve("src/login.ts") } }] } });
  emit({ type: "user", message: { role: "user", content: [{ type: "tool_result", tool_use_id: id, content: fs.readFileSync("src/login.ts", "utf8") }] } });
  wait();
  const plan = WORK[Object.keys(WORK).find(name => model.includes(name))];
  if (!plan) {
    const result = "You've hit your usage limit for this account. It resets at 6:00 PM.";
    emit({ type: "result", subtype: "error_during_execution", session_id: session, is_error: true, result, errors: [result] });
    process.exit(1);
  }
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, plan.seconds * 1000);
  for (const [file, body] of Object.entries(plan.files)) fs.writeFileSync(file, body);
  let login = fs.readFileSync("src/login.ts", "utf8").replace("  const user", plan.login + "  const user");
  if (plan.files[LIMIT]) login = 'import { allow } from "./limit";\\n' + login;
  if (plan.head) login = login.replace("export async", plan.head + "export async");
  fs.writeFileSync("src/login.ts", login);
  // The usage the real CLI records, where Zuse's usage reader looks for it.
  const log = path.join(process.env.CLAUDE_CONFIG_DIR, "projects", "fixture");
  fs.mkdirSync(log, { recursive: true });
  fs.writeFileSync(path.join(log, session + ".jsonl"), JSON.stringify({ type: "assistant", sessionId: session, cwd: process.cwd(), timestamp: new Date().toISOString(), costUSD: plan.cost, message: { id: session, model, usage: { input_tokens: 9000, output_tokens: 1400 } } }) + "\\n");
  text(plan.say);
  emit({ type: "result", subtype: "success", session_id: session, is_error: false, result: plan.say, total_cost_usd: plan.cost });
  process.exit(0);
}
`);
chmodSync(agent, 0o700);

const assets = buildApp();
let engine, page;
try {
  engine = await startEngine({ assets, env: { CLAUDE_CODE_EXECUTABLE: agent, CLAUDE_CONFIG_DIR: usage, ZUSE_WORKTREES_DIR: join(work, "worktrees"), HOME: work } });
  const { deviceId } = await engine.rpc("EngineInfo");
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "acme", deviceId, path: repo, name: "acme-web", gitDetected: true });
  page = await openBrowser(engine.url);
  await page.waitFor(`document.querySelector(".cmp-model-label")`, 30000);
  const shot = async name => { await new Promise(r => setTimeout(r, 600)); await page.screenshot(join(out, `${name}.png`)); console.log("shot", name); };
  const clickText = (selector, text) => page.eval(`(() => { const e = [...document.querySelectorAll(${JSON.stringify(selector)})].find(e => e.textContent.includes(${JSON.stringify(text)}) || e.getAttribute("aria-label")?.includes(${JSON.stringify(text)})); if (!e) throw new Error("missing " + ${JSON.stringify(text)}); e.click(); })()`);
  if (process.env.EXPLORE) { await shot("explore"); console.log(await page.eval("document.body.innerText")); process.exit(0); }

  await page.eval(`document.querySelector('.cmp-root [contenteditable], .cmp-root textarea').focus()`);
  await page.type("Limit how often someone can try to log in. Five attempts a minute per email, then a clear message.");
  await clickText("button", "No project");
  await page.waitFor(`[...document.querySelectorAll(".cmp-menu-row")].some(e => e.textContent.includes("acme-web"))`);
  await clickText(".cmp-menu-row", "acme-web");
  await page.press(".cmp-model");
  await page.waitFor(`document.querySelector(".cmp-compare:enabled") && [...document.querySelectorAll(".cmp-model-row")].some(e => e.textContent.includes("Opus 5.6"))`, 60000);
  await new Promise(r => setTimeout(r, 400)); // The picker has settled in place.
  await page.press(".cmp-compare");
  await page.waitFor(`document.querySelector(".cmp-compare[aria-checked=true]")`);
  await page.eval(`(async () => {
    const rows = () => [...document.querySelectorAll(".cmp-model-row")];
    const picked = () => rows().filter(r => r.getAttribute("aria-selected") === "true");
    const toggle = async row => { row.click(); await new Promise(r => setTimeout(r, 150)); };
    for (const name of ["Opus 5.6", "Sonnet 5.6"]) if (!picked().some(r => r.textContent.includes(name))) await toggle(rows().find(r => r.textContent.includes(name)));
    for (const row of rows().filter(r => r.textContent.includes("GPT")).slice(0, 2)) await toggle(row);
  })()`);
  await page.waitFor(`document.querySelector(".cmp-compare")?.textContent.includes("5 of 5")`);
  await shot("01-pick-up-to-five");
  await page.eval(`(async () => {
    for (const row of [...document.querySelectorAll(".cmp-model-row[aria-selected=true]")].filter(r => r.textContent.includes("GPT"))) {
      row.click();
      await new Promise(r => setTimeout(r, 150));
    }
  })()`);
  await page.waitFor(`document.querySelector(".cmp-compare")?.textContent.includes("3 of 5")`);
  await page.key("Escape", "Escape", 27);
  await page.waitFor(`document.querySelector(".cmp-model-label")?.textContent === "3 models"`);
  await shot("02-ready-to-send");
  await page.key("Enter");
  await page.waitFor(`document.querySelectorAll(".rg-row").length === 3`, 30000);
  await page.waitFor(`document.querySelectorAll(".rg-facts").length === 3 && [...document.querySelectorAll(".rg-facts")].every(e => e.textContent.includes("Working"))`);
  await page.waitFor(`(async () => { return [...document.querySelectorAll(".rg-facts")].every(e => /\\d+s/.test(e.textContent)) })()`, 30000);
  await shot("03-candidates-running");

  writeFileSync(go, "");
  await page.waitFor(`document.querySelectorAll(".rg-facts").length === 3 && ![...document.querySelectorAll(".rg-facts")].some(e => e.textContent.includes("Working")) && [...document.querySelectorAll(".rg-facts")].filter(e => e.textContent.includes("$")).length === 2`, 60000);
  await shot("04-comparison-finished");
  await page.eval(`document.documentElement.dataset.theme`).then(theme => page.eval(`document.documentElement.dataset.theme = ${JSON.stringify(theme === "light" ? "dark" : "light")}`));
  await shot("05-comparison-other-theme");
  await page.eval(`location.reload()`);
  await page.waitFor(`document.querySelectorAll(".rg-row").length === 3`, 30000);

  await clickText(".rg-row:nth-child(2) button", "View changes");
  await page.waitFor(`document.querySelector(".ws-surface-col .ws-diffstat")`, 30000);
  await shot("06-candidate-changes");
  // A follow-up to one candidate runs in that candidate's own chat before anything is chosen.
  await clickText(".t-tab", "Sonnet 5.6");
  await page.waitFor(`document.querySelector('.cmp-root [contenteditable], .cmp-root textarea')`);
  await page.eval(`document.querySelector('.cmp-root [contenteditable], .cmp-root textarea').focus()`);
  await page.type("Count each email on its own instead of everyone together.");
  await page.key("Enter");
  await page.waitFor(`document.body.innerText.includes("Where should the attempts be stored?")`, 30000);
  await clickText(".t-tab", "Compare");
  await page.waitFor(`[...document.querySelectorAll(".rg-facts")].some(e => e.textContent.includes("Needs input"))`, 30000);
  await shot("07-candidate-needs-input");
  const dialog = title => page.waitFor(`[...document.querySelectorAll("[role=dialog],[role=alertdialog]")].some(e => e.textContent.includes(${JSON.stringify(title)}))`);
  const keepOpus = () => page.eval(`[...document.querySelectorAll(".rg-row")].find(e => e.textContent.includes("Opus 5.6")).querySelector(".rg-actions button:last-child").click()`);
  await clickText(".rg-head button", "Keep none");
  await dialog("Keep none?");
  await shot("08-confirm-keeping-none");
  await clickText("[role=dialog] button, [role=alertdialog] button", "Cancel");
  await page.waitFor(`!document.querySelector("[role=dialog],[role=alertdialog]")`);
  await keepOpus();
  await dialog("Keep Opus 5.6?");
  await shot("09-confirm-keeping-one");
  await clickText("[role=dialog] button, [role=alertdialog] button", "Keep this one");
  await page.waitFor(`!document.querySelector(".rg-row") && document.querySelector(".t-column") && document.body.innerText.includes("2 threads archived")`, 60000);
  await shot("10-kept-thread-with-undo");
  // Undo brings the comparison back with all three; nothing is working now, so keeping one asks nothing.
  await clickText("button", "Undo");
  await page.waitFor(`document.querySelectorAll(".rg-row").length === 3 && [...document.querySelectorAll(".rg-row .rg-actions button:last-child")].every(e => e.textContent === "Keep this one" && !e.disabled)`, 30000);
  await page.waitFor(`[...document.querySelectorAll(".rg-facts")].some(e => e.textContent.includes("Stopped"))`, 20000);
  console.log("undone", await page.eval(`[...document.querySelectorAll(".rg-facts")].map(e => e.textContent).join(" | ")`));
  await keepOpus();
  await page.waitFor(`!document.querySelector(".rg-row") && document.body.innerText.includes("2 threads archived")`, 60000);
  await page.waitFor(`!document.body.innerText.includes("2 threads archived")`, 30000);
  const chats = await engine.rpc("WatchChats");
  console.log("chats", JSON.stringify((Array.isArray(chats) ? chats : chats.reset).map(c => [c.config?.model, c.title, c.archived, c.parentChatId ?? null, c.branch])));

  await page.eval(`[...document.querySelectorAll("button")].find(e => e.getAttribute("aria-label") === "Settings").click()`);
  await page.waitFor(`[...document.querySelectorAll("button")].some(e => e.textContent.trim() === "Archived chats")`);
  await clickText("button", "Archived chats");
  await page.waitFor(`document.querySelectorAll(".pj-archive-row").length === 2`, 30000);
  await shot("11-others-in-archive");
  await page.eval(`[...document.querySelectorAll(".pj-restore")].find(e => e.closest(".pj-archive-row").textContent.includes("Sonnet")).click()`);
  await page.waitFor(`document.querySelector(".t-column") && !document.querySelector(".pj-archive")`, 30000);
  await shot("12-restored-candidate");
  if (page.errors.length) console.log("page errors", page.errors);
} catch (error) {
  await page?.screenshot(join(work, "..", "best-of-n-failure.png")).catch(() => {});
  console.log(engine?.log().slice(-5000));
  throw error;
} finally {
  await page?.close();
  await engine?.close();
  rmSync(assets, { recursive: true, force: true });
  rmSync(work, { recursive: true, force: true });
}
