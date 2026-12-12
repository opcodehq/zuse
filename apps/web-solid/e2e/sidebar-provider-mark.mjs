// A chat shows its provider: a chat nested under a project on its lead, a chat in a section as a badge on the
// project avatar. A project header has no provider badge, so a section chat is not mistaken for a project.
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";
import { rmSync } from "node:fs";

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets });
let page;

try {
  page = await openBrowser(engine.url, { width: 1280, height: 800 });
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
  const config = { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" };
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "mark-space", deviceId, path: engine.root, name: "mark", gitDetected: false });
  for (const id of ["mark-nested", "mark-section"]) {
    await engine.rpc("Mutate", { op: "createChat", chatId: id, spaceId: "mark-space", branch: "main", config });
    await engine.rpc("Mutate", { op: "renameChat", chatId: id, title: `Thread ${id}` });
  }
  await engine.rpc("Mutate", { op: "changeSidebarPin", change: { action: "section", change: { action: "create", id: "section-mark", name: "mark section" } } });
  await engine.rpc("Mutate", { op: "changeSidebarPin", change: { action: "section", change: { action: "assign", sessionId: "mark-section", sectionId: "section-mark" } } });
  await page.waitFor(`!!document.querySelector('.sb-row[data-chat-id="mark-nested"]') && !!document.querySelector('.sb-row[data-chat-id="mark-section"]')`);

  const count = (selector) => page.eval(`document.querySelector(${JSON.stringify(selector)}) ? 1 : 0`);
  // The nested chat has the provider icon on its lead, not the git branch icon.
  assert.equal(await count('.sb-row[data-chat-id="mark-nested"] .sb-row-lead .sb-branch svg'), 1, "the nested chat has a lead mark");
  assert.equal(await count('.sb-row[data-chat-id="mark-nested"] .sb-avatar-provider'), 0, "the nested chat has no avatar badge");
  // The section chat has the project avatar with a provider badge.
  assert.equal(await count('.sb-row[data-chat-id="mark-section"] .sb-avatar-wrap .sb-avatar-provider svg'), 1, "the section chat has a provider badge");
  // A project header has no provider badge.
  assert.equal(await page.eval(`document.querySelectorAll(".sb-head .sb-avatar-provider").length`), 0, "the project header has no provider badge");
  const lead = await page.eval(`document.querySelector('.sb-row[data-chat-id="mark-nested"] .sb-row-lead .sb-branch').innerHTML`);
  assert.ok(!lead.includes("git-state-branch"), "the nested lead mark is not the git branch icon");

  const errors = page.errors.filter((e) => !/github\.com/.test(e));
  assert.deepEqual(errors, [], "page errors");
  console.log("sidebar provider mark ok");
} finally {
  await page?.close();
  await engine.close();
  if (!process.env.ZUSE_ASSETS) rmSync(assets, { recursive: true, force: true });
}
