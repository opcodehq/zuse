// Multi-computer mode: a computer frame opens the Undo window, and the shell shows its toast.
// The toast and Ctrl/Cmd+Z stay available while the pointer is over the toast, and end together once it closes.
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let page;

try {
  page = await openBrowser(engine.url, { width: 1280, height: 700 });
  await page.call("Emulation.setFocusEmulationEnabled", { enabled: true });
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
  const config = { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" };
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "multi-space", deviceId, path: process.cwd(), name: "multi", gitDetected: false });
  for (const id of ["multi-a", "multi-b", "multi-c"]) {
    await engine.rpc("Mutate", { op: "createChat", chatId: id, spaceId: "multi-space", branch: "main", config });
    await engine.rpc("Mutate", { op: "renameChat", chatId: id, title: id });
  }

  // Save a second computer (this engine again) before the app starts: the shell then runs in multi-computer mode with frame "f1".
  // The running page rewrites its own saved list as it unloads, so the list is seeded in the next document.
  await page.call("Page.addScriptToEvaluateOnNewDocument", { source: `(() => {
    const saved = JSON.stringify([{ id: "f1", recipe: { kind: "owner" }, label: "f1" }]);
    localStorage.setItem("zuse.computer-workspaces.v1", saved);
    sessionStorage.setItem("zuse.computer-workspaces.v1.pending", saved);
    // The shell drops a computer that reports the device of another one, and this frame reaches the same engine.
    // Give its snapshots another device id, then let the shell handle them as usual.
    addEventListener("message", (event) => {
      const data = event.data;
      if (data?.type !== "zuse.computer.snapshot" || data.rewritten) return;
      event.stopImmediatePropagation();
      const snapshot = { ...data.snapshot, deviceId: "frame-device" };
      dispatchEvent(new MessageEvent("message", { data: { ...data, snapshot, rewritten: true }, origin: event.origin, source: event.source }));
    }, true);
  })()` });
  await page.call("Page.reload"); // engine.url differs from the current URL only by its hash, so goto() would not reload
  await page.waitFor(`document.querySelector('.mc-shell[data-multi="true"]') && document.querySelector("iframe.mc-frame")`);
  const inFrame = (code) => page.eval(`(() => { const w = document.querySelector("iframe.mc-frame").contentWindow; return (${code}) })()`);
  await page.waitFor(`(() => { const w = document.querySelector("iframe.mc-frame").contentWindow; return w.__zuse?.state.workspaceSynced && w.__zuse.state.chats["multi-a"] })()`);
  const archived = (id) => inFrame(`w.__zuse.state.chats[${JSON.stringify(id)}]?.archived === true`);
  const toastUp = `[...document.querySelectorAll(".toast")].some((t) => t.innerText.includes("Thread updated"))`;
  const move = (x, y) => page.call("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
  const hoverToast = async () => {
    // Both the app and the shell mount a toast stack at the same spot; the last one is on top.
    const box = await page.eval(`(() => { const r = [...document.querySelectorAll(".toast")].at(-1).getBoundingClientRect(); return { x: r.x + 8, y: r.y + r.height / 2 } })()`);
    await move(box.x, box.y);
    await move(box.x + 2, box.y);
  };
  const archive = async (id) => {
    await move(5, 5);
    // The shell's own rows send this action to the frame.
    await page.eval(`document.querySelector("iframe.mc-frame").contentWindow.postMessage({ type: "zuse.computer.action", frame: "f1", action: { kind: "archive", chat: ${JSON.stringify(id)}, archived: true } }, location.origin)`);
    await page.waitFor(toastUp);
    assert.equal(await inFrame(`!!w.document.querySelector(".toast")`), false, "the frame shows no toast");
  };
  // The app also mounts a hidden toast stack, so the visible Undo button is the last one.
  const pressUndo = async () => {
    const box = await page.eval(`(() => { const r = [...document.querySelectorAll(".toast-action")].at(-1).getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 } })()`);
    for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) await page.call("Input.dispatchMouseEvent", { type, x: box.x, y: box.y, button: "left", clickCount: 1 });
  };
  const ctrlZ = () => page.key("z", "KeyZ", 90, 2);

  // 1. Pointer away: the toast closes after five seconds and Ctrl+Z then does nothing.
  await archive("multi-a");
  await sleep(6500);
  assert.equal(await page.eval(`!!document.querySelector(".toast")`), false, "toast closes without hover");
  await ctrlZ();
  await sleep(500);
  assert.equal(await archived("multi-a"), true, "Ctrl+Z does nothing after the toast closed");

  // 2. Pointer over the toast: Ctrl+Z still works after five seconds.
  await archive("multi-b");
  await hoverToast();
  await sleep(6500);
  assert.equal(await page.eval(toastUp), true, "toast stays while hovered");
  await ctrlZ();
  await page.waitFor(`!document.querySelector(".toast")`);
  await page.waitFor(`document.querySelector("iframe.mc-frame").contentWindow.__zuse.state.chats["multi-b"]?.archived !== true`);

  // 3. Pointer over the toast: the Undo button still works after five seconds.
  await archive("multi-c");
  await hoverToast();
  await sleep(6500);
  assert.equal(await page.eval(toastUp), true, "toast stays while hovered");
  await pressUndo();
  await page.waitFor(`document.querySelector("iframe.mc-frame").contentWindow.__zuse.state.chats["multi-c"]?.archived !== true`);
  await page.waitFor(`!document.querySelector(".toast")`);

  // 4. A newer archive replaces the older Undo: the older toast is gone and Undo restores the newer chat only.
  await archive("multi-b");
  await archive("multi-c");
  assert.equal(await page.eval(`[...document.querySelectorAll(".toast-region")].at(-1).querySelectorAll(".toast").length`), 1, "one toast for the latest action");
  await pressUndo();
  await page.waitFor(`document.querySelector("iframe.mc-frame").contentWindow.__zuse.state.chats["multi-c"]?.archived !== true`);
  assert.equal(await archived("multi-b"), true, "the older action is not restored");


  // 5. The primary computer shares the shell toast stack: its Undo and Ctrl+Z also outlast five seconds under the pointer.
  await move(5, 5);
  const row = `.mc-activity-row:has(button[data-computer="primary"][data-chat="multi-c"])`;
  await page.waitFor(`document.querySelector(${JSON.stringify(row)})`);
  // The row actions show on hover, and the menu opens on a real pointer click.
  const at = await page.eval(`(() => { const r = document.querySelector(${JSON.stringify(row)}).getBoundingClientRect(); return { x: r.x + 40, y: r.y + r.height / 2 } })()`);
  await move(at.x, at.y);
  await page.press(`${row} [aria-label="More actions"]`);
  await page.waitFor(`[...document.querySelectorAll(".menu-item")].some((i) => i.innerText.trim() === "Archive")`);
  const item = await page.eval(`(() => { const r = [...document.querySelectorAll(".menu-item")].find((i) => i.innerText.trim() === "Archive").getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 } })()`);
  for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) await page.call("Input.dispatchMouseEvent", { type, x: item.x, y: item.y, button: "left", clickCount: 1 });
  await page.waitFor(`window.__zuse.state.chats["multi-c"]?.archived === true`);
  await page.waitFor(`[...document.querySelectorAll(".toast")].some((t) => t.innerText.includes("Thread archived"))`);
  await hoverToast();
  await sleep(6500);
  assert.equal(await page.eval(`[...document.querySelectorAll(".toast")].some((t) => t.innerText.includes("Thread archived"))`), true, "primary toast stays while hovered");
  await ctrlZ();
  await page.waitFor(`window.__zuse.state.chats["multi-c"]?.archived !== true`);
  await page.waitFor(`!document.querySelector(".toast")`);

  console.log("undo-multi: ok");
} finally {
  await page?.close();
  await engine.close();
}
