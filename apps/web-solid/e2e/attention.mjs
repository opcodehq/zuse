// Snooze, Settle, Reopen and captain-only threads end to end, against a disposable engine, profile
// and fixture agent (no providers, no paid calls). Covers: Settle hides the row but keeps the open
// conversation and its draft, with a quiet label and Reopen; saved pins and sections survive;
// search recovery (`is:settled`) and Reopen; Undo; custom snooze; time-derived expiry with no
// write; captain-only workers and a settled captain.
// Usage: ZUSE_SERVER=<fresh zuse-cli> ZUSE_CHROME=<chrome> [ZUSE_SHOTS=dir] node e2e/attention.mjs
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";

const shots = process.env.ZUSE_SHOTS;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const q = (s) => JSON.stringify(s);
const gitEnv = { ...process.env, GIT_AUTHOR_NAME: "Fixture", GIT_AUTHOR_EMAIL: "fixture@example.invalid", GIT_COMMITTER_NAME: "Fixture", GIT_COMMITTER_EMAIL: "fixture@example.invalid" };
const project = mkdtempSync(join(tmpdir(), "zuse-attention-"));
execFileSync("git", ["init", "-q", "-b", "main"], { cwd: project });
writeFileSync(join(project, "README.md"), "# attention\n");
execFileSync("git", ["add", "."], { cwd: project });
execFileSync("git", ["commit", "-qm", "Initial commit"], { cwd: project, env: gitEnv });

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets });
const page = await openBrowser(engine.url, { width: 1280, height: 820 });
const shot = async (name) => shots && (await page.screenshot(join(shots, `attention-${name}.png`)));
const step = async (name, fn) => {
  process.stdout.write(`- ${name} … `);
  try { await fn(); } catch (error) { await shot(`fail-${name.slice(0, 30).replace(/\W+/g, "-")}`); throw error; }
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

try {
  await page.waitFor("window.__zuse?.state.zappersReady && window.__zuse.state.localDeviceId");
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

  await step("Captain-only keeps workers out of the sidebar; a settled captain leaves and search finds it", async () => {
    assert.equal((await prefs()).workerSidebarMode, "captainOnly");
    await page.click('[aria-label="New Zapper"]');
    await page.waitFor('!!document.querySelector(".zp-config input")');
    await page.eval(`(() => { const set = (s, v) => { const e = document.querySelector(s); e.value = v; e.dispatchEvent(new Event("input", { bubbles: true })); e.dispatchEvent(new Event("change", { bubbles: true })); }; set(".zp-config input[required]", "Release captain"); set(".zp-config textarea", "Ship the release"); return true })()`);
    await page.click(".zp-config .zp-check input");
    await page.click(".zp-config button[type=submit]");
    await page.waitFor('window.__zuse.state.zappers.length === 1 && !!document.querySelector(".zp-inspector")');
    const zapper = await page.eval("JSON.parse(JSON.stringify(window.__zuse.state.zappers[0]))");
    // An ordinary thread adopted as a worker leaves the regular sidebar in captain-only mode.
    assert.equal(await hasRow("att-plain"), true);
    await engine.rpc("ZapperCommand", { commandId: randomUUID(), zapperId: zapper.id, expectedRevision: null, action: { type: "adoptWorker", worker: { chatId: "att-plain", deviceId, spaceId: "att-space", objective: "Prepare notes", followups: 0 } }, targetDeviceId: deviceId });
    await page.waitFor(`window.__zuse.state.zappers[0].workers.some((w) => w.chatId === "att-plain")`);
    await page.waitFor(`!document.querySelector(${q(row("att-plain"))})`);
    assert.equal(await page.eval(`!!document.querySelector('.zp-sidebar-worker [data-chat-id="att-plain"], .zp-sidebar-worker')`), false, "no worker row under the captain");
    const captainRow = `!!document.querySelector(${q(`.zp-sidebar-group[data-zapper-id="${zapper.id}"]`)})`;
    await page.waitFor(captainRow);
    await shot("captain-only");
    await engine.rpc("Mutate", { op: "changeAttention", change: { target: { kind: "zapper", homeDeviceId: zapper.config.homeDeviceId, zapperId: zapper.id }, policy: { mode: "settled", changeId: randomUUID().replaceAll("-", "") }, expectedChangeId: null } });
    await page.waitFor(`!(${captainRow})`);
    assert.equal(await page.eval(`!!document.querySelector(".zp-sidebar-empty")`), false, "a quiet captain still exists: no first-Zapper prompt");
    // The worker inherits its captain's quiet state; searching `is:settled` finds both.
    await page.click(`button[aria-label="Search threads"]`);
    await page.waitFor(`document.activeElement?.getAttribute("aria-label") === "Search threads"`);
    await page.type("is:settled");
    await page.waitFor(`[...document.querySelectorAll(".sb-row")].some((r) => r.dataset.chatId === ${q(zapper.coordinatorChatId)})`);
    assert.ok(await quietLabelVisible(zapper.coordinatorChatId, "Settled"), "captain's quiet label fully visible");
    assert.ok(await quietLabelVisible("att-plain", "Settled"), "its worker shows the inherited state");
    await shot("captain-search");
    await page.click(`button[aria-label="Close search"]`);
  });

  assert.deepEqual(page.errors.filter((e) => !/favicon|ResizeObserver/.test(e)), [], "no page errors");
  console.log("attention e2e: ok");
} finally {
  await page.close();
  await engine.close();
  rmSync(project, { recursive: true, force: true });
}
