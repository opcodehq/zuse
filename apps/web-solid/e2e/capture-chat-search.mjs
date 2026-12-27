// Search over chat messages, end to end: a real engine indexes chats written by a scripted agent, and the
// built app finds them from the palette and opens the chat at the match. Saves a screenshot per state.
// Usage: node e2e/capture-chat-search.mjs   (ZUSE_SHOTS=/dir picks the folder, ZUSE_ASSETS reuses a build)
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, cpSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { agentPath } from "./composer-fixture.mjs";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";

const scratch = mkdtempSync(join(tmpdir(), "zuse-chat-search-"));
const shots = process.env.ZUSE_SHOTS ?? join(scratch, "shots");
mkdirSync(shots, { recursive: true });
const project = join(scratch, "atlas");
mkdirSync(join(project, "crates/sync/src"), { recursive: true });
writeFileSync(join(project, "crates/sync/src/retry.rs"), "pub fn next_delay() {}\n");
const git = (...args) => execFileSync("git", ["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", ...args], { cwd: project });
git("init", "-q", "-b", "main");
git("add", ".");
git("commit", "-qm", "init");
mkdirSync(join(scratch, "home"));
process.env.ZUSE_WORKTREES_DIR = join(scratch, "worktrees");
process.env.PATH = "/usr/local/bin:/usr/bin:/bin";

const filler = (topic) =>
  [
    `Here is where ${topic} stands.`,
    "The change is small and stays inside the module that already owns it.",
    "- Callers keep the same signature\n- Nothing on disk changes shape\n- The old path stays until the next release",
    "I ran the unit tests for the module and they pass. The slower browser checks are still running, so I will report those once they finish.",
  ].join("\n\n");

/** Each turn: what the person writes, and what the agent answers. `note` is said before a tool call. */
const chats = [
  {
    id: "search-uploads",
    title: "Uploads stall on hotel Wi-Fi",
    turns: [
      ["Large uploads never finish when the connection drops for a second.", filler("the upload stall")],
      [
        "What decides how long we wait before trying again?",
        "The wait lives in `crates/sync/src/retry.rs`. It doubles after every failure and never resets, so one short drop leaves the upload idle for minutes.\n\n```rust\npub fn next_delay(failures: u32) -> Duration {\n    BASE_DELAY * 2u32.pow(failures.min(MAX_DOUBLINGS))\n}\n```\n\nI suggest an **exponential backoff with jitter**, reset after the first chunk that gets through.",
        "Reading the retry code first. The rate limiter is not involved here.",
      ],
      ["Do that, and keep the old limit.", filler("the reset")],
      ["Can you also log how often we retry?", filler("the retry counter")],
      ["Anything left before this can go out?", filler("the release check")],
    ],
  },
  {
    id: "search-webhook",
    title: "Webhook signature check",
    turns: [["Reject webhooks with an old timestamp.", "Done: `verifySignature` now refuses anything older than five minutes. The provider retries with exponential backoff, so a rejected delivery comes back with a fresh timestamp."]],
  },
  {
    id: "search-billing",
    title: "Invoice rounding",
    turns: [["Totals are off by one cent for some customers.", "Each line was rounded before adding. Now the total is rounded once, at the end. A backoff was not needed because nothing here calls out."]],
  },
  {
    id: "search-limits",
    title: "Limit sign-in attempts",
    turns: [["Add a rate limiter to the sign-in form, five tries a minute.", "Added. The sixth try within a minute shows when the next one is allowed."]],
  },
  { id: "search-docs", title: "Upload guide for new hires", turns: [["Write a short page on how uploads work.", "The page covers chunks, resuming and where finished files go."]] },
  { id: "search-gallery", title: "Photo gallery loads slowly", turns: [["Show the photo while its upload is still running.", "The gallery shows the local copy until the upload is done."]] },
  {
    id: "search-old",
    title: "Queue worker rewrite after the connection pool ran dry twice in one week",
    archived: true,
    turns: [["Why did the queue worker fall over last spring?", "Every worker retried at the same moment. The thundering herd emptied the connection pool, and nothing recovered until the workers were restarted by hand."]],
  },
];

/** The agent answers each known prompt from `chats`. Main-agent text reaches the transcript as stream deltas. */
function agentScript() {
  const line = (event) => `printf '%s\\n' '${JSON.stringify(event).replace(/'/g, "'\\''")}'`;
  const text = (body) => [
    line({ type: "stream_event", event: { type: "content_block_delta", index: 0, delta: { type: "text_delta", text: body } } }),
    line({ type: "assistant", message: { role: "assistant", model: "fixture", content: [{ type: "text", text: body }], usage: { input_tokens: 20000, output_tokens: 50 } } }),
  ];
  const tool = [
    line({ type: "assistant", message: { role: "assistant", model: "fixture", content: [{ type: "tool_use", id: "read-1", name: "Read", input: { file_path: "crates/sync/src/retry.rs" } }] } }),
    line({ type: "user", message: { role: "user", content: [{ type: "tool_result", tool_use_id: "read-1", content: "pub fn next_delay() {} // toolonlyword" }] } }),
  ];
  const arms = chats.flatMap((chat) =>
    chat.turns.map(([prompt, reply, note]) =>
      `  *'${prompt.replace(/'/g, "'\\''")}'*)\n${[...(note ? [...text(note), ...tool] : []), ...text(reply), line({ type: "result", subtype: "success", session_id: "fixture", is_error: false, result: reply })].join("\n")};;`,
    ),
  );
  return `#!/bin/sh
case "$*" in *--version*) echo '2.1.0'; exit 0;; esac
while IFS= read -r prompt; do
  case "$prompt" in *'"subtype":"initialize"'*) continue;; *) break;; esac
done
${line({ type: "system", subtype: "init", session_id: "fixture", model: "fixture", tools: [] })}
case "$prompt" in
${arms.join("\n")}
esac
`;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const assets = process.env.ZUSE_ASSETS ?? buildApp();
let engine, page;
try {
  engine = await startEngine({ assets, env: { HOME: join(scratch, "home") } });
  writeFileSync(agentPath(engine.root), agentScript());
  chmodSync(agentPath(engine.root), 0o700);
  page = await openBrowser(engine.url);
  const E = (expression) => page.eval(expression);
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced`);
  const deviceId = await E(`window.__zuse.state.localDeviceId`);
  const mutate = (op, params) => engine.rpc("Mutate", { op, ...params });
  await mutate("createSpace", { spaceId: "search-space", deviceId, path: project, name: "atlas", gitDetected: true });

  const config = { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" };
  for (const chat of chats) {
    await mutate("createChat", { chatId: chat.id, spaceId: "search-space", branch: "main", config });
    await mutate("renameChat", { chatId: chat.id, title: chat.title });
    let messages = 0;
    for (const [prompt] of chat.turns) {
      await engine.rpc("QueueMessage", { chatId: chat.id, text: prompt });
      messages += 2;
      for (let i = 0; ; i++) {
        const { reset } = await engine.rpc("WatchDocMessages", { chatId: chat.id });
        if (reset?.filter((m) => m.status !== "streaming").length >= messages) break;
        if (i > 200) throw new Error(`no reply in ${chat.id}`);
        await sleep(100);
      }
    }
    if (chat.archived) await mutate("setChatArchived", { chatId: chat.id, archived: true });
  }

  const search = (query) => engine.rpc("SearchMessages", { query });
  for (let i = 0; !(await search("thundering herd")).hits.length; i++) {
    if (i > 150) throw new Error("the chats were not indexed");
    await sleep(200);
  }
  assert.equal((await search("toolonlyword")).hits.length, 0, "tool output is not searched");

  let shot = 0;
  const capture = async (name) => {
    await sleep(350);
    await page.screenshot(join(shots, `${String(++shot).padStart(2, "0")}-${name}.png`));
    console.log("captured", name);
  };
  const open = async () => {
    await page.key("k", "KeyK", 75, 2);
    await page.waitFor(`document.activeElement?.getAttribute("aria-controls") === "x-palette-list"`);
  };
  const type = async (text) => {
    await E(`document.activeElement.select()`);
    await page.type(text);
  };
  const list = `document.querySelector("#x-palette-list").innerText`;
  const found = (text) => page.waitFor(`${list}.includes(${JSON.stringify(text)})`);
  /** Choose the message row holding `text`, as a click does. */
  const choose = async (text) => {
    await E(`(() => { const row = [...document.querySelectorAll("#x-palette-list [role=option]")].find((e) => e.innerText.includes(${JSON.stringify(text)}) && e.querySelector(".x-row-sub")); row.setAttribute("data-pick", ""); return true })()`);
    await page.press("[data-pick]");
  };
  /** The chat shows, with the active match marked and on screen. */
  const landed = (chatId, text) =>
    page.waitFor(`(() => {
      if (window.__zuse.view.selectedChatId !== ${JSON.stringify(chatId)}) return false;
      const range = [...(CSS.highlights.get("t-find-active") ?? [])][0];
      if (!range || range.toString().toLowerCase() !== ${JSON.stringify(text.toLowerCase())}) return false;
      const box = range.getBoundingClientRect();
      return box.height > 0 && box.top > 40 && box.bottom < innerHeight - 100;
    })()`);

  await mutate("markChatSeen", { chatId: "search-docs" }).catch(() => {});
  await open();
  await type("up");
  await found("Upload guide");
  assert.ok(!(await E(list)).includes("Messages"), "two letters search titles only");
  await capture("short-query-titles-only");

  await type("upload");
  await found("upload is still running");
  assert.equal(await E(`document.querySelectorAll("#x-palette-list [aria-label=Messages] [role=option]").length`), 3, "a chat is listed once");
  await capture("message-results");

  await type('"rate limiter"');
  await found("rate limiter");
  await capture("quoted-phrase");

  await type("sync/src/retry.rs");
  await found("The wait lives in");
  await capture("file-path");
  await choose("The wait lives in");
  // The chat shows a file by its name.
  await landed("search-uploads", "retry.rs");
  await capture("opened-at-message");

  await open();
  await type('"not involved here"');
  await found("not involved here");
  await choose("not involved here");
  await landed("search-uploads", "not involved here");
  await capture("opened-inside-folded-work");

  await open();
  await type("thundering herd");
  await found("thundering herd");
  await capture("archived-chat");
  const theme = await E(`document.documentElement.dataset.theme`);
  const scheme = (value) => page.call("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value }] });
  await scheme(theme === "dark" ? "light" : "dark");
  await choose("thundering herd");
  await landed("search-old", "thundering herd");
  await capture("archived-chat-opened-other-theme");
  await scheme(theme);

  // Enter right after typing waits for the messages.
  await open();
  await type("fresh timestamp");
  await page.key("Enter", "Enter", 13);
  await landed("search-webhook", "fresh timestamp");

  await open();
  await type("zeppelin schedule");
  await found("No results");
  await capture("no-results");

  await scheme(theme === "dark" ? "light" : "dark");
  await type("backoff");
  await found("exponential backoff");
  await capture("message-results-other-theme");

  // A result left for another chat before it opened does not come back when its chat is opened later.
  await scheme(theme);
  const select = (title) => `[...document.querySelectorAll("*")].findLast((e) => e.children.length === 0 && !e.closest("#x-palette-list") && e.textContent === ${JSON.stringify(title)}).click()`;
  await found("exponential backoff");
  await E(`(() => { [...document.querySelectorAll("#x-palette-list [role=option]")].find((e) => e.innerText.includes("Webhook")).click(); ${select("Invoice rounding")}; return true })()`);
  await page.waitFor(`window.__zuse.view.selectedChatId === "search-billing"`);
  await sleep(500);
  await E(`(() => { ${select("Webhook signature check")}; return true })()`);
  await page.waitFor(`window.__zuse.view.selectedChatId === "search-webhook" && document.body.innerText.includes("verifySignature")`);
  await sleep(500);
  assert.equal(await E(`!!document.querySelector(".t-find")`), false, "an abandoned result does not open find later");

  // Deleting a chat takes its messages out of search.
  const billing = async () => (await search("one cent")).hits.some((hit) => hit.chatId === "search-billing");
  assert.ok(await billing(), "found before it is deleted");
  await mutate("setChatArchived", { chatId: "search-billing", archived: true });
  await mutate("forceDeleteChat", { chatId: "search-billing" });
  for (let i = 0; await billing(); i++) {
    if (i > 100) throw new Error("a deleted chat is still found");
    await sleep(100);
  }
  assert.deepEqual(page.errors, []);

  // The next start with no index file: the palette finds everything again, and says it is indexing until then.
  const kept = join(scratch, "kept");
  cpSync(join(engine.root, "profile"), kept, { recursive: true });
  const index = readdirSync(kept, { recursive: true }).filter((file) => /chat-search\.sqlite3(-wal|-shm)?$/.test(file));
  assert.ok(index.length, "the index is kept in the profile");
  for (const file of index) rmSync(join(kept, file));
  await page.close();
  await engine.close();
  page = await openBrowser("about:blank");
  engine = await startEngine({ assets, env: { HOME: join(scratch, "home") }, prepare: (profile) => cpSync(kept, profile, { recursive: true }) });
  await page.goto(engine.url);
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced`);
  await open();
  await type("backoff");
  await page.waitFor(`/Indexing…|exponential backoff/.test(${list})`);
  await sleep(100);
  // A slow browser start leaves the index time to finish first.
  if ((await E(list)).includes("Indexing…")) await page.screenshot(join(shots, `${String(++shot).padStart(2, "0")}-indexing.png`));
  // The first matches can be listed while other chats are still being read.
  await page.waitFor(`${list}.includes("exponential backoff") && !${list}.includes("Indexing…")`);
  console.log("ok", shots);
} finally {
  await page?.close();
  await engine?.close();
  if (!process.env.ZUSE_ASSETS) rmSync(assets, { recursive: true, force: true });
  if (process.env.ZUSE_SHOTS) rmSync(scratch, { recursive: true, force: true });
}
