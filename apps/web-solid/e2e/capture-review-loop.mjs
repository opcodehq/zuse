// The review loop from the composer to its end, against a real engine and checkout. One fixture CLI plays both
// agents: the writer changes a file, the reviewer (started in plan mode) answers in the review format.
// Usage: node e2e/capture-review-loop.mjs   (ZUSE_ASSETS reuses a build, ZUSE_PREVIEW_OUT picks the folder)
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const out = process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/web-review-loop", import.meta.url).pathname;
mkdirSync(out, { recursive: true });
const scratch = mkdtempSync(join(tmpdir(), "zuse-review-loop-"));
const project = join(scratch, "photo-app");
const home = join(scratch, "home");
mkdirSync(join(project, "src"), { recursive: true });
mkdirSync(home);

const upload = (body) => `export async function upload(file: File) {\n${body}}\n`;
const START = upload("  await send(file);\n");
writeFileSync(join(project, "src/upload.ts"), START);
const git = (...args) => execFileSync("git", ["-c", "user.name=Fixture", "-c", "user.email=fixture@example.com", ...args], { cwd: project });
git("init", "-q", "-b", "main");
git("add", ".");
git("commit", "-qm", "Start");

/** What each agent says and writes, by what the prompt asks and which round it is. */
function agent() {
  const { createInterface } = require("node:readline");
  const { writeFileSync } = require("node:fs");
  const args = process.argv.slice(2);
  if (args.includes("--version")) return console.log("2.1.0");
  const emit = (event) => console.log(JSON.stringify(event));
  const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const lines = createInterface({ input: process.stdin });
  let started = false;
  lines.on("line", async (line) => {
    const message = JSON.parse(line);
    if (message.request?.subtype === "initialize") {
      emit({ type: "control_response", response: { subtype: "success", request_id: message.request_id, response: { commands: [] } } });
      if (message.request_id === "zuse-command-probe") process.exit(0);
      return;
    }
    if (started || message.type !== "user") return;
    started = true;
    const prompt = JSON.stringify(message.message.content);
    const reviewing = args[args.indexOf("--permission-mode") + 1] === "plan";
    const size = prompt.includes("10 MB");
    const second = prompt.includes("round 2 of");
    const fixing = !reviewing && prompt.includes("A second model reviewed your last change (round");
    // Later requests; what they change and what the reviewer says matters less than how the round ends.
    const later = [
      ["Show upload progress", "  await send(file, { onProgress });\n", "`upload()` now reports progress.", "The callback is passed through."],
      ["Log each upload", "  console.info(\"upload\");\n  await send(file);\n", "Each upload is now logged.", ""],
      ["Log the file size too", "  console.info(\"upload\", file.size);\n  await send(file);\n", "The log now has the file size.", ""],
      ["Use debug level", "  console.debug(\"upload\", file.size);\n  await send(file);\n", "The log is at debug level now.", "The log is quiet by default.\n\nVerdict: clean"],
    ].filter(([asked]) => prompt.includes(asked)).at(-1);
    emit({ type: "system", subtype: "init", session_id: "fixture", model: "fixture", tools: [] });
    await wait(reviewing ? 6000 : fixing ? 4000 : 800);
    let reply;
    if (later) {
      if (!reviewing) writeFileSync("src/upload.ts", `export async function upload(file: File) {\n${later[1]}}\n`);
      reply = later[reviewing ? 3 : 2];
    } else if (reviewing && size) reply = second
      ? "The message is right now, but the limit still runs after the file is read.\n\n- [Blocking] src/upload.ts:2 Large files are read before the check. A 2 GB file still fills memory before it is refused. Check file.size first.\n\nVerdict: changes needed"
      : "I read the change and the callers of upload().\n\n- [Blocking] src/upload.ts:2 The limit uses 1000 instead of 1024. A 10 MB file is refused.\n- [Blocking] src/upload.ts:3 The error has no message. The person only sees that the upload failed.\n\nVerdict: changes needed";
    else if (reviewing) reply = second
      ? "The wait now grows between attempts, and the last error reaches the caller.\n\nVerdict: clean"
      : "I read the change and the callers of upload().\n\n- [Blocking] src/upload.ts:5 The last error is swallowed. After three failed attempts the function returns normally, so the caller shows a success message.\n- [Note] src/upload.ts:4 No wait between attempts. A short pause gives a busy server time to recover.\n\nVerdict: changes needed";
    else {
      const body = size
        ? fixing ? "  const bytes = await file.arrayBuffer();\n  if (bytes.byteLength > 10 * 1024 * 1024) throw new Error(\"Files must be 10 MB or smaller.\");\n  await send(file);\n" : "  const bytes = await file.arrayBuffer();\n  if (bytes.byteLength > 10 * 1000 * 1000) throw new Error();\n  await send(file);\n"
        : fixing ? "  for (let attempt = 1; ; attempt++) {\n    try { return await send(file); } catch (error) { if (attempt === 3) throw error; }\n    await wait(attempt * 500);\n  }\n" : "  for (let attempt = 0; attempt < 3; attempt++) {\n    try { return await send(file); } catch {}\n  }\n";
      writeFileSync("src/upload.ts", `export async function upload(file: File) {\n${body}}\n`);
      reply = size
        ? fixing ? "The limit is now 10 × 1024 × 1024 bytes, and the error says what to do." : "Uploads over 10 MB are now refused in `src/upload.ts`."
        : fixing ? "That was right. The last error now reaches the caller, and each attempt waits a little longer than the one before." : "Failed uploads are now tried up to three times in `src/upload.ts`.";
    }
    for (const text of reply.match(/[^]{1,24}/g)) emit({ type: "stream_event", event: { type: "content_block_delta", index: 0, delta: { type: "text_delta", text } } });
    emit({ type: "assistant", message: { role: "assistant", model: "fixture", content: [{ type: "text", text: reply }], usage: { input_tokens: 30000, output_tokens: 10 } } });
    emit({ type: "result", subtype: "success", session_id: "fixture", is_error: false, result: reply, usage: { input_tokens: 1, output_tokens: 1 }, modelUsage: { fixture: { contextWindow: 200000 } } });
    process.exit(0);
  });
}

const assets = process.env.ZUSE_ASSETS ?? buildApp();
let engine;
let page;
let shots = 0;
const q = JSON.stringify;
const settle = () => new Promise((resolve) => setTimeout(resolve, 450));
const shot = async (name) => { await settle(); await page.screenshot(join(out, `${String(++shots).padStart(2, "0")}-${name}.png`)); };
/** A real click on the element of `selector` whose text starts with `label`. */
async function pressText(selector, label) {
  const find = `[...document.querySelectorAll(${q(selector)})].find((e) => e.textContent.trim().startsWith(${q(label)}))`;
  await page.waitFor(`!!(${find})`);
  await page.eval(`(${find}).setAttribute("data-capture", ""); true`);
  await page.press("[data-capture]");
  await page.eval(`document.querySelectorAll("[data-capture]").forEach((e) => e.removeAttribute("data-capture")); true`);
}
const rows = `[...document.querySelectorAll(".t-notice")].filter((e) => e.querySelector(".t-notice-label")?.textContent.startsWith("Review ")).map((e) => e.querySelector(".t-notice-value").textContent)`;
const lastRow = (text, timeout = 40000) => page.waitFor(`(${rows}).at(-1)?.includes(${q(text)})`, timeout);
const send = async (text) => { await page.eval(`document.querySelector(".cmp-input").focus(); true`); await page.type(text); await page.key("Enter", "Enter", 13); };

try {
  engine = await startEngine({
    assets,
    env: { HOME: home },
    prepare: (profile) => {
      const cli = join(profile, "../bin/claude");
      writeFileSync(cli, `#!${process.execPath}\n(${agent})();\n`);
      chmodSync(cli, 0o700);
    },
  });
  const { deviceId } = await engine.rpc("EngineInfo");
  // Automatic would pick another agent installed on this machine, and that one is no fixture.
  for (const { id, enabled } of await engine.rpc("ListHarnesses")) if (enabled !== false && id !== "claude-code") await engine.rpc("SetHarnessEnabled", { harness: id, enabled: false }).catch(() => {});
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "photo-app", deviceId, path: project, name: "photo-app", gitDetected: true });
  page = await openBrowser(engine.url, { width: 1440, height: 900 });
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.spaces["photo-app"]`);
  await page.waitFor(`!!document.querySelector(".cmp-input") && !!document.querySelector(".cmp-model-label")`);
  const chip = '.cmp-chip[aria-label^="Review loop"]';
  const item = `[...document.querySelectorAll(".cmp-menu-row")].find((e) => e.querySelector(".cmp-menu-title")?.textContent === "Review loop")`;
  await page.press('.cmp-key[aria-label="Add to message"]');
  await page.waitFor(`(${item})?.hasAttribute("data-disabled") && (${item}).textContent.includes("Needs a Git project")`);
  await page.key("Escape", "Escape", 27);
  await page.waitFor(`!(${item})`);
  await pressText(".cmp-tray-chip", "No project");
  await pressText(".cmp-menu-row", "photo-app");
  await page.waitFor(`window.__zuse.view.draftProjectPath === ${q(project)}`);

  // Turning it on, and what it can be set to.
  await page.press('.cmp-key[aria-label="Add to message"]');
  await page.waitFor(`!!(${item})`);
  await shot("turn-it-on-in-the-add-menu");
  await pressText(".cmp-menu-row", "Review loop");
  await page.waitFor(`!!document.querySelector(${q(chip)})`);
  await settle();
  assert.equal(await page.eval(`!!document.querySelector(".review-menu")`), false, "turning it on opens no menu");
  await page.press(chip);
  await page.waitFor(`!!document.querySelector(".review-menu")`);
  await shot("reviewer-and-rounds");
  await page.press(chip);
  await page.waitFor(`!document.querySelector(".review-menu")`);

  // Findings, then clean, with the reviewer left on Automatic.
  await send("Retry failed uploads up to three times");
  await lastRow("Reviewing the change…");
  await page.press(chip);
  await page.waitFor(`document.querySelector(".review-menu")?.textContent.includes("Stop this review")`);
  await shot("stop-or-turn-off-while-it-runs");
  await page.press(".review-menu .model-select-trigger");
  await page.waitFor(`document.querySelectorAll(".model-select-row").length > 1`);
  await shot("choose-the-reviewer");
  const list = await page.eval(`(({ top, bottom }) => ({ top, bottom }))(document.querySelector(".model-select-popover").getBoundingClientRect())`);
  assert.ok(list.top >= 0 && list.bottom <= 900, "the reviewer list stays in the window");
  // The model list finishes closing first; until then Escape is its own.
  await page.key("Escape", "Escape", 27);
  await settle();
  await page.key("Escape", "Escape", 27);
  await page.waitFor(`!document.querySelector(".review-menu")`);
  await lastRow("1 finding sent to the agent, 1 note");
  await page.waitFor(`document.querySelector('.cmp-chip[aria-label^="Review loop"] .cmp-chip-text')?.textContent === "Fixing 1 of 2"`);
  await shot("findings-go-back-to-the-agent");
  await lastRow("Clean");
  const chat = await page.eval(`window.__zuse.view.selectedChatId`);
  assert.deepEqual(await page.eval(`(${rows}).length`), 2);
  await shot("clean-after-the-fix");
  const theme = await page.eval(`document.documentElement.dataset.theme ?? ""`);
  await page.eval(`document.documentElement.dataset.theme = ${q(theme === "light" ? "dark" : "light")}; true`);
  await page.press(chip);
  await page.waitFor(`!!document.querySelector(".review-menu")`);
  await shot("other-theme");
  await page.press(chip);
  await page.eval(`document.documentElement.dataset.theme = ${q(theme)}; true`);

  // The reviewer's own conversation.
  await pressText(".t-notice-action", "Open");
  await page.waitFor(`window.__zuse.view.selectedChatId !== ${q(chat)} && document.body.textContent.includes("The last error is swallowed")`);
  await shot("the-reviewers-conversation");
  const reviewer = await page.eval(`window.__zuse.view.selectedChatId`);
  assert.equal(await page.eval(`window.__zuse.state.chats[${q(reviewer)}].config.plan`), true, "the reviewer can't change files");

  // Findings left at the limit.
  await page.click(`.sb-row[data-chat-id="${chat}"]`);
  await page.waitFor(`window.__zuse.view.selectedChatId === ${q(chat)} || !!document.querySelector('[role=tab]')`);
  if (await page.eval(`window.__zuse.view.selectedChatId`) !== chat) await page.eval(`document.querySelector('[role=tab]').click(); true`);
  await page.waitFor(`window.__zuse.view.selectedChatId === ${q(chat)} && (${rows}).length === 2`);
  await send("Refuse uploads larger than 10 MB");
  await lastRow("Stopped after 2 rounds, 1 finding left", 60000);
  await shot("stopped-at-the-limit");

  // The other ways a round ends.
  await send("Show upload progress");
  await lastRow("Review failed: the reviewer gave no verdict");
  await send("Log each upload");
  await lastRow("Reviewing the change…");
  await page.press(chip);
  await pressText(".review-menu .cmp-menu-row", "Stop this review");
  await lastRow("Stopped");
  await send("Log the file size too");
  await lastRow("Reviewing the change…");
  await send("Use debug level for these logs");
  await lastRow("Clean");
  assert.deepEqual((await page.eval(rows)).slice(-4).map((text) => text.split(" · ")[1]), ["Review failed: the reviewer gave no verdict", "Stopped", "Stopped by your message", "Clean"]);
  await shot("failed-and-stopped-reviews");

  // The default for new chats.
  await page.eval(`window.__zuse.navigate?.({ kind: "settings" }); true`);
  if (!(await page.eval(`!!document.querySelector(".st-title, .st-nav")`))) await page.key(",", "Comma", 188, 2);
  await pressText("nav a, nav button, .st-nav button, .st-nav a, [role=tab]", "Default models");
  await page.waitFor(`!!document.querySelector('.toggle[aria-label="Review loop"]')`);
  await shot("default-off");
  await page.press('.toggle[aria-label="Review loop"]');
  await page.waitFor(`document.querySelector('.toggle[aria-label="Review loop"]').getAttribute("aria-checked") === "true" && !!document.querySelector('.st-segmented[aria-label="Rounds"]')`);
  await shot("default-for-new-chats");
  assert.equal((await engine.rpc("GetReviewLoopDefaults")).enabled, true);
  assert.deepEqual(page.errors.filter((e) => !/favicon/i.test(e)), [], "the page logs no errors");
  console.log(`review loop: ${shots} captures in ${out}`);
} catch (error) {
  await page?.screenshot(join(scratch, "../zuse-review-loop-failure.png")).catch(() => {});
  console.error(engine?.log().slice(-3000));
  throw error;
} finally {
  await page?.close().catch(() => {});
  await engine?.close();
  if (!process.env.ZUSE_ASSETS) rmSync(assets, { recursive: true, force: true });
  rmSync(scratch, { recursive: true, force: true });
}
