// A chat moved into a section is sent to the engine at once, not with the next sidebar action.
// The move went into a queue that `pump` read back in the same tick, saw empty, and left unsent until
// another pin or section change ran; a reload in between lost it, and other browsers never saw it.
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const pages = [];

/** The engine's own list of the section's members. */
const members = async () => (await engine.rpc("WatchSidebarPreferences")).sections.find((s) => s.id === "section-review")?.session_ids ?? [];

async function waitForMembers(expected, label) {
  let last = [];
  for (let i = 0; i < 40; i++) {
    last = await members();
    if (JSON.stringify(last) === JSON.stringify(expected)) return;
    await sleep(100);
  }
  assert.deepEqual(last, expected, label);
}

try {
  const page = await openBrowser(engine.url, { width: 1280, height: 800 });
  pages.push(page);
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
  const config = { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" };
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "move-space", deviceId, path: engine.root, name: "move", gitDetected: false });
  for (const id of ["move-a", "move-b"]) {
    await engine.rpc("Mutate", { op: "createChat", chatId: id, spaceId: "move-space", branch: "main", config });
    await engine.rpc("Mutate", { op: "renameChat", chatId: id, title: `Thread ${id}` });
  }
  await engine.rpc("Mutate", { op: "changeSidebarPin", change: { action: "section", change: { action: "create", id: "section-review", name: "review" } } });
  await page.waitFor(`document.querySelectorAll(".sb-row[data-chat-id]").length === 2`);

  /** The row menu's "Move to section" entry, driven with real pointer events. */
  const moveToSection = async (chatId) => {
    await page.eval(`document.querySelector('.sb-row[data-chat-id="${chatId}"]').dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 200, clientY: 200 })); true`);
    const tag = (text, mark) => page.eval(`(() => { const item = [...document.querySelectorAll(".menu-item")].find((e) => e.textContent.trim().startsWith(${JSON.stringify(text)})); if (!item) return false; item.setAttribute("data-e2e", ${JSON.stringify(mark)}); return true })()`);
    await page.waitFor(`[...document.querySelectorAll(".menu-item")].some((e) => e.textContent.trim().startsWith("Move to section"))`);
    await tag("Move to section", "move-trigger");
    await page.press(`[data-e2e="move-trigger"]`);
    await page.waitFor(`[...document.querySelectorAll(".menu-item")].some((e) => e.textContent.trim() === "review")`);
    await tag("review", "move-target");
    await page.press(`[data-e2e="move-target"]`);
  };

  // One move, then nothing: the engine must have it without any further sidebar action.
  await moveToSection("move-a");
  await waitForMembers(["move-a"], "the first move reaches the engine on its own");

  // Moves keep their order.
  await moveToSection("move-b");
  await waitForMembers(["move-a", "move-b"], "the second move follows the first");

  // A reload keeps both.
  await page.goto(engine.url);
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced`);
  assert.deepEqual(await members(), ["move-a", "move-b"], "the section survives a reload");
  console.log("sidebar section move: ok");
} finally {
  for (const page of pages) await page.close().catch(() => {});
  await engine.close();
}
