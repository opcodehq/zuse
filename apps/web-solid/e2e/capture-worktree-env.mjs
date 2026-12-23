// Captures worktree environments: actions, settings, setup output, terminals, session details and teardown.
// Everything but the agent is real: the engine makes real Git worktrees and runs real commands in them.
// Usage: ZUSE_SHOTS=<folder> node e2e/capture-worktree-env.mjs
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const scratch = mkdtempSync(join(tmpdir(), "zuse-worktree-env-"));
const shots = process.env.ZUSE_SHOTS ?? join(scratch, "shots");
const project = join(scratch, "storefront");
for (const folder of [shots, project, join(scratch, "home")]) mkdirSync(folder, { recursive: true });
const git = (...args) => execFileSync("git", ["-c", "user.name=Fixture", "-c", "user.email=fixture@localhost", ...args], { cwd: project, encoding: "utf8" });
writeFileSync(join(project, ".gitignore"), ".env\n.env.local\n");
writeFileSync(join(project, "README.md"), "# Storefront\n");
writeFileSync(join(project, "zuse.json"), JSON.stringify({
  actions: [{ name: "Dev server", command: "bun run dev --port \"$ZUSE_PORT\"", icon: "play" }],
  worktree: { ports: 4, copyFiles: [".env", ".env.local"] },
}, null, 2));
git("init", "-q", "-b", "main");
git("add", ".");
git("commit", "-qm", "Initial files");
writeFileSync(join(project, ".env"), "API_KEY=local-only\n");

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets, env: { HOME: join(scratch, "home"), SHELL: "/bin/bash", ZUSE_WORKTREES_DIR: join(scratch, "worktrees") } });
// The fixture agent answers with its own environment, which shows what a real agent process would get.
const agent = join(engine.root, "bin", "claude");
writeFileSync(agent, `#!/bin/sh
case "$*" in *--version*) echo '2.1.0'; exit 0;; esac
IFS= read -r prompt
reply="ZUSE_PORT is \${ZUSE_PORT:-not set here}."
printf '%s\\n' '{"type":"system","subtype":"init","session_id":"fixture","model":"fixture","tools":[]}'
printf '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"%s"}}}\\n' "$reply"
printf '{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"%s"}]}}\\n' "$reply"
printf '{"type":"result","subtype":"success","session_id":"fixture","is_error":false,"result":"%s"}\\n' "$reply"
`);
chmodSync(agent, 0o700);

const page = await openBrowser(engine.url);
const q = JSON.stringify;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const shot = async (name) => { await sleep(500); await page.screenshot(join(shots, `${name}.png`)); console.log(name); };
const theme = (dark) => page.call("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: dark ? "dark" : "light" }] });
const pick = async (selector, text) => {
  const find = `[...document.querySelectorAll(${q(selector)})].find((e) => e.innerText.includes(${q(text)}))`;
  await page.waitFor(`!!${find}`);
  await page.eval(`(() => { document.querySelectorAll("[data-pick]").forEach((e) => e.removeAttribute("data-pick")); ${find}.setAttribute("data-pick", ""); return true })()`);
  await page.press("[data-pick]");
};
const fill = (selector, text) => page.eval(`(() => { const e = document.querySelector(${q(selector)}); const p = e.tagName === "TEXTAREA" ? HTMLTextAreaElement : HTMLInputElement; Object.getOwnPropertyDescriptor(p.prototype, "value").set.call(e, ${q(text)}); e.dispatchEvent(new Event("input", { bubbles: true })); return true })()`);
const chatId = () => page.eval(`window.__zuse.view.selectedChatId`);
const send = async (text) => {
  await page.eval(`(document.querySelector(".cmp-input").focus(), true)`);
  await page.type(text);
  await page.key("Enter", "Enter", 13);
};
const card = `[aria-label="Environment summary"]`;
const openCard = async () => { await page.press(`[aria-label="Toggle environment summary"]`); await page.waitFor(`!!document.querySelector(${q(card)})`); };
const closeCard = async () => { if (await page.eval(`!!document.querySelector(${q(card)})`)) { await page.press(`[aria-label="Toggle environment summary"]`); await page.waitFor(`!document.querySelector(${q(card)})`); } };
const terminalText = `[...document.querySelectorAll(".ws-term-view:not([hidden]) .xterm-rows > div")].map((e) => e.textContent).join("\\n")`;
const environment = (id) => engine.rpc("GetWorktreeEnvironment", { chatId: id });
const openActions = async () => {
  await openCard();
  await page.waitFor(`!!document.querySelector(".pj-actions-head")`);
  if (await page.eval(`document.querySelector(".pj-actions-head").ariaExpanded === "false"`)) await page.press(".pj-actions-head");
};
const addAction = async (name, command, when) => {
  await openActions();
  await pick(`${card} button`, "Add action");
  await page.waitFor(`!!document.querySelector("#pj-action-name")`);
  await fill("#pj-action-name", name);
  await fill("#pj-action-command", command);
  await pick(".dialog .pj-check", `Run automatically on worktree ${when}`);
};
const saveAction = async () => {
  await pick(".dialog button", "Save action");
  await page.waitFor(`!document.querySelector("#pj-action-name")`);
  await closeCard();
};
const openSettings = async () => {
  await openActions();
  await pick(`${card} button`, "Worktree environment");
  await page.waitFor(`!!document.querySelector("#pj-env-ports")`);
};
const forkIntoWorktree = async (source) => {
  await page.press(`[aria-label="Fork chat"]`);
  await pick(".menu-item", "Fork in new worktree");
  await page.waitFor(`window.__zuse.view.selectedChatId !== ${q(source)}`, 30000);
  return chatId();
};

try {
  await theme(false);
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
  const config = { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" };
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "storefront", deviceId, path: project, name: "storefront", gitDetected: true });
  await engine.rpc("Mutate", { op: "createChat", chatId: "main-chat", spaceId: "storefront", branch: "main", config });
  await engine.rpc("Mutate", { op: "renameChat", chatId: "main-chat", title: "Plan the checkout page" });
  await page.waitFor(`!!document.querySelector('[data-chat-id="main-chat"]')`);
  await page.press(`[data-chat-id="main-chat"]`);
  await page.waitFor(`!!document.querySelector(".cmp-input")`);
  await send("Which port do you have?");
  await page.waitFor(`document.body.innerText.includes("ZUSE_PORT is not set here.")`, 30000);

  // A setup and a teardown action, from the ordinary action editor.
  await addAction("Install", "echo \"Setting up $ZUSE_WORKTREE_NAME\"\necho \"PORT=$ZUSE_PORT\" >> .env\ncat .env", "creation");
  await saveAction();
  await addAction("Stop services", "echo \"Stopping services on port $ZUSE_PORT\"\necho 'database is still in use' >&2\nexit 1", "removal");
  await shot("01-action-editor-run-on-removal");
  await saveAction();
  await openActions();
  await page.waitFor(`document.querySelector(${q(card)}).innerText.includes("Worktree environment")`);
  await shot("02-actions-and-worktree-environment-link");
  await closeCard();

  // The project's settings: what zuse.json says, refused values, and a saved change.
  await openSettings();
  assert.equal(await page.eval(`document.querySelector("#pj-env-ports").value`), "4");
  await fill("#pj-env-ports", "80");
  await pick(".dialog button", "Save");
  await page.waitFor(`document.querySelector(".pj-editor-error")?.innerText.includes("0 to 50")`);
  await shot("03-refused-port-count");
  await fill("#pj-env-ports", "5");
  await fill("#pj-env-files", "../outside.env");
  await pick(".dialog button", "Save");
  await page.waitFor(`document.querySelector(".pj-editor-error")?.innerText.includes("inside the project")`);
  await shot("04-refused-path");
  await fill("#pj-env-files", ".env\n.env.local");
  await pick(".dialog button", "Save");
  await page.waitFor(`!document.querySelector("#pj-env-ports")`);
  await closeCard();
  await openSettings();
  await page.waitFor(`document.querySelector(".dialog").innerText.includes("Use zuse.json")`);
  await shot("05-saved-settings");
  await theme(true);
  await shot("06-saved-settings-dark");
  await theme(false);
  // Going back to the file, and saving again for the rest of the run.
  await pick(".dialog button", "Use zuse.json");
  await page.waitFor(`!document.querySelector("#pj-env-ports")`);
  await closeCard();
  await openSettings();
  assert.equal(await page.eval(`document.querySelector("#pj-env-ports").value`), "4");
  await fill("#pj-env-ports", "5");
  await pick(".dialog button", "Save");
  await page.waitFor(`!document.querySelector("#pj-env-ports")`);
  await closeCard();

  // A chat in a new worktree: its setup terminal names the ports and the copied files.
  const first = await forkIntoWorktree("main-chat");
  await page.waitFor(`${terminalText}.includes("API_KEY=local-only") && ${terminalText}.includes("PORT=2")`, 30000);
  const own = await environment(first);
  assert.equal(own.ports.length, 5);
  assert.equal(own.files[0].skipped, undefined);
  assert.match(own.files[1].skipped, /not found/);
  assert.ok(readFileSync(join(own.path, ".env"), "utf8").includes(`PORT=${own.ports[0]}`));
  assert.equal(execFileSync("git", ["status", "--porcelain"], { cwd: own.path, encoding: "utf8" }), "", "copies are not Git changes");
  await engine.rpc("Mutate", { op: "renameChat", chatId: first, title: "Build the checkout page" });
  await shot("07-setup-output-ports-and-copied-files");

  // A terminal and the agent see the same variables.
  await page.press(`[aria-label="New terminal"]`);
  await page.waitFor(`document.querySelectorAll(".ws-term-tab").length === 2`);
  await sleep(1500);
  await page.eval(`(document.querySelector(".ws-term-view:not([hidden]) textarea").focus(), true)`);
  await page.type("clear; env | grep -E '^ZUSE_(PORT|PROJECT_|WORKTREE_)' | sort");
  await page.key("Enter", "Enter", 13);
  await page.waitFor(`${terminalText}.includes("ZUSE_PORT_4=${own.ports[4]}")`);
  await send("Which port do you have now?");
  await page.waitFor(`document.body.innerText.includes("ZUSE_PORT is ${own.ports[0]}.")`, 30000);
  await shot("08-terminal-and-agent-variables");

  await openCard();
  await page.waitFor(`document.querySelector(${q(card)}).innerText.includes("${own.ports[0]}–${own.ports[4]}")`);
  await shot("09-session-details-with-ports");
  await theme(true);
  await shot("10-session-details-with-ports-dark");
  await theme(false);
  await page.press(`[aria-label="Copy port ${own.ports[0]}"]`);
  await page.waitFor(`document.body.innerText.includes("Port ${own.ports[0]} copied")`);
  await closeCard();

  // A second worktree of the same project never shares a port with the first.
  const second = await forkIntoWorktree(first);
  await page.waitFor(`${terminalText}.includes("PORT=2")`, 30000);
  const other = await environment(second);
  assert.equal(other.ports.filter((port) => own.ports.includes(port)).length, 0);
  await engine.rpc("Mutate", { op: "renameChat", chatId: second, title: "Fix the cart total" });
  // Archiving runs the teardown; it fails here, is reported, and the archive still completes.
  await page.press(`[data-chat-id="${first}"]`);
  await page.waitFor(`window.__zuse.view.selectedChatId === ${q(first)}`);
  await page.eval(`(document.querySelector('[aria-label="Archive Build the checkout page"]').click(), true)`);
  await page.waitFor(`document.body.innerText.includes("Teardown action failed: exited with status 1")`, 30000);
  assert.equal(existsSync(own.path), false, "the worktree is gone");
  const after = await environment(first);
  assert.deepEqual(after.ports, []);
  assert.match(after.teardown.error, /status 1/);
  await page.waitFor(`${terminalText}.includes("database is still in use")`, 15000);
  await shot("11-teardown-failure-and-output");
  assert.deepEqual(page.errors, []);
  console.log("ok", { first: own.ports, second: other.ports, shots });
} catch (error) {
  await page.screenshot(join(shots, "failure.png")).catch(() => {});
  console.error(page.errors.join("\n"), engine.log().slice(-4000));
  console.error(await page.eval(`JSON.stringify({ session: window.__zuse.state.sessions[window.__zuse.view.selectedChatId], transcript: window.__zuse.state.transcript })`).catch(String));
  throw error;
} finally {
  await page.close();
  await engine.close();
  if (!process.env.ZUSE_ASSETS) rmSync(assets, { recursive: true, force: true });
  if (process.env.ZUSE_SHOTS) rmSync(scratch, { recursive: true, force: true });
}
