// A chat drag adds the empty Pinned drop zone to the sidebar list. The dragged row stays where it
// is: the list scrolls by the height the zone adds above the row, at any scroll position.
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets });
const pages = [];

try {
  const page = await openBrowser(engine.url, { width: 1280, height: 600 });
  pages.push(page);
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
  const config = { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" };
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "drag-space", deviceId, path: engine.root, name: "drag", gitDetected: false });
  for (let i = 0; i < 30; i++) {
    const id = `drag-${String(i).padStart(2, "0")}`;
    await engine.rpc("Mutate", { op: "createChat", chatId: id, spaceId: "drag-space", branch: "main", config });
    await engine.rpc("Mutate", { op: "renameChat", chatId: id, title: `Thread ${id}` });
  }
  await page.waitFor(`document.querySelectorAll(".sb-row[data-chat-id]").length > 5`);

  const slab = `document.querySelector(".sb-row[data-chat-id]").closest(".sb-vitem").parentElement`;
  const scrollTo = (top) => page.eval(`(() => { const row = document.querySelector(".sb-row[data-chat-id]"); let el = row; while (el && el.scrollHeight <= el.clientHeight) el = el.parentElement; el.scrollTop = ${top}; return true })()`);
  const rowTop = (id) => page.eval(`document.querySelector('.sb-row[data-chat-id="${id}"]')?.getBoundingClientRect().top ?? null`);
  const dragEvent = (id, type) => page.eval(`document.querySelector('.sb-row[data-chat-id="${id}"]').dispatchEvent(new DragEvent(${JSON.stringify(type)}, { bubbles: true, cancelable: true, dataTransfer: new DataTransfer() })); true`);
  const zones = () => page.eval(`document.querySelectorAll(".sb-head-toggle").length`);

  for (const position of [0, 150, 400]) {
    await scrollTo(position);
    await new Promise((r) => setTimeout(r, 200));
    const id = await page.eval(`(() => { const rows = [...document.querySelectorAll(".sb-row[data-chat-id]")].filter((r) => r.getBoundingClientRect().top > 120); return rows[0].dataset.chatId })()`);
    const before = await rowTop(id);
    const pinnedHeads = await page.eval(`[...document.querySelectorAll(".sb-head")].filter((h) => h.textContent.trim().startsWith("Pinned")).length`);
    assert.equal(pinnedHeads, 0, "no Pinned header before the drag");

    await dragEvent(id, "dragstart");
    await page.waitFor(`[...document.querySelectorAll(".sb-head")].some((h) => h.textContent.trim().startsWith("Pinned"))`);
    await new Promise((r) => setTimeout(r, 100));
    assert.equal(await rowTop(id), before, `the dragged row stays put at scroll ${position}`);

    await dragEvent(id, "dragend");
    await page.waitFor(`![...document.querySelectorAll(".sb-head")].some((h) => h.textContent.trim().startsWith("Pinned"))`);
    await new Promise((r) => setTimeout(r, 100));
    assert.equal(await rowTop(id), before, `the row stays put when the drag ends at scroll ${position}`);
  }
  console.log("sidebar drag anchor: ok");
} finally {
  for (const page of pages) await page.close().catch(() => {});
  await engine.close();
}
