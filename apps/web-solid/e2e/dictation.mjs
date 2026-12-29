// Dictation in the web client: setup, a spoken recording through the real speech model, and failures.
// Usage: ZUSE_SPEECH_MODEL=/path/model.gguf ZUSE_SPEECH_WAV=/path/speech.wav node e2e/dictation.mjs
// ZUSE_SPEECH_EXPECT is what the text must contain; Tokio, Serde and Postgres are on the word list.
// (ZUSE_SHOTS=/dir saves screenshots, ZUSE_ASSETS reuses a build, ZUSE_THEME=light). Nothing is downloaded.
import { copyFileSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";

const model = process.env.ZUSE_SPEECH_MODEL;
const recording = process.env.ZUSE_SPEECH_WAV;
if (!model || !recording) throw new Error("Set ZUSE_SPEECH_MODEL and ZUSE_SPEECH_WAV");
const shots = process.env.ZUSE_SHOTS;
const source = basename(model).startsWith("whisper") ? "local-multilingual" : "local";
const theme = process.env.ZUSE_THEME ?? "dark";
const scratch = mkdtempSync(join(tmpdir(), "zuse-dictation-"));
mkdirSync(join(scratch, "home"));
const assets = process.env.ZUSE_ASSETS ?? buildApp();
const env = { HOME: join(scratch, "home"), ZUSE_WORKTREES_DIR: join(scratch, "worktrees"), ZUSE_DEVICE_NAME: "studio" };
const prepare = (profile) => {
  mkdirSync(join(profile, "speech"));
  copyFileSync(model, join(profile, "speech", basename(model)));
};
const engine = await startEngine({ assets, env, prepare });
let page;
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const E = (expression) => page.eval(expression);
const shot = async (name) => shots && (await page.screenshot(join(shots, `web-dictation-${name}-${theme}.png`)));
const step = async (name, run) => {
  process.stdout.write(`- ${name} … `);
  await run();
  console.log("ok");
};
const mic = ".dct-mic";
const phase = (wanted) => page.waitFor(`document.querySelector("${mic}")?.dataset.phase === "${wanted}"`, 60_000);
const text = () => E(`document.querySelector(".cmp-input").value`);
const openVoice = async () => {
  await E(`(() => { location.hash = ""; return true })()`);
  await page.key(",", "Comma", 188, process.platform === "darwin" ? 4 : 2);
  await page.waitFor(`document.querySelector("#settings-tab-voice")`);
  await page.press("#settings-tab-voice");
};
const back = async () => {
  await E(`[...document.querySelectorAll("button")].find(e => e.textContent.trim() === "Back to app").click()`);
  await page.waitFor(`document.querySelector("${mic}")`);
};

try {
  page = await openBrowser(engine.url, {
    width: 1100, height: 760,
    args: ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream", `--use-file-for-fake-audio-capture=${recording}%noloop`],
  });
  await page.call("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: theme }] });
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced`);
  await E(`[...document.querySelectorAll("button")].find(e => e.textContent === "Start without a project")?.click()`);
  await page.waitFor(`document.querySelector("${mic}")`);

  await step("a word of the person's own is kept, corrects what sounds like it, and can be removed", async () => {
    const pane = () => E(`document.querySelector(".dct-word-list")?.innerText ?? ""`);
    const add = async (write, heard) => {
      await E(`(() => { document.querySelectorAll(".dct-word-form input")[0].focus(); return true })()`);
      await page.type(write);
      await E(`(() => { document.querySelectorAll(".dct-word-form input")[1].focus(); return true })()`);
      if (heard) await page.type(heard);
      await page.press(".dct-word-form button");
    };
    await openVoice();
    await page.waitFor(`document.querySelector(".dct-word-form")`);
    await add("...");
    await page.waitFor(`document.querySelector(".st-pane [role=alert]")`);
    await shot("word-refused");
    await E(`(() => { document.querySelectorAll(".dct-word-form input")[0].select(); return true })()`);
    await add("struct", "struck");
    await page.waitFor(`document.querySelectorAll(".dct-word").length === 1 && !document.querySelector(".st-pane [role=alert]")`);
    for (const [write, heard] of [["Serde"], ["Postgres", "posters"], ["Tokio"]]) {
      const before = await E(`document.querySelectorAll(".dct-word").length`);
      await add(write, heard);
      await page.waitFor(`document.querySelectorAll(".dct-word").length === ${before + 1}`);
    }
    if (!(await pane()).startsWith("Tokio")) throw new Error(`unexpected list: ${await pane()}`);
    await shot("words");
    await page.press(`.dct-word button[aria-label="Remove struct"]`);
    await page.waitFor(`document.querySelectorAll(".dct-word").length === 3`);
  });

  await step("speech becomes text at the caret and keeps the draft", async () => {
    // The model under test, also on a Mac that would listen by itself.
    await page.press(".st-select");
    await page.waitFor(`document.querySelector('.st-select-item[data-key="${source}"]')`);
    await sleep(300);
    await page.press(`.st-select-item[data-key="${source}"]`);
    await page.waitFor(`!document.querySelector(".st-select-item")`);
    await back();
    await E(`(() => { document.querySelector(".cmp-input").focus(); return true })()`);
    await page.type("Please: ");
    await page.press(mic);
    await phase("listening");
    await sleep(Number(process.env.ZUSE_SPEECH_SECONDS ?? 8) * 1000);
    await shot("listening");
    const began = Date.now();
    await page.press(mic);
    await sleep(120);
    await shot("transcribing");
    await phase("idle");
    const written = await text();
    if (!written.startsWith("Please: ") || written.length < 20 || !written.includes(process.env.ZUSE_SPEECH_EXPECT ?? "")) throw new Error(`unexpected draft: ${written}`);
    console.log(`\n    ${Date.now() - began} ms: ${written}`);
    await shot("text");
  });

  await step("Settings says where the audio goes and removes the model", async () => {
    await openVoice();
    await page.waitFor(`document.querySelector(".st-pane")?.innerText.includes("Audio goes only to studio")`);
    await shot("settings");
    await page.press(".st-select");
    await sleep(300);
    await shot("choices");
    await page.key("Escape", "Escape", 27);
    await E(`[...document.querySelectorAll(".st-pane button")].find(e => e.textContent === "Remove").click()`);
    await page.waitFor(`document.querySelector(".st-pane").innerText.includes("Download")`);
    await sleep(200);
    await shot("removed");
  });
  await step("without the model, the first press asks before downloading it", async () => {
    await back();
    await page.press(mic);
    await page.waitFor(`document.querySelector(".dct-setup")?.innerText.includes("Download")`);
    await sleep(300);
    await shot("setup");
    await page.key("Escape", "Escape", 27);
    await page.waitFor(`!document.querySelector(".dct-setup")`);
  });

  if (page.errors.length) throw new Error(`page errors:\n${page.errors.join("\n")}`);
  console.log("dictation ok");
} catch (error) {
  await shot("failed");
  throw error;
} finally {
  await page?.close();
  await engine.close();
  rmSync(scratch, { recursive: true, force: true });
}
