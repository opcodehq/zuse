// Exercise the real sidebar model through Vite so its DOM and icon imports resolve normally.
import assert from "node:assert/strict";
import { createServer } from "vite";
import { flush } from "solid-js";

const server = await createServer({ server: { middlewareMode: true } });
try {
  const { setState } = await server.ssrLoadModule("/src/core/store.ts");
  const { view } = await server.ssrLoadModule("/src/core/view.ts");
  const { layout } = await server.ssrLoadModule("/src/features/sidebar/model.ts");
  const { option, setOption, setOrganization } = await server.ssrLoadModule("/src/features/sidebar/prefs.ts");
  const at = Date.now();
  const snapshot = (query = "") => layout({ at, query, dragging: false });
  const rows = (query = "") => snapshot(query).items.filter(item => item.kind === "row").map(item => item.chatId);
  const chat = (id, spaceId) => ({ id, spaceId, deviceId: "home", title: "Matching thread", archived: false, createdAt: new Date(at).toISOString() });
  setOrganization("threads");
  setState(draft => {
    draft.chats = { a: chat("a", "alpha"), b: chat("b", "beta") };
    draft.spaces = {
      alpha: { id: "alpha", deviceId: "home", path: "/alpha" },
      beta: { id: "beta", deviceId: "home", path: "/beta" },
    };
    draft.workspaceSynced = true;
    draft.zappersReady = false;
  });
  flush();
  assert.deepEqual(rows(), ["a", "b"], "A pending Zapper watch must not hide regular chats");
  setOption("layout", "activity");
  setState(draft => { draft.workspaceSynced = false; });
  flush();
  assert.deepEqual(rows(), [], "A partially applied first snapshot must not observe unready Activity candidates");
  setState(draft => { draft.workspaceSynced = true; });
  flush();
  assert.deepEqual(rows(), ["a", "b"], "Activity must also remain usable while Zappers load");
  setOption("layout", "standard");
  setOption("spaceFilter", "alpha");
  flush();
  assert.deepEqual(rows("Matching"), ["a"], "Search must honor the visible project filter");
  setOption("showProjectFilter", false);
  flush();
  assert.equal(view.preferences["sidebar.spaceFilter"], null, "Clear the saved filter too");
  assert.equal(option("spaceFilter"), null, "Hiding project filter controls must clear the filter");
  assert.deepEqual(rows(), ["a", "b"]);
  setOption("compact", false);
  flush();
  assert.ok(snapshot().items.filter(item => item.kind === "row").every(item => item.size - item.top === 50), "Detailed cards match the desktop's 50px height");
  setOrganization("projects");
  setOption("compact", true);
  flush();
  assert.ok(snapshot().items.filter(item => item.kind === "row").every(item => item.size - item.top === 28), "Compact rows match the desktop's 28px height");
  setOrganization("threads");
  setState(draft => { draft.chats = {}; draft.workspaceSynced = false; });
  flush();
  assert.equal(snapshot().items[0]?.text, "Loading threads…", "Loading must not claim there is no history");
  setState(draft => { draft.workspaceSynced = true; });
  flush();
  assert.equal(snapshot().items[0]?.text, "No sessions yet");
  console.log("Sidebar state regressions passed");
} finally {
  await server.close();
}
