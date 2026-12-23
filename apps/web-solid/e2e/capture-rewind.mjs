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
# Later prompts first: a note about a restore quotes an earlier one.
case "$prompt" in
  *"Generate the messages"*)
    git switch -q -c messages
    for code in de en es fi fr hu it ja ko nl pl pt sv tr; do
      dir="src/localization/generated/messages/production/$code"
      mkdir -p "$dir"
      echo "{ \\"hello\\": \\"$code\\" }" > "$dir/command-line-greeting-messages.json"
    done
    git add -A
    git -c user.name=Fixture -c user.email=fixture@example.invalid commit -qm "Generate the messages"
    ${say("Generated the messages for 14 languages and committed them on a `messages` branch.")};;
  *"Run the full test suite"*)
    sleep 12
    ${say("All tests pass.")};;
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
  await page.waitFor(`!document.querySelector("[aria-label^='Stop']")`, 30000);
  await sleep(1500); // the files are saved just after the reply ends
};
/** Point at the Restore button of the reply containing `text`. */
const aim = async (text) => {
  const row = `[...document.querySelectorAll("[aria-label='Restore code']")].find((b) => { for (let e = b.parentElement; e && !e.querySelector(".cmp-input"); e = e.parentElement) if (e.innerText.includes(${q(text)})) return e.querySelectorAll("[aria-label='Restore code']").length === 1; })`;
  await page.waitFor(`!!${row}`);
  await page.eval(`(() => { const b = ${row}; b.scrollIntoView({ block: "center" }); document.querySelector("[data-rewind]")?.removeAttribute("data-rewind"); b.setAttribute("data-rewind", ""); return true })()`);
  await sleep(300);
  const at = await page.eval(`(() => { const r = document.querySelector("[data-rewind]").getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 } })()`);
  await page.call("Input.dispatchMouseEvent", { type: "mouseMoved", ...at });
};
const openDialog = async (text) => { await aim(text); await page.press("[data-rewind]"); };
const dialog = `document.querySelector("[role=dialog]")?.innerText`;
/** The dialog is gone, and so is the overlay that would take the next click. */
const closed = async () => { await page.waitFor(`!document.querySelector("[role=dialog]")`); await sleep(400); };
const files = (n) => page.waitFor(`document.querySelectorAll(".t-restore-file").length === ${n}`);
const rows = `window.__zuse.state.transcript.messages.flatMap((m) => m.parts).filter((p) => p.kind === "codeRestored").map((p) => [!!p.undone, !!p.canUndo].join())`;
const rowsAre = (...want) => page.waitFor(`JSON.stringify(${rows}) === ${q(JSON.stringify(want))}`);
const changes = `document.querySelector("#ws-surface-changes").innerText`;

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
    await press("[aria-label='Show panel']");
    await page.waitFor(`!!document.querySelector(".ws-right")`);
    await sleep(800); // the panel slides in
    if (!(await page.eval(`!!document.querySelector("#ws-tab-changes")`))) {
      await press("[aria-label='Add to panel']");
      await press(".ws-add-menu-row", "Changes");
    } else await press("#ws-tab-changes");
    await page.waitFor(`${changes}.includes("shout.js")`);
    await shot("changes-before");
  });

  await step("the reply's button", async () => {
    await aim("now lives in");
    await shot("restore-button");
  });

  await step("the confirmation lists every file", async () => {
    await page.press("[data-rewind]");
    await files(5);
    const text = await page.eval(dialog);
    const shown = await page.eval(`[...document.querySelectorAll(".t-restore-path")].map((e) => e.title)`);
    for (const name of ["README.md", "src/greet.js", "src/shout.js", "test/greet.test.js", "docs/notes.md"]) expect(shown.includes(name), `${name} listed in ${text}`);
    expect(text.includes("Also edited outside this chat: README.md."), "the hand edit is named");
    expect(read("README.md") === edited, "nothing changed before confirming");
    await shot("confirm-files");
  });

  await step("restoring puts the files back", async () => {
    await press("[role=dialog] button", "Restore");
    await rowsAre("false,true");
    await closed();
    expect(read("src/greet.js") === GREET, "greet.js is as the first turn left it");
    expect(read("src/shout.js") === null && read("test/greet.test.js") === null, "later files are gone");
    expect(read("docs/notes.md")?.startsWith("# Notes"), "the deleted file is back");
    expect(!read("README.md").includes("Ada"), "the hand edit is not in the folder");
    await page.waitFor(`!${changes}.includes("shout.js")`);
    await shot("restored-with-undo");
  });

  await step("undo asks first once something else changed", async () => {
    write("docs/ideas.md", "Greet in other languages too.\n");
    await press(".t-fork-rule .t-link-button", "Undo");
    await files(6);
    expect((await page.eval(dialog)).includes("Undo the restore?"), "the question names the undo");
    await shot("undo-after-an-edit");
    await press("[role=dialog] button", "Cancel");
    await closed();
    rmSync(file("docs/ideas.md"));
  });

  await step("undo brings everything back exactly, in the same row", async () => {
    await press(".t-fork-rule .t-link-button", "Undo");
    await rowsAre("true,false");
    for (const [name, text] of Object.entries(before)) expect(read(name) === text, `${name} is back`);
    await page.waitFor(`${changes}.includes("shout.js")`);
    expect((await page.eval(`document.querySelectorAll(".t-fork-rule .t-link-button").length`)) === 0, "nothing is left to undo");
    await shot("after-undo");
  });

  await step("a running turn holds it back, and the agent was told", async () => {
    await send("Run the full test suite");
    await page.waitFor(`!!document.querySelector("[aria-label^='Stop']")`);
    await openDialog("now lives in");
    await page.waitFor(`${dialog}?.includes("Couldn't restore code")`);
    await shot("unavailable-while-running");
    await press("[role=dialog] button", "Close");
    await closed();
    await replied("All tests pass");
    const told = readFileSync(prompts, "utf8").trim().split("\n").at(-1);
    expect(told.includes("restored the files in this folder"), "the next prompt mentions the restore");
  });

  await step("a long list, another branch and the other theme", async () => {
    await send("Generate the messages for every language");
    await replied("Generated the messages");
    await page.eval(`(() => { document.documentElement.dataset.theme = document.documentElement.dataset.theme === "light" ? "dark" : "light"; return true })()`);
    await openDialog("now lives in");
    await files(19);
    const text = await page.eval(dialog);
    expect(text.includes("The files were on main then.") && text.includes("Commits stay."), text);
    await shot("long-list-other-theme");
    await press("[role=dialog] button", "Restore");
    await rowsAre("true,false", "false,true");
    await closed();
    expect(read("src/greet.js") === GREET && git("branch", "--show-current").trim() === "messages", "files went back, the branch did not");
    await page.waitFor(`${changes}.includes("greet.js")`);
    await page.eval(`(() => { document.querySelector(".t-fork-rule .t-link-button, [aria-label^='Code restored to']")?.scrollIntoView({ block: "center" }); return true })()`);
    await shot("restored-other-theme");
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
