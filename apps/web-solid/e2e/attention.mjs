// Snooze, Settle, Reopen and the optional Activity sidebar end to end, against a disposable engine,
// profile and fixture agent (no providers, no paid calls). Covers: Settle hides the row but keeps
// the open conversation and its draft, with a quiet label and Reopen; saved pins and sections
// survive; search recovery (`is:settled`) and Reopen; Undo; custom snooze; time-derived expiry with
// no write; both layouts keep worker rows and the Zappers section; regular Activity shelves,
// automatic Working with its exit grace (held by a controlled page clock) and return order against
// a newer Active thread, drop intent, wake on a new failure, persistence.
// Usage: ZUSE_SERVER=<fresh zuse-cli> ZUSE_CHROME=<chrome> [ZUSE_SHOTS=dir] node e2e/attention.mjs
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";

const shots = process.env.ZUSE_SHOTS;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const q = (s) => JSON.stringify(s);
const gitEnv = { ...process.env, GIT_AUTHOR_NAME: "Fixture", GIT_AUTHOR_EMAIL: "fixture@example.invalid", GIT_COMMITTER_NAME: "Fixture", GIT_COMMITTER_EMAIL: "fixture@example.invalid" };

// Every resource registers its release as soon as it exists, so a failure anywhere (a build, the
// engine, the browser, a step) still releases what was acquired. One failed release never skips
// the others. Caller-supplied assets (ZUSE_ASSETS) are never removed.
const cleanups = [];
const cleanUp = async () => {
  for (const release of cleanups.splice(0).reverse()) {
    try { await release(); } catch (error) { console.error(`cleanup failed: ${error?.stack ?? error}`); }
  }
};
// The page's clock, controllable from here (installed before the app loads). Only the app's
// notion of "now" moves; the engine and this script keep real time.
const clockShim = `(() => {
  const Real = Date;
  let pinned = null;
  const read = () => pinned ?? Real.now();
  function Clock(...args) { return new.target ? (args.length ? new Real(...args) : new Real(read())) : new Real(read()).toString(); }
  Clock.prototype = Real.prototype;
  Clock.now = read; Clock.parse = Real.parse; Clock.UTC = Real.UTC;
  Object.defineProperty(window, "__attentionClock", { value: {
    pin: (ms) => { pinned = ms; },
    advance: (ms) => { pinned = read() + ms; },
    release: () => { pinned = null; },
    caughtUp: () => pinned === null || Real.now() >= pinned,
  } });
  window.Date = Clock;
})()`;
let project, assets, engine, page;
try {
  project = mkdtempSync(join(tmpdir(), "zuse-attention-"));
  cleanups.push(() => rmSync(project, { recursive: true, force: true }));
  execFileSync("git", ["init", "-q", "-b", "main"], { cwd: project });
  writeFileSync(join(project, "README.md"), "# attention\n");
  execFileSync("git", ["add", "."], { cwd: project });
  execFileSync("git", ["commit", "-qm", "Initial commit"], { cwd: project, env: gitEnv });
  if (process.env.ZUSE_ASSETS) assets = process.env.ZUSE_ASSETS;
  else {
    const built = mkdtempSync(join(tmpdir(), "zuse-solid-"));
    cleanups.push(() => rmSync(built, { recursive: true, force: true }));
    assets = buildApp(built);
  }
  engine = await startEngine({ assets });
  cleanups.push(() => engine.close());
  page = await openBrowser("about:blank", { width: 1280, height: 820 });
  cleanups.push(() => page.close());
  await page.call("Page.addScriptToEvaluateOnNewDocument", { source: clockShim });
  await page.goto(engine.url);
} catch (error) {
  await cleanUp();
  throw error;
}
const shot = async (name) => shots && (await page.screenshot(join(shots, `attention-${name}.png`)));
const step = async (name, fn) => {
  process.stdout.write(`- ${name} … `);
  try { await fn(); } catch (error) {
    // A screenshot that fails too is reported on its own; the step's error stays the failure.
    try { await shot(`fail-${name.slice(0, 30).replace(/\W+/g, "-")}`); } catch (shotError) { console.error(`\n(failure screenshot not saved: ${shotError?.message ?? shotError})`); }
    throw error;
  }
  console.log("ok");
};
const row = (id) => `.sb-row[data-chat-id=${q(id)}]`;
const hasRow = (id) => page.eval(`!!document.querySelector(${q(row(id))})`);
const mark = (expr) => page.eval(`(() => { document.querySelectorAll("[data-att-test]").forEach((e) => e.removeAttribute("data-att-test")); const e = ${expr}; if (!e) return false; e.setAttribute("data-att-test", ""); return true })()`);
const pressFound = async (find) => {
  for (let attempt = 0; ; attempt++) {
    await page.waitFor(`!!(${find})`);
    await sleep(80);
    try { if (!(await mark(find))) throw new Error("gone"); await page.press("[data-att-test]"); return; } catch (error) { if (attempt >= 3) throw error; }
  }
};
const menuItem = (label) => pressFound(`[...document.querySelectorAll('[role^="menuitem"]')].find((e) => e.textContent.trim() === ${q(label)})`);
const openSub = async (label) => {
  const find = `[...document.querySelectorAll('[role="menuitem"][aria-haspopup]')].find((e) => e.textContent.trim() === ${q(label)})`;
  await pressFound(find);
  await page.waitFor(`${find}?.getAttribute("aria-expanded") === "true"`);
};
const contextMenu = async (id) => {
  await page.waitFor(`!document.querySelector('[role="menu"]')`);
  await page.eval(`(() => { const r = document.querySelector(${q(row(id))}); const b = r.getBoundingClientRect(); r.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: b.left + 30, clientY: b.top + 10 })); return true })()`);
  await page.waitFor(`!!document.querySelector('[role="menu"]')`);
  await sleep(150);
};
const toast = (text) => page.waitFor(`[...document.querySelectorAll(".toast")].some((t) => t.textContent.includes(${q(text)}))`);
const prefs = () => engine.rpc("WatchSidebarPreferences", {});
/** The search row's quiet label is rendered on its own and not clipped. */
const quietLabelVisible = (id, text) => page.eval(`(() => { const e = document.querySelector(${q(row(id))})?.querySelector(".sb-row-quiet"); if (!e || !e.textContent.startsWith(${q(text)})) return false; const r = e.getBoundingClientRect(); return r.width > 0 && e.scrollWidth <= e.clientWidth + 1; })()`);
const policy = async (threadId) => (await prefs()).attention.find((e) => e.target.kind === "thread" && e.target.threadId === threadId)?.policy;

let captain;
try {
  await page.waitFor("window.__zuse?.state.zappersReady && window.__zuse.state.localDeviceId && !!window.__attentionClock");
  const deviceId = await page.eval("window.__zuse.state.localDeviceId");
  assert.ok(await page.eval(`window.__zuse.state.devices[${q(deviceId)}]?.capabilities?.includes("thread-attention.v1")`), "engine advertises the capability");
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "att-space", deviceId, path: project, name: "Attention", gitDetected: true });
  const config = { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" };
  for (const [id, title] of [["att-pinned", "Pinned work"], ["att-section", "Section work"], ["att-plain", "Plain work"]]) {
    await engine.rpc("Mutate", { op: "createChat", chatId: id, spaceId: "att-space", branch: "main", config });
    await engine.rpc("Mutate", { op: "renameChat", chatId: id, title });
  }
  await engine.rpc("Mutate", { op: "changeSidebarPin", change: { action: "pin", sessionId: "att-pinned", after: null, before: null } });
  await engine.rpc("Mutate", { op: "changeSidebarPin", change: { action: "section", change: { action: "create", id: "att-sec", name: "Focus" } } });
  await engine.rpc("Mutate", { op: "changeSidebarPin", change: { action: "section", change: { action: "assign", sessionId: "att-section", sectionId: "att-sec" } } });
  await page.waitFor(`!!document.querySelector(${q(row("att-pinned"))}) && !!document.querySelector(${q(row("att-section"))})`);
  await shot("start");

  await step("Settle hides the row, keeps the open conversation, draft and pin, shows the quiet label", async () => {
    await page.click(`${row("att-pinned")} .sb-row-open`);
    await page.waitFor(`window.__zuse.view.selectedChatId === "att-pinned" && !!document.querySelector(".cmp-input")`);
    await page.eval(`(() => { const e = document.querySelector(".cmp-input"); e.focus(); return true })()`);
    await page.type("draft stays put");
    await contextMenu("att-pinned");
    await menuItem("Settle");
    await page.waitFor(`!document.querySelector(${q(row("att-pinned"))})`);
    await toast("Settled");
    assert.equal(await page.eval("window.__zuse.view.selectedChatId"), "att-pinned");
    await page.waitFor(`document.querySelector(".ws-quiet-state")?.textContent.includes("Settled")`);
    assert.ok((await page.eval(`(() => { const e = document.querySelector(".cmp-input"); return e?.value || e?.textContent || ""; })()`))?.includes("draft stays put"));
    assert.equal((await policy("att-pinned"))?.mode, "settled");
    assert.ok((await prefs()).pinnedSessionIds.includes("att-pinned"), "pin membership kept while hidden");
    await shot("settled-open");
  });

  await step("Undo restores it against the version it wrote", async () => {
    await pressFound(`[...document.querySelectorAll(".toast-action")].find((b) => b.textContent === "Undo")`);
    await page.waitFor(`!!document.querySelector(${q(row("att-pinned"))})`);
    await page.waitFor(`!document.querySelector(".ws-quiet-state")`);
    assert.equal((await policy("att-pinned"))?.mode, "active");
  });

  await step("Search recovers a settled thread and Reopen brings it back", async () => {
    await contextMenu("att-pinned");
    await menuItem("Settle");
    await page.waitFor(`!document.querySelector(${q(row("att-pinned"))})`);
    // A long title truncates on its own; the quiet state stays readable beside it.
    await engine.rpc("Mutate", { op: "renameChat", chatId: "att-pinned", title: "Pinned work with a very long title that would never fit in the sidebar at its normal width" });
    await page.click(`button[aria-label="Search threads"]`);
    await page.waitFor(`document.activeElement?.getAttribute("aria-label") === "Search threads"`);
    await page.type("is:settled");
    await page.waitFor(`[...document.querySelectorAll(".sb-row")].some((r) => r.dataset.chatId === "att-pinned" && r.textContent.includes("Settled"))`);
    assert.equal(await page.eval(`[...document.querySelectorAll(".sb-row")].length`), 1, "only settled threads match");
    await page.waitFor(`document.querySelector(${q(row("att-pinned"))})?.textContent.includes("very long title")`);
    assert.ok(await quietLabelVisible("att-pinned", "Settled"), "quiet label fully visible beside a long title");
    await shot("search-settled");
    await page.click(`button[aria-label="Close search"]`);
    await page.waitFor(`document.querySelector(".ws-quiet-state")?.textContent.includes("Settled")`);
    await page.click(".ws-quiet-reopen");
    await page.waitFor(`!!document.querySelector(${q(row("att-pinned"))}) && !document.querySelector(".ws-quiet-state")`);
    assert.equal((await policy("att-pinned"))?.mode, "active");
  });

  await step("Custom snooze stores a UTC deadline; the emptied section heading hides and keeps membership", async () => {
    await contextMenu("att-section");
    await openSub("Snooze");
    await menuItem("Custom date and time…");
    await page.waitFor(`!!document.querySelector('input[aria-label="Snooze until"]')`);
    // A past time is refused in the dialog.
    await page.eval(`(() => { const e = document.querySelector('input[aria-label="Snooze until"]'); const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set; set.call(e, "2020-01-01T09:00"); e.dispatchEvent(new Event("input", { bubbles: true })); return true })()`);
    await page.waitFor(`document.querySelector(".sb-dialog-error")?.textContent.includes("future")`);
    await page.eval(`(() => { const e = document.querySelector('input[aria-label="Snooze until"]'); const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set; set.call(e, "2099-06-01T09:00"); e.dispatchEvent(new Event("input", { bubbles: true })); return true })()`);
    await page.eval(`document.querySelector("#sb-snooze-form").requestSubmit()`);
    await page.waitFor(`!document.querySelector(${q(row("att-section"))})`);
    const stored = await policy("att-section");
    assert.equal(stored?.mode, "snoozed");
    assert.equal(new Date(stored.until).getTime(), new Date(2099, 5, 1, 9, 0).getTime(), "local time persisted as UTC");
    assert.equal(await page.eval(`[...document.querySelectorAll(".sb-head-label")].some((e) => e.textContent === "Focus")`), false, "heading hidden while its only member is quiet");
    assert.deepEqual((await prefs()).sections.find((s) => s.id === "att-sec").session_ids ?? (await prefs()).sections.find((s) => s.id === "att-sec").sessionIds, ["att-section"]);
    await shot("snoozed-section");
  });

  await step("Expiry is derived from time: the row returns with no write", async () => {
    const current = await policy("att-plain");
    const until = new Date(Date.now() + 4000).toISOString();
    await engine.rpc("Mutate", { op: "changeAttention", change: { target: { kind: "thread", threadId: "att-plain" }, policy: { mode: "snoozed", changeId: randomUUID().replaceAll("-", ""), until }, expectedChangeId: current?.changeId ?? null } });
    await page.waitFor(`!document.querySelector(${q(row("att-plain"))})`);
    const before = await prefs();
    await page.waitFor(`!!document.querySelector(${q(row("att-plain"))})`, 15000);
    const after = await prefs();
    assert.equal(after.revision, before.revision, "nothing was written at expiry");
    assert.equal((await policy("att-plain"))?.mode, "snoozed");
  });

  const heading = () => page.eval(`document.querySelector("#sb-heading-label")?.textContent`);
  const count = (shelf) => page.eval(`Number(document.querySelector('.sb-head[data-shelf="${shelf}"] .sb-count')?.textContent ?? -1)`);
  const shelfOf = (id) => page.eval(`document.querySelector(${q(row(id))})?.dataset.shelf ?? null`);
  const toggleShelf = (shelf) => page.click(`.sb-head[data-shelf="${shelf}"] button`);
  const dropOn = async (id, shelf) => {
    await page.eval(`(() => { const r = document.querySelector(${q(row(id))}); window.__dt = new DataTransfer(); r.dispatchEvent(new DragEvent("dragstart", { bubbles: true, cancelable: true, dataTransfer: window.__dt })); return true })()`);
    await sleep(120);
    await page.eval(`(() => { const h = document.querySelector('.sb-head[data-shelf="${shelf}"]'); const b = h.getBoundingClientRect(); for (const type of ["dragenter", "dragover", "drop"]) h.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: window.__dt, clientX: b.left + 20, clientY: b.top + 8 })); return true })()`);
    await sleep(120);
  };
  const setAgent = (body) => {
    const line = (event) => `printf '%s\\n' '${JSON.stringify(event).replace(/'/g, "'\\''")}'`;
    const init = line({ type: "system", subtype: "init", session_id: "fixture", model: "fixture", tools: [] });
    writeFileSync(join(engine.root, "bin", "claude"), `#!/bin/sh\ncase "$*" in *--version*) echo '2.1.0'; exit 0;; esac\nwhile IFS= read -r line; do case "$line" in *'"type":"user"'*) break;; esac; done\n${init}\n${body}\n`);
    chmodSync(join(engine.root, "bin", "claude"), 0o700);
  };
  const reply = (text, error = false) => {
    const line = (event) => `printf '%s\\n' '${JSON.stringify(event).replace(/'/g, "'\\''")}'`;
    return [line({ type: "stream_event", event: { type: "content_block_start", index: 0, content_block: { type: "text", text: "" } } }), line({ type: "stream_event", event: { type: "content_block_delta", index: 0, delta: { type: "text_delta", text } } }), line({ type: "assistant", message: { role: "assistant", content: [{ type: "text", text }] } }), line({ type: "result", subtype: error ? "error_during_execution" : "success", session_id: "fixture", is_error: error, result: text })].join("\n");
  };

  const run = async (chatId, prompt, automated = false) => {
    const admitted = await engine.rpc("QueueCommand", { chatId, targetDeviceId: deviceId, automated,
      command: { kind: "run", messageId: randomUUID(), request: { prompt, harness: "claude-code", cwd: project, sandbox: "workspace-write", plan: false, autoApprove: false, resume: null, attachments: [] } } });
    assert.ok(admitted.commandId, "run durably admitted");
    return admitted;
  };
  await step("Standard keeps worker rows and the Zappers section; no worker visibility preference", async () => {
    assert.equal(await page.eval(`[...document.querySelectorAll(".sb-nav-row")].some((e) => e.textContent.trim() === "New Zapper")`), false, "no duplicate creation action in Standard navigation");
    assert.equal(await page.eval(`document.querySelectorAll('[aria-label="New Zapper"]').length`), 1, "the existing Zappers + is the sole creation entry");
    assert.equal((await prefs()).workerSidebarMode, undefined, "the retired preference is gone");
    await page.click('[aria-label="New Zapper"]');
    await page.waitFor('!!document.querySelector(".zp-config input")');
    await page.eval(`(() => { const set = (s, v) => { const e = document.querySelector(s); e.value = v; e.dispatchEvent(new Event("input", { bubbles: true })); e.dispatchEvent(new Event("change", { bubbles: true })); }; set(".zp-config input[required]", "Release captain"); set(".zp-config textarea", "Ship the release"); return true })()`);
    await page.click(".zp-config .zp-check input");
    await page.click(".zp-config button[type=submit]");
    await page.waitFor('window.__zuse.state.zappers.length === 1 && !!document.querySelector(".zp-inspector")');
    captain = await page.eval("JSON.parse(JSON.stringify(window.__zuse.state.zappers[0]))");
    await engine.rpc("ZapperCommand", { commandId: randomUUID(), zapperId: captain.id, expectedRevision: null, action: { type: "adoptWorker", worker: { chatId: "att-plain", deviceId, spaceId: "att-space", objective: "Prepare notes", followups: 0 } }, targetDeviceId: deviceId });
    await page.waitFor(`window.__zuse.state.zappers[0].workers.some((w) => w.chatId === "att-plain")`);
    await page.waitFor(`!!document.querySelector(${q(`.zp-sidebar-group[data-zapper-id="${captain.id}"]`)})`);
    // Unchanged Standard behavior: Zappers list their own threads, so a running worker shows its row
    // under the captain (projects don't repeat it), with no global setting hiding it.
    setAgent(`sleep 4\n${reply("Worker reply.")}`);
    await run("att-plain", "Work", true);
    await page.waitFor(`!!document.querySelector(${q(`.zp-sidebar-group[data-zapper-id="${captain.id}"] .zp-sidebar-worker`)})`, 20000);
    await shot("standard-workers");
  });

  await step("A worker menu reopens its quiet captain without changing the worker policy", async () => {
    const target = { kind: "zapper", homeDeviceId: deviceId, zapperId: captain.id };
    const previousWorker = await policy("att-plain");
    await engine.rpc("Mutate", { op: "changeAttention", change: { target, policy: { mode: "settled", changeId: randomUUID().replaceAll("-", "") }, expectedChangeId: null } });
    await page.click('button[aria-label="Search threads"]');
    await page.type("is:settled Plain");
    await page.waitFor(`!!document.querySelector(${q(row("att-plain"))})`);
    await contextMenu("att-plain");
    await menuItem("Reopen");
    await page.waitFor(`!document.querySelector(${q(row("att-plain"))})`);
    const entries = (await prefs()).attention;
    assert.equal(entries.find((entry) => entry.target.kind === "zapper" && entry.target.zapperId === captain.id)?.policy.mode, "active");
    assert.deepEqual(await policy("att-plain"), previousWorker, "worker's own policy is untouched");
    await page.click('button[aria-label="Close search"]');
  });

  await step("Activity keeps Zappers above regular thread shelves, lower shelves collapsed with counts", async () => {
    await engine.rpc("Mutate", { op: "createChat", chatId: "att-run", spaceId: "att-space", branch: "main", config: { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" } });
    await engine.rpc("Mutate", { op: "renameChat", chatId: "att-run", title: "Runner work" });
    await page.press(`button[title="View options"]`);
    await menuItem("Activity");
    await page.waitFor(`document.querySelector("#sb-heading-label")?.textContent === "Activity"`);
    const group = `.zp-sidebar-group[data-zapper-id="${captain.id}"]`;
    await page.waitFor(`!!document.querySelector(${q(group)})`);
    assert.ok(await page.eval(`!!document.querySelector(${q(group + " .zp-sidebar-worker")})`), "existing Zapper worker rows remain visible");
    assert.equal(await page.eval(`document.querySelectorAll('[aria-label="New Zapper"]').length`), 1, "the existing Zappers + is the sole creation entry");
    assert.equal(await page.eval(`[...document.querySelectorAll(".sb-nav-row")].some((e) => e.textContent.trim() === "New Zapper")`), false, "no extra global navigation row");
    assert.ok(await page.eval(`!!(document.querySelector(${q(group)}).compareDocumentPosition(document.querySelector("#sb-heading-label")) & Node.DOCUMENT_POSITION_FOLLOWING)`), "original Zappers section precedes Activity controls");
    assert.equal(await hasRow(captain.coordinatorChatId), false, "captains stay out of Activity shelves");
    assert.equal(await hasRow("att-plain"), false, "adopted workers stay out of Activity shelves");
    for (const shelf of ["working", "snoozed", "settled"])
      assert.equal(await page.eval(`document.querySelector('.sb-head[data-shelf="${shelf}"] button')?.getAttribute("aria-expanded")`), "false", `${shelf} starts collapsed`);
    assert.equal(await count("snoozed"), 1, "the snoozed section thread");
    assert.equal(await shelfOf("att-pinned"), "pinned");
    await toggleShelf("snoozed");
    await page.waitFor(`document.querySelector(${q(row("att-section"))})?.dataset.shelf === "snoozed"`);
    assert.equal(await page.eval(`document.querySelector(${q(row("att-section"))}).dataset.twoLine`), undefined, "parked rows are compact");
    assert.ok(await page.eval(`document.querySelector(${q(row("att-section"))} + " .sb-row-quiet")?.getAttribute("title").includes("Snoozed until")`));
    assert.ok(await page.eval(`(() => { const badge = document.querySelector(${q(row("att-section"))} + " .sb-row-quiet"); return badge.scrollWidth <= badge.clientWidth && badge.title.includes("2099"); })()`), "compact deadline fits with its full date accessible");
    // The lower shelves rest at the bottom of a short list: the Settled heading is inside the
    // scroll viewport (1px rounding tolerance) and close to its bottom.
    const bounds = await page.eval(`(() => { const s = document.querySelector(".sb-scroll").getBoundingClientRect(); const h = document.querySelector('.sb-head[data-shelf="settled"]').getBoundingClientRect(); return { top: h.top - s.top, gap: s.bottom - h.bottom }; })()`);
    assert.ok(bounds.top >= -1 && bounds.gap >= -1, `settled heading inside the viewport (${JSON.stringify(bounds)})`);
    assert.ok(bounds.gap < 60, `settled shelf near the bottom (${bounds.gap}px)`);
    await shot("activity");
  });

  await step("Running work goes to Working, stays for its grace after finishing, then returns to the top of Active", async () => {
    setAgent(`sleep 5\n${reply("Slow reply.")}`);
    const completedBefore = await page.eval(`window.__zuse.state.sessions["att-run"]?.lastCompletedTurn ?? null`);
    // Hold the page's clock (10 s ahead, well inside session freshness) from before the run starts
    // until after it finishes, so the exit grace cannot end on its own however long observation
    // takes; this script and the engine keep real time.
    await page.eval(`window.__attentionClock.pin(Date.now() + 10_000), true`);
    await run("att-run", "Take your time");
    await page.waitFor(`Number(document.querySelector('.sb-head[data-shelf="working"] .sb-count')?.textContent) === 1`, 20000);
    assert.equal(await hasRow("att-run"), false, "collapsed Working hides it");
    await toggleShelf("working");
    await page.waitFor(`document.querySelector(${q(row("att-run"))})?.dataset.shelf === "working"`);
    assert.equal(await page.eval(`document.querySelector(${q(row("att-run"))}).dataset.twoLine`), "true", "Working rows are cards");
    await shot("working");
    await page.waitFor(`(() => { const s = window.__zuse.state.sessions["att-run"]; return !!s?.lastCompletedTurn && s.lastCompletedTurn !== ${q(completedBefore)} && s.status !== "working"; })()`, 20000);
    await page.eval(`window.dispatchEvent(new Event("focus")), true`);
    await sleep(100);
    assert.equal(await shelfOf("att-run"), "working", "a finished run stays in Working before its grace ends");
    // Activity that would outrank it on its own: a regular thread created after it finished.
    await engine.rpc("Mutate", { op: "createChat", chatId: "att-rival", spaceId: "att-space", branch: "main", config: { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" } });
    await engine.rpc("Mutate", { op: "renameChat", chatId: "att-rival", title: "Rival work" });
    await page.waitFor(`document.querySelector(${q(row("att-rival"))})?.dataset.shelf === "active"`);
    assert.equal(await shelfOf("att-run"), "working");
    // Past the grace deadline: it returns, and its return outranks the newer thread.
    await page.eval(`window.__attentionClock.advance(${2_000 + 50}), window.dispatchEvent(new Event("focus")), true`);
    await page.waitFor(`document.querySelector(${q(row("att-run"))})?.dataset.shelf === "active"`, 5000);
    const activeOrder = () => page.eval(`[...document.querySelectorAll('.sb-row[data-shelf="active"]')].map((e) => e.dataset.chatId)`);
    const ahead = async (label) => {
      const order = await activeOrder();
      assert.ok(order.includes("att-rival"), `${label}: both Active (${order})`);
      assert.ok(order.indexOf("att-run") < order.indexOf("att-rival"), `${label}: returned thread first (${order})`);
      assert.equal(order[0], "att-run", `${label}: top of Active (${order})`);
    };
    await ahead("after return");
    // Selecting it (read state) keeps it on top.
    await page.click(`${row("att-run")} .sb-row-open`);
    await page.waitFor(`window.__zuse.view.selectedChatId === "att-run"`);
    await sleep(400);
    await ahead("after selection");
    // Hand the page back to real time once it has caught up, so no clock runs backwards.
    await page.waitFor(`window.__attentionClock.caughtUp()`, 20000);
    await page.eval(`window.__attentionClock.release(), true`);
  });

  await step("Drops carry intent: Settled settles, Active wakes; Working takes no drops", async () => {
    await dropOn("att-run", "working");
    assert.equal((await policy("att-run"))?.mode ?? "active", "active", "Working is automatic");
    await dropOn("att-run", "settled");
    await page.waitFor(`Number(document.querySelector('.sb-head[data-shelf="settled"] .sb-count')?.textContent) === 1`);
    assert.equal((await policy("att-run"))?.mode, "settled");
    // The open thread stays reachable under its collapsed shelf.
    assert.equal(await shelfOf("att-run"), "settled");
    await dropOn("att-run", "active");
    await page.waitFor(`document.querySelector(${q(row("att-run"))})?.dataset.shelf === "active"`);
    assert.equal((await policy("att-run"))?.mode, "active");
  });

  await step("A routine completion keeps a snooze; a new failure wakes it", async () => {
    const snooze = async () => {
      const current = await policy("att-run");
      const now = Date.now();
      await engine.rpc("Mutate", { op: "changeAttention", change: { target: { kind: "thread", threadId: "att-run" }, policy: { mode: "snoozed", changeId: randomUUID().replaceAll("-", ""), until: new Date(now + 3_600_000).toISOString(), since: new Date(now).toISOString() }, expectedChangeId: current?.changeId ?? null } });
      await page.waitFor(`document.querySelector(${q(row("att-run"))})?.dataset.shelf === "snoozed"`);
    };
    await snooze();
    const completedBefore = await page.eval(`window.__zuse.state.sessions["att-run"]?.lastCompletedTurn ?? null`);
    setAgent(`sleep 1\n${reply("Done quietly.")}`);
    await run("att-run", "Routine", true);
    await page.waitFor(`window.__zuse.state.sessions["att-run"]?.status === "working"`, 20000);
    await page.waitFor(`(() => { const s = window.__zuse.state.sessions["att-run"]; return s?.lastCompletedTurn && s.lastCompletedTurn !== ${q(completedBefore)} && s.status !== "working"; })()`, 20000);
    assert.equal((await policy("att-run"))?.mode, "snoozed");
    assert.equal(await shelfOf("att-run"), "snoozed", "real completion does not wake");
    const urgentBefore = await page.eval(`window.__zuse.state.sessions["att-run"]?.lastUrgentAt ?? null`);
    setAgent(`sleep 1\n${reply("Broke.", true)}`);
    await run("att-run", "Fail", true);
    await page.waitFor(`window.__zuse.state.sessions["att-run"]?.status === "working"`, 20000);
    await page.waitFor(`(() => { const s = window.__zuse.state.sessions["att-run"]; return s?.status === "errored" && s.lastUrgentAt && s.lastUrgentAt !== ${q(urgentBefore)}; })()`, 20000);
    await page.waitFor(`document.querySelector(${q(row("att-run"))})?.dataset.shelf === "active"`, 20000);
    assert.equal((await policy("att-run"))?.mode, "snoozed", "woken by derivation, nothing written");
    await shot("woken");
  });

  await step("A new question wakes a snooze with its original request", async () => {
    const current = await policy("att-run");
    const since = new Date().toISOString();
    await engine.rpc("Mutate", { op: "changeAttention", change: { target: { kind: "thread", threadId: "att-run" }, policy: { mode: "snoozed", changeId: randomUUID().replaceAll("-", ""), until: new Date(Date.now() + 3_600_000).toISOString(), since }, expectedChangeId: current.changeId } });
    await page.waitFor(`document.querySelector(${q(row("att-run"))})?.dataset.shelf === "snoozed"`);
    const ask = { questions: [{ header: "Next step", question: "Which task should run next?", multiSelect: false, options: [{ label: "Tests" }, { label: "Docs" }] }] };
    const emit = (event) => `printf '%s\\n' '${JSON.stringify(event).replace(/'/g, "'\\''")}'`;
    setAgent([
      "sleep 1",
      emit({ type: "assistant", message: { role: "assistant", content: [{ type: "tool_use", id: "question-tool", name: "AskUserQuestion", input: ask }] } }),
      emit({ type: "control_request", request_id: "question-wake", request: { subtype: "can_use_tool", tool_name: "AskUserQuestion", input: ask } }),
      "while IFS= read -r response; do case \"$response\" in *'question-wake'*) break;; esac; done",
      reply("Question answered."),
    ].join("\n"));
    await run("att-run", "Ask for the next task", true);
    await page.waitFor(`(() => { const s = window.__zuse.state.sessions["att-run"]; return s?.status === "awaitingInput" && s.awaitingInput === "question" && Date.parse(s.lastUrgentAt) > Date.parse(${q(since)}); })()`, 20000);
    await page.waitFor(`document.querySelector(${q(row("att-run"))})?.dataset.shelf === "active"`, 20000);
    assert.equal((await policy("att-run")).mode, "snoozed", "question wake derives without a policy write");
    await page.waitFor(`document.querySelector(".t-question")?.textContent.includes("Which task should run next?")`, 20000);
  });

  await step("Undo after settling an urgently woken snooze restores Active", async () => {
    // Earlier actions can still offer Undo. Dismiss those notifications so this
    // click can only invoke the version written by the choice below.
    await page.eval(`document.querySelectorAll(".toast-close").forEach((button) => button.click()), true`);
    await page.waitFor(`document.querySelectorAll(".toast").length === 0`);
    assert.equal((await policy("att-run")).mode, "snoozed");
    assert.equal(await shelfOf("att-run"), "active");
    await contextMenu("att-run");
    await menuItem("Settle");
    await page.waitFor(`document.querySelector(${q(row("att-run"))})?.dataset.shelf === "settled"`);
    await toast("Settled");
    await pressFound(`[...document.querySelectorAll(".toast-action")].find((b) => b.textContent === "Undo")`);
    await page.waitFor(`document.querySelector(${q(row("att-run"))})?.dataset.shelf === "active"`);
    assert.equal((await policy("att-run")).mode, "active", "Undo does not restore the already-woken future snooze");
  });

  await step("The layout and shelves persist; Standard returns unchanged", async () => {
    await page.eval("location.reload(), true");
    await page.waitFor(`window.__zuse?.state.zappersReady && document.querySelector("#sb-heading-label")?.textContent === "Activity"`, 20000);
    assert.equal(await page.eval(`document.querySelector('.sb-head[data-shelf="working"] button')?.getAttribute("aria-expanded")`), "true", "expanded Working persisted");
    await page.press(`button[title="View options"]`);
    await page.waitFor(`document.querySelectorAll('[role^="menuitem"]').length === 2`);
    const visibleLabels = () => page.eval(`[...document.querySelectorAll('[role^="menuitem"]')].map(e => e.textContent.trim())`);
    assert.deepEqual(await visibleLabels(), ["Standard", "Activity"], "Activity exposes only applicable layout choices");
    const saved = await prefs();
    await menuItem("Standard");
    await page.waitFor(`document.querySelector("#sb-heading-label")?.textContent === "Projects"`);
    await page.waitFor(`!document.querySelector('[role="menu"]')`);
    await page.press(`button[title="View options"]`);
    await page.waitFor(`[...document.querySelectorAll('[role^="menuitem"]')].some(e => e.textContent.trim() === "Projects")`);
    const labels = await visibleLabels();
    for (const label of ["Projects", "Threads", "Sort", "Show", "Compact", "Create section"]) assert.ok(labels.some(value => value.startsWith(label)), `Standard restores ${label}`);
    await page.key("Escape", "Escape", 27);
    assert.deepEqual(await prefs(), saved, "layout choices do not mutate saved organization, sort or sections");
    await page.waitFor(`!!document.querySelector(${q(`.zp-sidebar-group[data-zapper-id="${captain.id}"]`)})`);
    assert.ok((await prefs()).pinnedSessionIds.includes("att-pinned"), "pins untouched");
    assert.equal(await page.eval(`!!document.querySelector(".sb-head[data-shelf]")`), false, "no shelves in Standard");
    await shot("standard-again");
  });

  assert.deepEqual(page.errors.filter((e) => !/favicon|ResizeObserver/.test(e)), [], "no page errors");
  console.log("attention e2e: ok");
} finally {
  await cleanUp();
}
