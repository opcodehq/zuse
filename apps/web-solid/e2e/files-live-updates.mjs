// The Files tab while something keeps writing to the checkout: the change stream stays open, unchanged rows and the
// open file keep still, and real changes show up. Archiving another chat must not cut the stream.
// Prints its measurements before asserting. FILES_SHOTS=<dir> also saves screenshots.
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const scratch = mkdtempSync(join(tmpdir(), "zuse-files-live-"));
const project = join(scratch, "alpha");
const gitEnv = { PATH: process.env.PATH, HOME: scratch, GIT_AUTHOR_NAME: "Fixture", GIT_AUTHOR_EMAIL: "fixture@example.invalid", GIT_COMMITTER_NAME: "Fixture", GIT_COMMITTER_EMAIL: "fixture@example.invalid" };
const git = (...args) => execFileSync("git", args, { cwd: project, env: gitEnv, stdio: "pipe" });
const write = (path, text) => { const file = join(project, path); mkdirSync(dirname(file), { recursive: true }); writeFileSync(file, text); };
const code = (n) => Array.from({ length: 120 }, (_, i) => `export const value${i} = ${n + i};`).join("\n") + "\n";

mkdirSync(project);
git("init", "-q", "-b", "main");
write("README.md", "# alpha\n");
write("docs/guide.md", "guide\n");
write("src/app.ts", code(0));
for (let i = 0; i < 8; i++) write(`src/mod${i}.ts`, code(i));
for (let i = 0; i < 4; i++) write(`src/components/card${i}.tsx`, code(i));
// More than one listing page, so a reload that forgets the later pages is visible.
for (let i = 0; i < 620; i++) write(`big/f${String(i).padStart(3, "0")}.txt`, "x\n");
git("add", "-A");
git("commit", "-qm", "Initial commit");
mkdirSync(join(scratch, "plain"));
// Where the thread moves later, as a new thread does once its worktree is ready.
const worktree = join(scratch, "alpha-worktree");
git("worktree", "add", "-q", "-b", "topic", worktree);

const shots = process.env.FILES_SHOTS;
if (shots) mkdirSync(shots, { recursive: true });
const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets });
let page, desktop;
try {
  page = await openBrowser(engine.url);
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
  const config = { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" };
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "alpha", deviceId, path: project, name: "alpha", gitDetected: true });
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "plain", deviceId, path: join(scratch, "plain"), name: "plain", gitDetected: false });
  await engine.rpc("Mutate", { op: "createChat", chatId: "watched", spaceId: "alpha", branch: "main", config });
  await engine.rpc("Mutate", { op: "createChat", chatId: "other", spaceId: "plain", config });
  await engine.rpc("Mutate", { op: "renameChat", chatId: "watched", title: "Working thread" });
  await engine.rpc("Mutate", { op: "renameChat", chatId: "other", title: "Other thread" });

  // Record the page's file streams and, once per painted frame, what the Files tab looks like.
  await page.call("Page.addScriptToEvaluateOnNewDocument", { source: `(${function () {
    localStorage.setItem("zuse.web.preferences.v1", JSON.stringify({ theme: window.name || "dark", sidebarView: "threads", rightPanelWidth: 860, rightPanelSized: true }));
    sessionStorage.setItem("zuse.web.tab.v1", JSON.stringify({ selectedChatId: "watched", draftProjectPath: null, rightPanel: "files" }));
    const probe = (window.__probe = { opens: 0, ends: 0, items: 0, ids: new Set(), samples: [], on: false, listings: [], hold: false, held: [] });
    probe.release = () => { probe.hold = false; for (const deliver of probe.held.splice(0)) deliver(); };
    const send = WebSocket.prototype.send;
    WebSocket.prototype.send = function (data) {
      if (typeof data === "string" && data.includes('"WatchWorkspaceFiles"')) { probe.ids.add(JSON.parse(data).id); probe.opens++; }
      if (typeof data === "string" && data.includes('"ListWorkspaceDirectory"')) {
        probe.listings.push(JSON.parse(data).params);
        if (probe.hold) return void probe.held.push(() => send.call(this, data));
      }
      return send.call(this, data);
    };
    const parse = JSON.parse;
    JSON.parse = function (text, reviver) {
      const value = parse(text, reviver);
      if (value && probe.ids.has(value.id) && !value.method) { if (value.done || value.err !== undefined) probe.ends++; else if ("item" in value) probe.items++; }
      return value;
    };
    const deep = (selector) => {
      const host = document.querySelector(".ws-editor");
      const roots = host ? [host, ...[host, ...host.querySelectorAll("*")].map((e) => e.shadowRoot).filter(Boolean)] : [];
      return roots.map((root) => root.querySelector(selector)).find(Boolean) ?? null;
    };
    window.__editor = deep;
    let last = "";
    const tick = () => {
      requestAnimationFrame(tick);
      const tree = document.querySelector(".ws-tree");
      if (!probe.on || !tree) return;
      const top = tree.getBoundingClientRect().top;
      const rows = [...tree.querySelectorAll(".ws-tree-row")].map((r) => [r.dataset.path ?? "#" + r.textContent, Math.round(r.getBoundingClientRect().top - top)]);
      const sample = {
        top, height: tree.scrollHeight, rows,
        status: rows.filter(([path]) => path.startsWith("#") && !/more/i.test(path)).length,
        spinner: !!document.querySelector(".ws-editor-head [aria-label=Loading]"),
        scroll: deep(".cm-scroller")?.scrollTop ?? null,
      };
      const key = JSON.stringify(sample);
      if (key !== last) probe.samples.push(sample);
      last = key;
    };
    requestAnimationFrame(tick);
  }})()` });
  await page.goto(engine.origin + "/?files=1");
  const row = (path) => `.ws-tree-row[data-path="${path}"]`;
  await page.waitFor(`!!document.querySelector('${row("src")}')`);
  await page.click(row("src"));
  await page.waitFor(`!!document.querySelector('${row("src/app.ts")}')`);
  await page.click(row("src/components"));
  await page.waitFor(`!!document.querySelector('${row("src/components/card0.tsx")}')`);
  await page.click(row("src/app.ts"));
  await page.waitFor(`!!window.__editor(".cm-line")`);
  await page.click(row("big"));
  const height = `document.querySelector(".ws-tree").scrollHeight`;
  await page.waitFor(`${height} > 27 * 500`);
  // Load the folder's second page.
  await page.eval(`(document.querySelector(".ws-tree").scrollTop = 27 * 495, true)`);
  await page.waitFor(`[...document.querySelectorAll(".ws-tree-row")].some((r) => /more/i.test(r.textContent))`);
  await page.eval(`([...document.querySelectorAll(".ws-tree-row")].find((r) => /more/i.test(r.textContent)).click(), true)`);
  await page.waitFor(`${height} > 27 * 620`);
  await page.eval(`(document.querySelector(".ws-tree").scrollTop = 27 * 620, true)`);
  await sleep(1000);
  await page.eval(`(window.__editor(".cm-scroller").scrollTop = 400, true)`);
  await sleep(300);

  // A second viewer that reopens an ended stream 2 s later, as desktop builds up to 0.29.4 do.
  const prefix = "workspace-runtime-binding:";
  const binding = (await engine.rpc("EngineInfo")).capabilities.find((value) => value.startsWith(prefix))?.slice(prefix.length);
  const viewer = { frames: 0, ends: 0 };
  desktop = new WebSocket(`ws://127.0.0.1:${engine.ipcPort}`);
  await new Promise((resolve, reject) => ((desktop.onopen = resolve), (desktop.onerror = reject)));
  let id = 0;
  const watch = () => desktop.readyState === 1 && desktop.send(JSON.stringify({ id: ++id, method: "WatchWorkspaceFiles", params: { chatId: "watched", _zuseProfile: binding } }));
  desktop.onmessage = (event) => {
    const frame = JSON.parse(event.data);
    if ("item" in frame) viewer.frames++;
    if (frame.done || frame.err !== undefined) { viewer.ends++; setTimeout(watch, 2000); }
  };
  watch();

  // Rewrites only: nothing is added or removed, so nothing on screen may change except the open file's own text.
  await page.eval(`(window.__probe.on = true)`);
  let n = 0;
  const rewrite = async (ms) => {
    for (const end = Date.now() + ms; Date.now() < end; ) {
      n++;
      write(`src/mod${n % 8}.ts`, code(n));
      write(`big/f${String(n % 620).padStart(3, "0")}.txt`, `${n}\n`);
      if (n % 3 === 0) write("src/app.ts", code(0).replace("value30 = 30", `value30 = ${1000 + n}`));
      if (n % 4 === 0) { write("src/components/.card.tmp", code(n)); renameSync(join(project, "src/components/.card.tmp"), join(project, `src/components/card${n % 4}.tsx`)); }
      await sleep(180 + ((n * 37) % 150));
    }
  };
  await rewrite(6000);
  if (shots) await page.screenshot(join(shots, "01-files-while-an-agent-rewrites.png"));
  for (const archived of [true, false, true, false]) {
    await engine.rpc("Mutate", { op: "setChatArchived", chatId: "other", archived });
    await rewrite(1500);
  }
  await sleep(1000);
  const still = await page.eval(`(() => {
    const s = window.__probe.samples, count = (f) => new Set(s.map(f)).size, flips = (f) => s.filter((x, i) => i && f(x) && !f(s[i - 1])).length;
    return { paintedStates: s.length, treeTops: count((x) => x.top), treeHeights: [...new Set(s.map((x) => x.height))], rowLayouts: count((x) => JSON.stringify(x.rows)), statusRows: flips((x) => x.status > 0), spinners: flips((x) => x.spinner), editorScroll: [...new Set(s.map((x) => x.scroll))] };
  })()`);
  await page.eval(`(window.__probe.on = false, window.__probe.samples = [], true)`);
  if (shots) await page.screenshot(join(shots, "02-after-other-threads-are-archived.png"));

  // Real changes still arrive, in the tree and in the open file.
  await page.eval(`(document.querySelector(".ws-tree").scrollTop = 0, window.__editor(".cm-scroller").scrollTop = 0, true)`);
  write("aaa/new.txt", "new\n");
  write("src/app.ts", `// Changed on disk\n${code(0)}`);
  const seen = async (condition) => { for (let i = 0; i < 40; i++) { if (await page.eval(condition)) return true; await sleep(100); } return false; };
  const shows = {
    folder: await seen(`!!document.querySelector('${row("aaa")}')`),
    text: await seen(`window.__editor(".cm-line")?.textContent === "// Changed on disk"`),
  };
  if (shots) await page.screenshot(join(shots, "03-new-folder-and-edited-file.png"));
  // A next page asked for while its folder keeps reloading still comes.
  await page.eval(`(document.querySelector(".ws-tree").scrollTop = 0, true)`);
  for (let i = 0; i < 620; i++) write(`more/f${String(i).padStart(3, "0")}.txt`, "x\n");
  await page.click(row("big"));
  await page.waitFor(`!!document.querySelector('${row("more")}')`);
  await page.click(row("more"));
  await page.waitFor(`${height} > 27 * 500`);
  const listed = (path) => `(window.__probe.listings.filter((p) => p.directory === ${JSON.stringify(path)}).length)`;
  const loadMore = `[...document.querySelectorAll(".ws-tree-row")].find((r) => /more…/i.test(r.textContent))`;
  await page.eval(`(document.querySelector(".ws-tree").scrollTop = 27 * 500, true)`);
  await page.waitFor(`!!${loadMore}`);
  const before = await page.eval(`(${listed("more")})`);
  await page.eval(`(window.__probe.hold = true)`);
  write("more/f000.txt", "changed\n");
  await page.waitFor(`${listed("more")} > ${before}`);
  await page.eval(`(${loadMore}.click(), window.__probe.release(), true)`);
  const more = await seen(`${height} > 27 * 630`);
  await page.eval(`(document.querySelector(".ws-tree").scrollTop = 0, true)`);
  const stream = await page.eval(`({ opens: window.__probe.opens, ends: window.__probe.ends, items: window.__probe.items })`);
  const beforeArchive = { ...viewer };

  // The thread moves to its worktree: the tab follows it, with the open file.
  await engine.rpc("Mutate", { op: "setChatCwd", chatId: "watched", cwd: worktree });
  const moved = { text: await seen(`window.__editor(".cm-line")?.textContent === "export const value0 = 0;"`) };
  await page.waitFor(`!!document.querySelector('${row("src")}')`);
  moved.leftBehind = await page.eval(`!!document.querySelector('${row("aaa")}')`);
  writeFileSync(join(worktree, "from-worktree.txt"), "new\n");
  moved.updates = await seen(`!!document.querySelector('${row("from-worktree.txt")}')`);
  if (shots) await page.screenshot(join(shots, "04-after-the-thread-moves-to-its-worktree.png"));
  await sleep(2500);
  Object.assign(beforeArchive, viewer);

  // Archiving this chat does change what its viewers may do, so they are told.
  await engine.rpc("Mutate", { op: "setChatArchived", chatId: "watched", archived: true });
  await sleep(3500);
  const afterArchive = { frames: viewer.frames - beforeArchive.frames, ends: viewer.ends - beforeArchive.ends };
  console.log(JSON.stringify({ still, shows, more, moved, webStream: stream, desktopStream: beforeArchive, archivedOwnChat: afterArchive }, null, 2));

  assert.deepEqual({ opens: stream.opens, ends: stream.ends }, { opens: 1, ends: 0 }, "the web stream stays open");
  assert.equal(beforeArchive.ends, 0, "the engine never ends another viewer's stream");
  assert(stream.items > 5 && beforeArchive.frames > 5, "changes arrive");
  assert.equal(still.treeTops, 1, "nothing pushes the tree down");
  assert.equal(still.treeHeights.length, 1, "no row is added or removed by a rewrite");
  assert.equal(still.rowLayouts, 1, "rows keep still");
  assert.equal(still.statusRows, 0, "no loading or error row");
  assert.equal(still.spinners, 0, "no loading indicator over the open file");
  assert.deepEqual(still.editorScroll, [400], "the open file keeps its place");
  assert.deepEqual(shows, { folder: true, text: true }, "real changes show");
  assert(more, "the next page loads after the reload");
  assert.deepEqual(moved, { text: true, leftBehind: false, updates: true }, "the tab follows the thread to its worktree");
  assert(afterArchive.frames >= 1, "viewers of the archived chat resync");
  assert.deepEqual(page.errors, []);
  console.log("files live updates: ok");
} finally {
  desktop?.close();
  await page?.close();
  await engine.close();
  if (!process.env.ZUSE_ASSETS) rmSync(assets, { recursive: true, force: true });
  rmSync(scratch, { recursive: true, force: true });
}
