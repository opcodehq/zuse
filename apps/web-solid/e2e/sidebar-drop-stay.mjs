// A chat dropped between two sections lands where the pointer let go, also when the drop adds or removes
// the Pinned section above. The list scrolls by the height that moved above the drop, so nothing jumps. The old scroll kept the chat at the spot it was dragged from, and the list
// then jumped by the distance between the two sections.
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const pages = [];

try {
  const page = await openBrowser(engine.url, { width: 1280, height: 640 });
  pages.push(page);
  const ready = () => page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  await ready();
  // One-line rows under a project heading, so every section and its neighbours fit the window at once.
  await page.eval(`localStorage.setItem("zuse.web.preferences.v1", JSON.stringify({ desktopSidebar: true, sidebarView: "projects", "sidebar.density": "compact" })); window.__zuse = undefined; location.reload(); true`);
  await ready();
  const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
  const config = { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" };
  const change = (c) => engine.rpc("Mutate", { op: "changeSidebarPin", change: c });
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "stay-space", deviceId, path: engine.root, name: "stay", gitDetected: false });
  const make = async (id) => {
    await engine.rpc("Mutate", { op: "createChat", chatId: id, spaceId: "stay-space", branch: "main", config });
    await engine.rpc("Mutate", { op: "renameChat", chatId: id, title: `Thread ${id}` });
  };
  const ids = ["p1", "r1", "r2", "r3", "r4", "t1", "t2", ...Array.from({ length: 8 }, (_, i) => `x${i}`)];
  for (const id of ids) await make(id);
  for (const [id, name] of [["review", "review"], ["test", "test"], ["test-2", "test-2"]]) await change({ action: "section", change: { action: "create", id, name } });
  for (const id of ["r1", "r2", "r3", "r4"]) await change({ action: "section", change: { action: "assign", sessionId: id, sectionId: "review" } });
  for (const id of ["t1", "t2"]) await change({ action: "section", change: { action: "assign", sessionId: id, sectionId: "test" } });
  await change({ action: "pin", sessionId: "p1", after: null, before: null });
  await page.waitFor(`document.querySelectorAll(".sb-row[data-chat-id]").length === ${ids.length}`);

  const scrollTo = (top) => page.eval(`(() => { const s = document.querySelector(".sb-scroll"); s.scrollTop = ${top}; return new Promise((r) => setTimeout(() => r(s.scrollTop), 200)); })()`);
  const itemTop = (id) => page.eval(`document.querySelector('.sb-row[data-chat-id="${id}"]').closest(".sb-item").getBoundingClientRect().top`);
  const itemBottom = (id) => page.eval(`document.querySelector('.sb-row[data-chat-id="${id}"]').closest(".sb-item").getBoundingClientRect().bottom`);
  const begin = (id) => page.eval(`(async () => {
    window.__dt = new DataTransfer();
    document.querySelector('.sb-row[data-chat-id="${id}"]').dispatchEvent(new DragEvent("dragstart", { bubbles: true, cancelable: true, dataTransfer: window.__dt }));
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    return true;
  })()`);
  const send = (type, x, y) => page.eval(`(() => { const el = document.elementFromPoint(${x}, ${y}); el.dispatchEvent(new DragEvent(${JSON.stringify(type)}, { bubbles: true, cancelable: true, clientX: ${x}, clientY: ${y}, dataTransfer: window.__dt })); return true; })()`);

  /**
   * Drag `id` to the `where` side of `target`. A chat lands with its top on the line, so the rows above it stay.
   * Inside one section a chat from above leaves a gap that closes. Nothing below the section moves then, and it lands above the line.
   */
  async function move(id, target, where, label, same = false) {
    await begin(id);
    await sleep(300);
    const box = await page.eval(`(() => { const r = document.querySelector('.sb-row[data-chat-id="${target}"]').getBoundingClientRect(); return { x: r.left + r.width / 2, top: r.top, bottom: r.bottom }; })()`);
    const y = where === "before" ? box.top + 4 : box.bottom - 4;
    await send("dragover", box.x, y);
    await sleep(100);
    const line = where === "before" ? await itemTop(target) : await itemBottom(target);
    const fromAbove = same && (await itemBottom(id)) <= line + 1;
    const below = await itemTop("x7");
    await send("drop", box.x, y);
    await send("dragend", box.x, y);
    await sleep(900);
    const landed = fromAbove ? await itemBottom(id) : await itemTop(id);
    assert.ok(Math.abs(landed - line) <= 2, `${label}: the chat landed ${landed - line}px from the line`);
    // A move inside one section changes no height below it, so nothing there may move.
    if (same) assert.ok(Math.abs((await itemTop("x7")) - below) <= 1, `${label}: the rows below moved ${(await itemTop("x7")) - below}px`);
  }

  // Review to test, below it.
  await scrollTo(120);
  await move("r2", "t2", "before", "review to test");
  // Test back to review, above it.
  await scrollTo(120);
  await move("t1", "r3", "after", "test to review");
  // Inside one section, down below the last chat and up above the first one.
  await scrollTo(120);
  await move("r1", "r4", "after", "down inside a section", true);
  await scrollTo(120);
  await move("r3", "r1", "before", "up inside a section", true);
  await scrollTo(120);
  await move("r2", "r4", "after", "down inside a section, third chat", true);
  // The last pinned chat leaves Pinned: the whole section goes away above the drop.
  await scrollTo(200);
  await move("p1", "t2", "after", "leaving Pinned");
  // The first chat enters Pinned: the section appears with the drag and its note takes the chat.
  await scrollTo(0);
  await begin("x0");
  await sleep(300);
  // The Pinned note may sit above the visible part; the pointer would have scrolled there.
  await page.eval(`document.querySelector(".sb-scroll").scrollTop = 0`);
  await sleep(300);
  const note = await page.eval(`(() => { const n = [...document.querySelectorAll(".sb-note")].find((e) => e.dataset.drop === "true" && e.closest(".sb-item").previousElementSibling === null || e.textContent.trim() === "Drop sessions here"); const r = n.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2, top: n.closest(".sb-item").getBoundingClientRect().top }; })()`);
  await send("dragover", note.x, note.y);
  await send("drop", note.x, note.y);
  await send("dragend", note.x, note.y);
  await sleep(900);
  const entered = await itemTop("x0");
  assert.ok(Math.abs(entered - note.top) <= 2, `entering Pinned: the chat landed ${entered - note.top}px from the note`);
  // An empty section's note is as tall as the first chat it takes, so the drop changes no height.
  await scrollTo(0);
  await begin("x1");
  await sleep(300);
  const empty = await page.eval(`(() => { const n = [...document.querySelectorAll(".sb-note")].find((e) => e.textContent.trim() === "Drop sessions here"); const item = n.closest(".sb-item"); const r = n.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2, height: item.getBoundingClientRect().height, total: document.querySelector(".sb-scroll").scrollHeight }; })()`);
  const first = await page.eval(`document.querySelector('.sb-row[data-chat-id="x0"]').closest(".sb-item").getBoundingClientRect().height`);
  assert.equal(empty.height, first, "the empty section's note is as tall as the first chat of a section");
  await send("dragover", empty.x, empty.y);
  await send("drop", empty.x, empty.y);
  await send("dragend", empty.x, empty.y);
  await sleep(900);
  const total = await page.eval(`document.querySelector(".sb-scroll").scrollHeight`);
  assert.equal(total, empty.total, "dropping into an empty section changes no height");
  const stale = page.errors.filter((e) => /Stale read/.test(e));
  assert.deepEqual(stale, [], "a drop raises no stale read");
  console.log("sidebar drop stay: ok");
} finally {
  for (const page of pages) await page.close().catch(() => {});
  await engine.close();
}
