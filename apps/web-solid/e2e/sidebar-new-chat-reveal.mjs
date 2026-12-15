// Sending the first message in a new chat shows the new row in the sidebar, centered in the list,
// even when the list was scrolled away. A manual scroll ends that: later list changes leave it alone.
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const gitEnv = { ...process.env, GIT_AUTHOR_NAME: "Fixture", GIT_AUTHOR_EMAIL: "fixture@example.invalid", GIT_COMMITTER_NAME: "Fixture", GIT_COMMITTER_EMAIL: "fixture@example.invalid" };
const project = mkdtempSync(join(tmpdir(), "zuse-sb-reveal-"));
execFileSync("git", ["init", "-q", "-b", "main"], { cwd: project });
writeFileSync(join(project, "README.md"), "# reveal\n");
execFileSync("git", ["add", "."], { cwd: project });
execFileSync("git", ["commit", "-qm", "Initial commit"], { cwd: project, env: gitEnv });

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let page;

try {
  page = await openBrowser(engine.url, { width: 1280, height: 600 });
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
  const config = { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" };
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "reveal-space", deviceId, path: project, name: "reveal", gitDetected: true });
  for (let i = 0; i < 60; i++) {
    const chatId = `reveal-${String(i).padStart(3, "0")}`;
    await engine.rpc("Mutate", { op: "createChat", chatId, spaceId: "reveal-space", branch: "main", config });
    await engine.rpc("Mutate", { op: "renameChat", chatId, title: `Thread ${i}` });
  }
  const settle = async () => { await page.eval(`new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))`); await sleep(400); };
  const distance = (chatId) => page.eval(`(() => {
    const slab = document.querySelector('.sb-slab').getBoundingClientRect();
    const element = document.querySelector('[data-chat-id="${chatId}"]');
    if (!element) return Infinity;
    const row = element.getBoundingClientRect();
    return Math.abs((row.top + row.bottom - slab.top - slab.bottom) / 2);
  })()`);
  await page.waitFor(`document.querySelectorAll(".sb-row").length > 3`);
  await settle();

  // Scroll the list away from the place where the new row will appear, then send the first message.
  await page.eval(`document.querySelector(".sb-slab").scrollTop = 1e6; true`);
  await settle();
  await page.click('[aria-label="New chat"]');
  await page.waitFor(`!!document.querySelector(".cmp-input")`);
  await page.eval(`document.querySelector(".cmp-input").focus(); true`);
  await page.type("first message");
  await page.key("Enter", "Enter", 13, 0);
  await page.waitFor(`!!window.__zuse.view.selectedChatId`);
  const chatId = await page.eval(`window.__zuse.view.selectedChatId`);
  await page.waitFor(`!!document.querySelector('[data-chat-id="${chatId}"]')`);
  await settle();
  const slabTop = await page.eval(`document.querySelector(".sb-slab").scrollTop`);
  const rowTop = await page.eval(`document.querySelector('[data-chat-id="${chatId}"]').offsetTop`);
  // A row near the top of the list cannot be centered: the scroll position is then at its start.
  assert.ok((await distance(chatId)) < 16 || slabTop === 0, `the new chat is centered or at the top (${await distance(chatId)}px, scrollTop ${slabTop}, row ${rowTop})`);
  assert.equal(await page.eval(`(() => { const s = document.querySelector(".sb-slab").getBoundingClientRect(), r = document.querySelector('[data-chat-id="${chatId}"]').getBoundingClientRect(); return r.top >= s.top && r.bottom <= s.bottom })()`), true, "the new chat is in view");

  // A click or a typed letter is not a scroll: the reveal goes on, so a later list change centers the row again.
  await page.eval(`document.querySelector(".sb-slab").scrollTop = 0; true`);
  await settle();
  await page.call("Input.dispatchMouseEvent", { type: "mousePressed", x: 100, y: 300, button: "left", clickCount: 1 });
  await page.call("Input.dispatchMouseEvent", { type: "mouseReleased", x: 100, y: 300, button: "left", clickCount: 1 });
  await page.call("Input.insertText", { text: "a" });
  await engine.rpc("Mutate", { op: "createChat", chatId: "reveal-click", spaceId: "reveal-space", branch: "main", config });
  await engine.rpc("Mutate", { op: "renameChat", chatId: "reveal-click", title: "Click" });
  await page.waitFor(`!!window.__zuse.state.chats["reveal-click"]`);
  await settle();
  assert.ok((await distance(chatId)) < 16 || slabTop === 0, `a click in the sidebar does not end the reveal (${await distance(chatId)}px)`);

  // A manual scroll ends the reveal: a later list change must not pull the view back.
  await page.call("Input.dispatchMouseEvent", { type: "mouseWheel", x: 100, y: 300, deltaX: 0, deltaY: 400 });
  await settle();
  const scrolled = await page.eval(`document.querySelector(".sb-slab").scrollTop`);
  await engine.rpc("Mutate", { op: "createChat", chatId: "reveal-extra", spaceId: "reveal-space", branch: "main", config });
  await engine.rpc("Mutate", { op: "renameChat", chatId: "reveal-extra", title: "Extra" });
  await page.waitFor(`!!window.__zuse.state.chats["reveal-extra"]`);
  await settle();
  const after = await page.eval(`document.querySelector(".sb-slab").scrollTop`);
  assert.ok(Math.abs(after - scrolled) < 120, `a list change after a manual scroll leaves the view (${scrolled} -> ${after})`);

  const errors = page.errors.filter((e) => !/github\.com/.test(e));
  assert.deepEqual(errors, [], "page errors");
  console.log("sidebar new chat reveal ok");
} finally {
  await page?.close();
  await engine.close();
  rmSync(project, { recursive: true, force: true });
  if (!process.env.ZUSE_ASSETS) rmSync(assets, { recursive: true, force: true });
}
