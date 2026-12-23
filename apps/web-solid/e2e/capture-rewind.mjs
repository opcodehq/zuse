// Restoring code to a reply, end to end: a disposable engine, a real Git project and a scripted agent that edits files.
// Checks the files on disk at each step and saves a screenshot of it.
// Usage: ZUSE_SHOTS=/dir node e2e/capture-rewind.mjs   (ZUSE_ASSETS reuses a build)
import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import { agentPath } from "./composer-fixture.mjs";

const shots = process.env.ZUSE_SHOTS;
if (shots) mkdirSync(shots, { recursive: true });
const scratch = mkdtempSync(join(tmpdir(), "zuse-rewind-"));
const project = join(scratch, "greeter");
const file = (name) => join(project, name);
const write = (name, text) => writeFileSync(file(name), text);
const read = (name) => (existsSync(file(name)) ? readFileSync(file(name), "utf8") : null);
for (const dir of ["src", "docs", "test"]) mkdirSync(file(dir), { recursive: true });
write("README.md", "# greeter\n\nA small command that says hello.\n");
write("src/cli.js", 'import { argv } from "node:process";\n\nconsole.log(`Hello, ${argv[2] ?? "world"}`);\n');
write("docs/notes.md", "# Notes\n\n- Keep the output on one line.\n");
write(".gitignore", "node_modules\n");
const git = (...args) => execFileSync("git", ["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", ...args], { cwd: project, encoding: "utf8" });
git("init", "-q", "-b", "main");
git("add", ".");
git("commit", "-qm", "Start the greeter");

// The agent: each prompt names its edits, and it keeps what it was sent so the test can read it.
const line = (event) => `printf '%s\\n' '${JSON.stringify(event).replace(/'/g, "'\\''")}'`;
const say = (body) =>
  [
    ...body.match(/.{1,24}/gs).map((piece) => line({ type: "stream_event", event: { type: "content_block_delta", index: 0, delta: { type: "text_delta", text: piece } } })),
    line({ type: "assistant", message: { role: "assistant", model: "fixture", content: [{ type: "text", text: body }], usage: { input_tokens: 9000, output_tokens: 10 } } }),
    line({ type: "result", subtype: "success", session_id: "fixture", is_error: false, result: body, usage: { input_tokens: 1, output_tokens: 1 }, modelUsage: { fixture: { contextWindow: 200000 } } }),
  ].join("\n    ");
const put = (name, text) => `cat > ${name} <<'TEXT'\n${text}TEXT`;
const GREET = 'export function greet(name = "world") {\n  return `Hello, ${name}`;\n}\n';
const prompts = join(scratch, "prompts.log");
const agent = `#!/bin/sh
case "$*" in *--version*) echo '2.1.0'; exit 0;; esac
while IFS= read -r prompt; do
  case "$prompt" in
    *'"subtype":"initialize"'*)
      id=$(printf '%s' "$prompt" | sed -n 's/.*"request_id":"\\([^"]*\\)".*/\\1/p')
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{"commands":[]}}}\\n' "$id"
      [ "$id" = "zuse-command-probe" ] && exit 0;;
    *) break;;
  esac
done
${line({ type: "system", subtype: "init", session_id: "fixture", model: "fixture", tools: [] })}
printf '%s\\n' "$prompt" >> '${prompts}'
case "$prompt" in
  *"Move the greeting"*)
    ${put("src/greet.js", GREET)}
    ${put("src/cli.js", 'import { argv } from "node:process";\nimport { greet } from "./greet.js";\n\nconsole.log(greet(argv[2]));\n')}
    ${say("The greeting now lives in `src/greet.js`, and `src/cli.js` calls it. The output is the same as before.")};;
  *"loud option"*)
    ${put("src/greet.js", 'import { shout } from "./shout.js";\n\nexport function greet(name = "world", { loud = false } = {}) {\n  const text = `Hello, ${name}`;\n  return loud ? shout(text) : text;\n}\n')}
    ${put("src/shout.js", "export const shout = (text) => `${text.toUpperCase()}!`;\n")}
    ${put("test/greet.test.js", 'import { greet } from "../src/greet.js";\n\nconsole.assert(greet("Ada", { loud: true }) === "HELLO, ADA!");\n')}
    rm docs/notes.md
    ${say("Added a `loud` option with a test. I also removed `docs/notes.md`, which nothing linked to.")};;
  *"Run the full test suite"*)
    sleep 12
    ${say("All tests pass.")};;
  *)
    ${say("Done.")};;
esac
`;

process.env.PATH = "/usr/local/bin:/usr/bin:/bin";
mkdirSync(join(scratch, "home"));
const assets = process.env.ZUSE_ASSETS ?? buildApp();
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const q = JSON.stringify;
let engine, page;
let count = 0;
const shot = async (name) => {
  await sleep(500);
  if (shots) await page.screenshot(join(shots, `${String(++count).padStart(2, "0")}-${name}.png`));
};
const expect = (value, what) => { if (!value) throw new Error(what); };
const step = async (name, fn) => { process.stdout.write(`- ${name} ... `); await fn(); console.log("ok"); };
const press = async (selector, text) => {
  const find = `[...document.querySelectorAll(${q(selector)})].filter((e) => e.innerText.includes(${q(text ?? "")}) && e.getClientRects().length)`;
  await page.waitFor(`${find}.length > 0`);
  await page.eval(`(() => { document.querySelector("[data-rewind]")?.removeAttribute("data-rewind"); ${find}[0].setAttribute("data-rewind", ""); return true })()`);
  await page.press("[data-rewind]");
};
const texts = (role) => `window.__zuse.state.transcript.messages.filter((m) => m.role === ${q(role)})`;
const send = async (text) => {
  await page.eval(`(() => { document.querySelector(".cmp-input").focus(); return true })()`);
  await page.type(text);
  await page.key("Enter", "Enter", 13);
};
const replied = async (text) => {
  await page.waitFor(`${texts("assistant")}.some((m) => m.parts.some((p) => p.text?.includes(${q(text)})))`, 30000);
  await page.waitFor(`!["running", "starting"].includes(window.__zuse.state.sessions[window.__zuse.view.selectedChatId]?.status)`, 30000);
  await sleep(1500); // the files are saved just after the reply ends
};
/** Open the Restore menu of the reply containing `text`. */
const openMenu = async (text) => {
  const row = `[...document.querySelectorAll("[aria-label='Restore code']")].find((b) => { for (let e = b.parentElement; e && !e.querySelector(".cmp-input"); e = e.parentElement) if (e.innerText.includes(${q(text)})) return e.querySelectorAll("[aria-label='Restore code']").length === 1; })`;
  await page.waitFor(`!!${row}`);
  await page.eval(`(() => { const b = ${row}; b.scrollIntoView({ block: "center" }); document.querySelector("[data-rewind]")?.removeAttribute("data-rewind"); b.setAttribute("data-rewind", ""); return true })()`);
  await sleep(300);
  await page.press("[data-rewind]");
  await page.waitFor(`!!document.querySelector(".t-restore-menu")`);
};
const marker = (undone) => `${`window.__zuse.state.transcript.messages`}.flatMap((m) => m.parts).filter((p) => p.kind === "codeRestored").at(-1)?.undone === ${undone}`;

try {
  engine = await startEngine({ assets, env: { HOME: join(scratch, "home") } });
  writeFileSync(agentPath(engine.root), agent);
  chmodSync(agentPath(engine.root), 0o700);
  page = await openBrowser(engine.url, { width: 1440, height: 900 });
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced`);
  const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);

  await step("two turns change the project", async () => {
    await engine.rpc("Mutate", { op: "createSpace", spaceId: "rewind-space", deviceId, path: project, name: "greeter", gitDetected: true });
    await page.waitFor(`Object.keys(window.__zuse.state.spaces).length === 1`);
    await page.waitFor(`!!document.querySelector(".cmp-input")`);
    await page.waitFor(`document.querySelector(".cmp-heading")?.textContent.includes("greeter")`).catch(async () => {
      await page.press(`button[aria-label="Project"]`);
      await page.type("greeter");
      await page.key("Enter", "Enter", 13);
      await page.waitFor(`document.querySelector(".cmp-heading")?.textContent.includes("greeter")`);
    });
    await send("Move the greeting into its own file");
    await page.waitFor(`!!window.__zuse.view.selectedChatId`);
    await replied("now lives in");
    await send("Add a loud option, with a test");
    await replied("Added a");
    expect(read("src/shout.js") && read("docs/notes.md") === null, "the scripted agent edited the project");
  });
  // Someone edits a file by hand after the last turn.
  const edited = "# greeter\n\nA small command that says hello.\n\nRun `node src/cli.js Ada`.\n";
  write("README.md", edited);
  const before = Object.fromEntries(["README.md", "src/cli.js", "src/greet.js", "src/shout.js", "test/greet.test.js", "docs/notes.md"].map((name) => [name, read(name)]));

  await step("the changes panel before", async () => {
    if (!(await page.eval(`!!document.querySelector("[aria-label='Panel surfaces']")`))) await press("[aria-label*='right panel' i], [aria-label*='panel' i]");
    await press("[aria-label='Add to panel']");
    await press(".ws-add-menu-row", "Changes");
    await page.waitFor(`document.body.innerText.includes("shout.js")`);
    await shot("changes-before");
  });

  await step("the reply's menu", async () => {
    await openMenu("now lives in");
    await page.waitFor(`!document.querySelector(".t-restore-menu [data-disabled]")`);
    await shot("restore-menu");
  });

  await step("the confirmation lists every file", async () => {
    await press(".t-restore-menu .menu-item", "Restore code to here");
    await page.waitFor(`document.querySelectorAll(".t-restore-file").length === 5`);
    const list = await page.eval(`document.querySelector(".t-restore-files").innerText`);
    for (const name of ["README.md", "src/greet.js", "src/shout.js", "test/greet.test.js", "docs/notes.md"]) expect(list.includes(name), `${name} listed in ${list}`);
    expect(await page.eval(`document.querySelector("[role=dialog]").innerText.includes("outside this chat's turns")`), "the hand edit is called out");
    expect(read("README.md") === edited, "nothing changed before confirming");
    await shot("confirm-files");
  });

  await step("restoring puts the files back", async () => {
    await press("[role=dialog] button", "Restore");
    await page.waitFor(marker(false) + ` || ${marker("undefined")}`);
    expect(read("src/greet.js") === GREET, "greet.js is as the first turn left it");
    expect(read("src/shout.js") === null && read("test/greet.test.js") === null, "later files are gone");
    expect(read("docs/notes.md")?.startsWith("# Notes"), "the deleted file is back");
    expect(!read("README.md").includes("Ada"), "the hand edit is not in the folder");
    await page.waitFor(`!document.querySelector("[aria-label='Panel surfaces']").parentElement.parentElement.innerText.includes("shout.js")`);
    await shot("restored-with-undo");
  });

  await step("undo brings everything back exactly", async () => {
    await press(".t-fork-rule .t-link-button", "Undo");
    await page.waitFor(marker(true));
    for (const [name, text] of Object.entries(before)) expect(read(name) === text, `${name} is back`);
    await page.waitFor(`document.body.innerText.includes("Code restore undone")`);
    await page.waitFor(`document.querySelector("[aria-label='Panel surfaces']").parentElement.parentElement.innerText.includes("shout.js")`);
    await shot("after-undo");
  });

  await step("a running turn holds it back, and the agent was told", async () => {
    await send("Run the full test suite");
    await page.waitFor(`window.__zuse.state.sessions[window.__zuse.view.selectedChatId]?.status === "running"`);
    await openMenu("now lives in");
    await page.waitFor(`!!document.querySelector(".t-restore-menu .menu-label")`);
    await shot("unavailable-while-running");
    await page.key("Escape", "Escape", 27);
    await replied("All tests pass");
    const told = readFileSync(prompts, "utf8").trim().split("\n").at(-1);
    console.log(told.slice(0, 900));
    expect(/restor/i.test(told), "the next prompt mentions the restore");
  });

  await step("restore and fork, in the other theme", async () => {
    await page.eval(`(() => { document.documentElement.dataset.theme = document.documentElement.dataset.theme === "light" ? "dark" : "light"; return true })()`);
    await openMenu("now lives in");
    await page.waitFor(`!document.querySelector(".t-restore-menu [data-disabled]")`);
    const source = await page.eval(`window.__zuse.view.selectedChatId`);
    await press(".t-restore-menu .menu-item", "Restore code and fork from here");
    await page.waitFor(`document.querySelectorAll(".t-restore-file").length === 5`);
    await shot("confirm-fork-other-theme");
    await press("[role=dialog] button", "Restore and fork");
    await page.waitFor(`window.__zuse.view.selectedChatId !== ${q(source)}`);
    await page.waitFor(`${texts("assistant")}.length > 0`);
    expect(!(await page.eval(`document.querySelector(".cmp-input").closest("main, .app").innerText.includes("Added a loud option with a test")`)), "the fork ends at the reply");
    expect(read("src/greet.js") === GREET && read("src/shout.js") === null, "the code matches the fork");
    await shot("forked-other-theme");
  });
  const errors = page.errors.filter((e) => !/favicon/.test(e));
  if (errors.length) console.log("console errors:", errors);
} catch (error) {
  if (page) await page.screenshot(join(tmpdir(), "rewind-failed.png")).catch(() => {});
  throw error;
} finally {
  await page?.close();
  await engine?.close();
  if (!process.env.ZUSE_ASSETS) rmSync(assets, { recursive: true, force: true });
  rmSync(scratch, { recursive: true, force: true });
}
