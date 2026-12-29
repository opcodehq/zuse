// The offer to compact a long chat that Claude no longer has cached, against a disposable engine whose clock moves ahead.
// Usage: node e2e/compact-idle.mjs   (ZUSE_SHOTS=/dir saves screenshots, ZUSE_ASSETS reuses a build; Linux with a C compiler)
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { agentPath } from "./composer-fixture.mjs";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";

const scratch = mkdtempSync(join(tmpdir(), "zuse-compact-"));
const clock = join(scratch, "ahead");
const prompts = join(scratch, "prompts");
mkdirSync(join(scratch, "home"));
writeFileSync(prompts, "");
/** While this file exists, the agent can't compact. */
const tooShort = join(scratch, "too-short");

/** The engine's clock runs ahead by the seconds in `clock`. */
const shim = join(scratch, "clock.so");
writeFileSync(join(scratch, "clock.c"), `#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdio.h>
#include <time.h>
int clock_gettime(clockid_t id, struct timespec *now) {
  static int (*real)(clockid_t, struct timespec *);
  if (!real) real = dlsym(RTLD_NEXT, "clock_gettime");
  int result = real(id, now);
  if (id == CLOCK_REALTIME) {
    long ahead = 0;
    FILE *file = fopen("${clock}", "r");
    if (file) { if (fscanf(file, "%ld", &ahead) != 1) ahead = 0; fclose(file); }
    now->tv_sec += ahead;
  }
  return result;
}
`);
execFileSync("cc", ["-shared", "-fPIC", "-o", shim, join(scratch, "clock.c"), "-ldl"]);

const line = (event) => `printf '%s\\n' '${JSON.stringify(event).replace(/'/g, "'\\''")}'`;
const reply = (text, usage) => [
  line({ type: "stream_event", event: { type: "content_block_delta", index: 0, delta: { type: "text_delta", text } } }),
  line({ type: "assistant", message: { role: "assistant", model: "fixture", content: [{ type: "text", text }], usage } }),
  line({ type: "result", subtype: "success", session_id: "fixture", is_error: false, result: text, usage: { input_tokens: 1, output_tokens: 1 }, modelUsage: { fixture: { contextWindow: 1000000 } } }),
].join("; ");
const long = { input_tokens: 5, cache_read_input_tokens: 238000, cache_creation_input_tokens: 3400, cache_creation: { ephemeral_1h_input_tokens: 0, ephemeral_5m_input_tokens: 3400 }, output_tokens: 12 };

/** Answers with a long chat that is cached for five minutes, and compacts when told to. */
function writeAgent(path) {
  // Moved into place: the engine may be running the one that is there.
  const next = `${path}.next`;
  writeFileSync(next, `#!/bin/sh
case "$*" in *--version*) echo '2.1.0'; exit 0;; esac
while IFS= read -r prompt; do
  case "$prompt" in
    *'"subtype":"initialize"'*)
      id=$(printf '%s' "$prompt" | sed -n 's/.*"request_id":"\\([^"]*\\)".*/\\1/p')
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{"commands":[]}}}\\n' "$id"
      [ "$id" = "zuse-command-probe" ] && exit 0; continue;;
    *'"type":"user"'*) ;;
    *) continue;;
  esac
  printf '%s\\n' "$prompt" >> '${prompts}'
  uuid=$(printf '%s' "$prompt" | sed -n 's/.*"uuid":"\\([^"]*\\)".*/\\1/p')
  # As the real one does, so the engine knows which turn a result ends.
  told() { printf '{"type":"command_lifecycle","command_uuid":"%s","state":"%s"}\\n' "$uuid" "$1"; }
  told started
  ${line({ type: "system", subtype: "init", session_id: "fixture", model: "fixture", tools: [] })}
  case "$prompt" in
    */compact*)
      ${line({ type: "system", subtype: "status", status: "compacting" })}; sleep 2
      if [ -e '${tooShort}' ]; then
        ${line({ type: "system", subtype: "status", status: null, compact_result: "failed", compact_error: "Not enough messages to compact." })}
        ${line({ type: "result", subtype: "success", session_id: "fixture", is_error: false, result: "", usage: { input_tokens: 0, output_tokens: 0 } })}
        told completed; continue
      fi
      ${line({ type: "system", subtype: "compact_boundary", compact_metadata: { trigger: "manual", pre_tokens: 241400, post_tokens: 9200 } })}
      ${line({ type: "result", subtype: "success", session_id: "fixture", is_error: false, result: "", usage: { input_tokens: 0, output_tokens: 0 }, modelUsage: { fixture: { contextWindow: 1000000 } } })};;
    *) ${reply("The importer now uses the new parser, and its tests pass.", long)};;
  esac
  told completed
done
`);
  chmodSync(next, 0o700);
  renameSync(next, path);
}

const COMPACT = `document.querySelector(".cmp-compact")`;
const ROW = `document.querySelector('button[aria-label^="Compact long Claude chats"]')`;
const LINE = `[...document.querySelectorAll(".t-compaction")].at(-1)`;
const DRAFT = "Now add a benchmark for it";
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const shot = async (page, name) => {
  if (!process.env.ZUSE_SHOTS) return;
  for (const scheme of ["dark", "light"]) {
    await page.call("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: scheme }] });
    await sleep(300);
    await page.screenshot(join(process.env.ZUSE_SHOTS, `web-${name}-${scheme}.png`));
  }
};
const pick = async (page, choice) => {
  await page.press(`button[aria-label^="Compact long Claude chats"]`);
  await page.waitFor(`[...document.querySelectorAll("[role=option]")].some((e) => e.innerText === "${choice}")`);
  if (choice === "Before the cache expires") await shot(page, "choices");
  await page.eval(`([...document.querySelectorAll("[role=option]")].find((e) => e.innerText === "${choice}").setAttribute("data-pick", ""), true)`);
  await page.press("[data-pick]");
  await page.waitFor(`${ROW}.innerText.includes("${choice}")`);
};
const settings = async (page) => {
  await page.click('[aria-label="Settings"]');
  await page.waitFor(`!!${ROW}`);
  await page.eval(`(${ROW}.scrollIntoView({ block: "center" }), true)`);
};

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets, env: { HOME: join(scratch, "home"), LD_PRELOAD: shim } });
let page;
try {
  writeAgent(agentPath(engine.root));
  page = await openBrowser(engine.url, { width: 1280, height: 820 });
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
  mkdirSync(join(scratch, "demo"));
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "compact-space", deviceId, path: join(scratch, "demo"), name: "demo", gitDetected: false });
  await engine.rpc("Mutate", { op: "createChat", chatId: "compact-chat", spaceId: "compact-space", branch: null, config: { harness: "claude-code", model: "claude-sonnet-5", reasoning: null, sandbox: "workspace-write" } });
  await engine.rpc("Mutate", { op: "renameChat", chatId: "compact-chat", title: "Move the importer" });
  const row = '[data-chat-id="compact-chat"] .sb-row-open';
  await page.waitFor(`!!document.querySelector('${row}')`);
  await page.press(row);
  await page.waitFor(`window.__zuse.view.selectedChatId === "compact-chat" && !!document.querySelector(".cmp-input")`);
  await page.eval(`(document.querySelector(".cmp-input").focus(), true)`);
  await page.type("Move the importer to the new parser");
  await page.key("Enter", "Enter", 13);
  await page.waitFor(`window.__zuse.state.transcript?.contextUsage?.cachedUntil > Date.now() && window.__zuse.state.sessions["compact-chat"]?.status === "idle"`);
  assert.equal(await page.eval(`!!${COMPACT}`), false, "nothing is offered while the chat is cached");
  await shot(page, "cached");

  writeFileSync(clock, "360");
  // The engine looks at the clock every 30 seconds.
  await page.waitFor(`!!${COMPACT}`, 45_000);
  await page.type(DRAFT);
  await shot(page, "offer");
  await page.press(".cmp-compact");
  await page.waitFor(`!!document.querySelector(".cmp-compact-ask .btn")`);
  await sleep(300);
  await shot(page, "confirm");
  assert.doesNotMatch(readFileSync(prompts, "utf8"), /\/compact/, "opening the card sends nothing");
  await page.press(".cmp-compact-ask .btn");
  await page.waitFor(`${LINE}?.innerText === "Compacting context…"`);
  await shot(page, "compacting");
  await page.waitFor(`!${COMPACT} && ${LINE}.innerText.replace(/\\s+/g, " ") === "Context compacted 241.4K → 9.2K tokens" && window.__zuse.state.transcript.contextUsage.tokens === 9200 && window.__zuse.state.sessions["compact-chat"].status === "idle"`);
  assert.equal(await page.eval(`document.querySelector(".cmp-input").value`), DRAFT, "the draft stays");
  assert.match(readFileSync(prompts, "utf8").trim().split("\n").at(-1), /\/compact/);
  assert.equal(await page.eval(`document.querySelector(".t-root").innerText.includes("tool call")`), false, "a compaction is not a tool call");
  await shot(page, "compacted");
  writeFileSync(tooShort, "");
  await page.eval(`(document.querySelector(".cmp-input").focus(), document.querySelector(".cmp-input").select(), true)`);
  await page.type("/compact");
  await page.key("Escape", "Escape", 27);
  await page.key("Enter", "Enter", 13);
  await page.waitFor(`${LINE}.innerText === "Couldn't compact context"`);
  await shot(page, "compact-failed");

  await settings(page);
  await shot(page, "settings");
  await pick(page, "Before the cache expires");
  await shot(page, "settings-before");
  await pick(page, "Never");
  assert.equal(JSON.parse(readFileSync(join(engine.root, "profile", "harness-prefs.json"), "utf8")).compactIdle.when, "never");
  assert.deepEqual(page.errors, []);
  console.log("compact-idle: ok");
} finally {
  await page?.close();
  await engine.close();
  rmSync(scratch, { recursive: true, force: true });
}
