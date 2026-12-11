// The "Thread archived" toast and its Undo stay open while the pointer is over the toast, and expire after it leaves.
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let page;

try {
  page = await openBrowser(engine.url, { width: 1280, height: 700 });
  // A headless window has no focus, and an unfocused window pauses every toast countdown.
  await page.call("Emulation.setFocusEmulationEnabled", { enabled: true });
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
  const config = { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" };
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "undo-space", deviceId, path: process.cwd(), name: "undo", gitDetected: false });
  for (const id of ["undo-a", "undo-b"]) {
    await engine.rpc("Mutate", { op: "createChat", chatId: id, spaceId: "undo-space", branch: "main", config });
    await engine.rpc("Mutate", { op: "renameChat", chatId: id, title: id });
  }
  const archived = (id) => page.eval(`window.__zuse.state.chats[${JSON.stringify(id)}]?.archived === true`);
  const toastText = `document.querySelector(".toast")?.innerText.includes("Thread archived")`;
  const move = (x, y) => page.call("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });

  // Pointer away: the toast and the Undo window expire after five seconds.
  await page.waitFor(`document.querySelector('[aria-label="Archive undo-b"]')`);
  await page.click(`[aria-label="Archive undo-b"]`);
  await page.waitFor(toastText);
  await move(5, 5);
  await sleep(6500);
  assert.equal(await page.eval(`!!document.querySelector(".toast")`), false, "toast closes without hover");
  assert.equal(await archived("undo-b"), true);

  // Pointer over the toast: it stays past five seconds, and Undo still restores the chat.
  await page.click(`[aria-label="Archive undo-a"]`);
  await page.waitFor(toastText);
  const box = await page.eval(`(() => { const r = document.querySelector(".toast").getBoundingClientRect(); return { x: r.x + 8, y: r.y + r.height / 2 } })()`);
  await move(box.x, box.y);
  await sleep(6500);
  assert.equal(await page.eval(toastText), true, "toast stays while hovered");
  await page.press(`.toast-action`);
  await page.waitFor(`window.__zuse.state.chats["undo-a"]?.archived !== true`);
  assert.equal(await page.eval(`!!document.querySelector(".toast")`), false, "toast closes after Undo");
  console.log("undo-toast: ok");
} finally {
  await page?.close();
  await engine.close();
}
