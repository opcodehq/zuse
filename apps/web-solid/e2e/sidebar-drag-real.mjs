// Drags with the browser's own drag events, in the order a real drag sends them: the drop, then the
// release. A drop used to throw "Stale read from <Show>" when the item under the pointer left the
// list in the same update that cleared the drop line. The chat also lands on the line the drop showed:
// a chat moved to another section does not move the sidebar, in either direction.
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const pages = [];

try {
  const page = await openBrowser(engine.url, { width: 1280, height: 900 });
  pages.push(page);
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
  const config = { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" };
  const change = (c) => engine.rpc("Mutate", { op: "changeSidebarPin", change: c });
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "real-space", deviceId, path: engine.root, name: "real", gitDetected: false });
  const ids = ["p1", "r1", "r2", "r3", "r4", "t1", "t2", ...Array.from({ length: 8 }, (_, i) => `x${i}`)];
  for (const id of ids) {
    await engine.rpc("Mutate", { op: "createChat", chatId: id, spaceId: "real-space", branch: "main", config });
    await engine.rpc("Mutate", { op: "renameChat", chatId: id, title: `Thread ${id}` });
  }
  for (const id of ["review", "test", "empty"]) await change({ action: "section", change: { action: "create", id, name: id } });
  for (const id of ["r1", "r2", "r3", "r4"]) await change({ action: "section", change: { action: "assign", sessionId: id, sectionId: "review" } });
  for (const id of ["t1", "t2"]) await change({ action: "section", change: { action: "assign", sessionId: id, sectionId: "test" } });
  await change({ action: "pin", sessionId: "p1", after: null, before: null });
  await page.waitFor(`document.querySelectorAll(".sb-row[data-chat-id]").length === ${ids.length}`);

  await page.call("Input.setInterceptDrags", { enabled: true });
  let drag = null;
  page.on("Input.dragIntercepted", (p) => { drag = p.data; });
  const find = (selector) => selector === "note"
    ? `[...document.querySelectorAll(".sb-note")].find((e) => e.textContent.trim() === "Drop sessions here")`
    : `document.querySelector(${JSON.stringify(selector)})`;
  const box = (selector) => page.eval(`(() => { const r = ${find(selector)}.getBoundingClientRect(); return { x: r.left + r.width / 2, top: r.top, bottom: r.bottom }; })()`);
  const row = (id) => `.sb-row[data-chat-id="${id}"]`;
  const itemTop = (selector) => page.eval(`${find(selector)}.closest(".sb-item").getBoundingClientRect().top`);
  const itemBottom = (selector) => page.eval(`${find(selector)}.closest(".sb-item").getBoundingClientRect().bottom`);

  /** Drag `id` to the `edge` of the `target` selector ("note" is the empty section note), as the browser would, and return how far the chat landed from the line. */
  async function realDrag(id, target, edge) {
    await page.eval(`document.querySelector(".sb-scroll").scrollTop = 100`);
    await sleep(300);
    drag = null;
    const from = await box(row(id));
    const y0 = await page.eval(`${find(row(id))}.getBoundingClientRect().top + 10`);
    await page.call("Input.dispatchMouseEvent", { type: "mouseMoved", x: from.x, y: y0 });
    await page.call("Input.dispatchMouseEvent", { type: "mousePressed", x: from.x, y: y0, button: "left", buttons: 1, clickCount: 1 });
    for (let i = 1; i <= 8 && !drag; i++) {
      await page.call("Input.dispatchMouseEvent", { type: "mouseMoved", x: from.x + i * 3, y: y0 + i * 3, button: "left", buttons: 1 });
      await sleep(30);
    }
    assert.ok(drag, `${id}: the browser starts a drag`);
    await sleep(300);
    const to = await box(target);
    const y = edge === "top" ? to.top + 4 : edge === "mid" ? (to.top + to.bottom) / 2 : to.bottom - 4;
    await page.call("Input.dispatchDragEvent", { type: "dragEnter", x: to.x, y, data: drag });
    for (const yy of [y - 6, y]) {
      await page.call("Input.dispatchDragEvent", { type: "dragOver", x: to.x, y: yy, data: drag });
      await sleep(50);
    }
    const line = target === "note" ? 0 : edge === "top" ? await itemTop(target) : await itemBottom(target);
    await page.call("Input.dispatchDragEvent", { type: "drop", x: to.x, y, data: drag });
    await page.call("Input.dispatchMouseEvent", { type: "mouseReleased", x: to.x, y, button: "left", buttons: 0 });
    await sleep(800);
    return (await itemTop(row(id))) - line;
  }

  // Across sections, upper to lower and back: the chat lands on the line and the rows above it stay.
  assert.ok(Math.abs(await realDrag("r2", row("t2"), "bottom")) <= 2, "upper to lower section: the chat lands on the line");
  assert.ok(Math.abs(await realDrag("t1", row("r1"), "top")) <= 2, "lower to upper section: the chat lands on the line");
  await realDrag("r3", row("r4"), "bottom");
  // Into the empty section: the item under the pointer leaves the list with the drop.
  await realDrag("t2", "note", "mid");
  assert.deepEqual(page.errors, [], "no drop throws");
  console.log("sidebar drag real: ok");
} finally {
  for (const page of pages) await page.close().catch(() => {});
  await engine.close();
}
