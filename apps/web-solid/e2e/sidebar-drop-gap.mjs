// A chat dragged over a section drops above or below a row by the row's centerline. The gap between two
// rows takes the drop too, and a line shows where the chat will land before the pointer is released.
// Only the row element took drops, so the gap refused them and the chat went back to where it came from.
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const pages = [];

const members = async () => (await engine.rpc("WatchSidebarPreferences")).sections.find((s) => s.id === "section-gap")?.session_ids ?? [];

try {
  const page = await openBrowser(engine.url, { width: 1280, height: 800 });
  pages.push(page);
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
  const config = { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" };
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "gap-space", deviceId, path: engine.root, name: "gap", gitDetected: false });
  for (const id of ["gap-a", "gap-b", "gap-c"]) {
    await engine.rpc("Mutate", { op: "createChat", chatId: id, spaceId: "gap-space", branch: "main", config });
    await engine.rpc("Mutate", { op: "renameChat", chatId: id, title: `Thread ${id}` });
  }
  await engine.rpc("Mutate", { op: "changeSidebarPin", change: { action: "section", change: { action: "create", id: "section-gap", name: "gap" } } });
  for (const id of ["gap-a", "gap-b"]) {
    await engine.rpc("Mutate", { op: "changeSidebarPin", change: { action: "section", change: { action: "assign", sessionId: id, sectionId: "section-gap" } } });
  }
  await page.waitFor(`document.querySelectorAll(".sb-row[data-chat-id]").length === 3`);
  assert.deepEqual(await members(), ["gap-a", "gap-b"]);

  /** Start a drag of gap-c and return the geometry of the two section rows. */
  const begin = () => page.eval(`(async () => {
    window.__dt = new DataTransfer();
    document.querySelector('.sb-row[data-chat-id="gap-c"]').dispatchEvent(new DragEvent("dragstart", { bubbles: true, cancelable: true, dataTransfer: window.__dt }));
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    const box = (id) => { const r = document.querySelector('.sb-row[data-chat-id="' + id + '"]').getBoundingClientRect(); return { top: r.top, bottom: r.bottom, x: r.left + r.width / 2 }; };
    return { a: box("gap-a"), b: box("gap-b") };
  })()`);
  /** Send dragover at a point; report whether it was accepted and which list items carry a line. */
  const over = (x, y) => page.eval(`(() => {
    const el = document.elementFromPoint(${x}, ${y});
    const event = new DragEvent("dragover", { bubbles: true, cancelable: true, clientX: ${x}, clientY: ${y}, dataTransfer: window.__dt });
    el.dispatchEvent(event);
    return new Promise((r) => requestAnimationFrame(() => r({
      accepted: event.defaultPrevented,
      marks: [...document.querySelectorAll(".sb-item.sb-drop-before, .sb-item.sb-drop-after")].map((e) => (e.classList.contains("sb-drop-before") ? "before:" : "after:") + e.querySelector(".sb-row")?.dataset.chatId),
    })));
  })()`);
  const release = (x, y) => page.eval(`(() => {
    const el = document.elementFromPoint(${x}, ${y});
    el.dispatchEvent(new DragEvent("drop", { bubbles: true, cancelable: true, clientX: ${x}, clientY: ${y}, dataTransfer: window.__dt }));
    el.dispatchEvent(new DragEvent("dragend", { bubbles: true, dataTransfer: window.__dt }));
    return true;
  })()`);
  const cancel = () => page.eval(`document.querySelector('.sb-row[data-chat-id="gap-c"]').dispatchEvent(new DragEvent("dragend", { bubbles: true, dataTransfer: window.__dt }))`);

  // Above the centerline of the first row: before it.
  let g = await begin();
  let r = await over(g.a.x, g.a.top + 4);
  assert.ok(r.accepted && r.marks.join() === "before:gap-a", `above the first centerline: ${JSON.stringify(r)}`);
  // Below the centerline of the first row: after it.
  r = await over(g.a.x, g.a.bottom - 4);
  assert.ok(r.accepted && r.marks.join() === "after:gap-a", `below the first centerline: ${JSON.stringify(r)}`);
  // In the gap between the two rows: the drop is accepted and lands before the second row.
  const gapY = (g.a.bottom + g.b.top) / 2;
  assert.ok(g.b.top - g.a.bottom > 0, "the rows have a gap");
  r = await over(g.a.x, gapY);
  assert.ok(r.accepted && r.marks.join() === "before:gap-b", `in the gap: ${JSON.stringify(r)}`);
  await release(g.a.x, gapY);
  for (let i = 0; i < 40 && (await members()).length < 3; i++) await sleep(100);
  assert.deepEqual(await members(), ["gap-a", "gap-c", "gap-b"], "a drop in the gap lands between the rows");

  // Below the centerline of the last row: after it.
  await page.waitFor(`document.querySelectorAll('.sb-row[data-chat-id]').length === 3`);
  await engine.rpc("Mutate", { op: "changeSidebarPin", change: { action: "section", change: { action: "assign", sessionId: "gap-c", sectionId: null } } });
  await page.waitFor(`document.querySelector('.sb-row[data-chat-id="gap-c"]')`);
  g = await begin();
  r = await over(g.b.x, g.b.bottom - 4);
  assert.ok(r.accepted && r.marks.join() === "after:gap-b", `below the last centerline: ${JSON.stringify(r)}`);
  await release(g.b.x, g.b.bottom - 4);
  for (let i = 0; i < 40 && (await members()).length < 3; i++) await sleep(100);
  assert.deepEqual(await members(), ["gap-a", "gap-b", "gap-c"], "below the last row lands last");

  // Empty Pinned: while a chat is dragged it shows a drop note, and a drop on the note pins the chat.
  await engine.rpc("Mutate", { op: "changeSidebarPin", change: { action: "section", change: { action: "assign", sessionId: "gap-c", sectionId: null } } });
  await page.waitFor(`document.querySelector('.sb-row[data-chat-id="gap-c"]')`);
  assert.equal(await page.eval(`!!document.querySelector(".sb-note")`), false, "no drop note before a drag");

  // The unsectioned list keeps its activity order: all of its rows light up together, with no line between rows.
  await engine.rpc("Mutate", { op: "createChat", chatId: "gap-d", spaceId: "gap-space", branch: "main", config });
  await engine.rpc("Mutate", { op: "renameChat", chatId: "gap-d", title: "Thread gap-d" });
  await page.waitFor(`document.querySelector('.sb-row[data-chat-id="gap-d"]')`);
  await begin();
  const regular = await page.eval(`(() => { const r = document.querySelector('.sb-row[data-chat-id="gap-d"]').getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + 4 }; })()`);
  await over(regular.x, regular.y);
  const zone = await page.eval(`[...document.querySelectorAll(".sb-drop-zone, .sb-drop-before, .sb-drop-after, .sb-drop-into")].map((e) => [...e.classList].find((c) => c.startsWith("sb-drop-")) + ":" + (e.querySelector("[data-chat-id]")?.dataset.chatId ?? e.className.split(" ")[0])).sort().join()`);
  assert.ok(zone.includes("sb-drop-zone:gap-c") && zone.includes("sb-drop-zone:gap-d") && !/before|after|into/.test(zone), `the whole unsectioned list is marked: ${zone}`);
  await cancel();
  await begin();
  await page.waitFor(`[...document.querySelectorAll(".sb-note")].some((e) => e.textContent.trim() === "Drop sessions here" && e.dataset.drop === "true")`);
  const note = await page.eval(`(() => { const r = [...document.querySelectorAll(".sb-note")].find((e) => e.dataset.drop === "true").getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`);
  r = await over(note.x, note.y);
  assert.ok(r.accepted, "the empty Pinned note takes the drop");
  await release(note.x, note.y);
  for (let i = 0; i < 40 && !(await engine.rpc("WatchSidebarPreferences")).pinnedSessionIds?.includes("gap-c"); i++) await sleep(100);
  assert.ok((await engine.rpc("WatchSidebarPreferences")).pinnedSessionIds?.includes("gap-c"), "the chat is pinned");
  console.log("sidebar drop gap: ok");
} finally {
  for (const page of pages) await page.close().catch(() => {});
  await engine.close();
}
