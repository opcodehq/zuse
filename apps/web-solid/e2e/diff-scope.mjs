// The Diff tab opens on everything the branch adds, falls back to uncommitted changes without a base, and says something useful when empty.
// Run: ZUSE_CHROME=/path/to/chromium bun e2e/diff-scope.mjs   Pictures go to ZUSE_DIFF_SCOPE_OUT.
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createServer } from "vite";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const out = process.env.ZUSE_DIFF_SCOPE_OUT ?? mkdtempSync(join(tmpdir(), "zuse-diff-scope-"));
mkdirSync(out, { recursive: true });
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, server: { host: "127.0.0.1", port: 0 } });
await server.listen();
let page;
const expect = async (what, script) => { if (!(await page.eval(script))) throw new Error(what); };
const picture = async (name) => {
  const box = await page.eval(`(() => { const r = document.querySelector(".ws-diff-bar").closest(".ws-surface").getBoundingClientRect(); return { x: r.x, y: r.y, width: r.width, height: r.height, scale: 2 }; })()`);
  const shot = await page.call("Page.captureScreenshot", { format: "png", clip: box });
  writeFileSync(`${out}/${name}.png`, Buffer.from(shot.result.data, "base64"));
};
const says = (text) => page.waitFor(`document.querySelector(".ws-diff-bar")?.closest(".ws-surface").textContent.includes(${JSON.stringify(text)})`);

/** The Diff tab of a branch whose `diffs` hold one patch per scope; `branches` null means Git can't list them. */
const open = async ({ branches, diffs, theme = "dark", files = [] }) => {
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/fixture.html`, { width: 1280, height: 820 });
  await page.waitFor("!!window.parity");
  await page.eval(`(async () => {
    const { rpc } = await import('/src/core/connection.ts');
    const { setState } = await import('/src/core/store.ts');
    const { setWorkspace } = await import('/src/features/workspace/store.ts');
    const { setView } = await import('/src/core/view.ts');
    const { flush } = await import('/node_modules/.vite/deps/solid-js.js');
    window.asked = [];
    const call = rpc.call;
    rpc.call = (method, params, options) => {
      const branches = ${JSON.stringify(branches)};
      if (method === 'ListBranches') return branches ? Promise.resolve(branches) : Promise.reject(new Error('not a repository'));
      if (method !== 'GetCheckoutDiff') return call(method, params, options);
      asked.push({ mode: params.mode, baseRef: params.baseRef });
      const patch = ${JSON.stringify(diffs)}[params.mode] ?? '';
      const count = (sign) => patch.split('\\n').filter(line => line[0] === sign && line[1] !== sign).length;
      return Promise.resolve({ checkoutId: 'fixture', deviceId: 'remote', cwd: '/workspace/fieldnotes', patch, files: [], additions: count('+'), deletions: count('-'), truncated: false, checksum: params.mode, updatedAt: new Date().toISOString() });
    };
    setView(d => { d.preferences.rightPanelWidth = 560; });
    parity.workspace(); parity.panel('changes'); parity.theme(${JSON.stringify(theme)});
    await new Promise(done => setTimeout(done, 200));
    setState(d => { d.connection = { kind: 'connected' }; d.devices.remote = { ...d.devices.remote, id: 'remote', capabilities: ['git-text-v1'] }; });
    setWorkspace(d => { d.git.parent = { ...d.git.parent, error: null, refreshing: false, snapshot: { chatId: 'parent', checkoutId: 'fixture', cwd: '/workspace/fieldnotes', branch: 'offline-drafts', headSha: 'abc1234', upstream: 'origin/offline-drafts', ahead: 2, behind: 0, complete: true, revision: '1', files: ${JSON.stringify(files)} } }; });
    flush();
  })()`);
};
const section = (path, lines) => `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n@@ -1,2 +1,${lines.length} @@\n${lines.join("\n")}\n`;
const committed = section("src/drafts/store.ts", [" export class Drafts {", "+  // Saved before anything is sent.", "+  save(draft: Draft) { this.disk.write(draft.id, draft); }", " }"])
  + section("src/drafts/sync.ts", ["-export const sync = send;", "+export const sync = (draft: Draft) => online() ? send(draft) : later(draft);"])
  + section("README.md", [" # Fieldnotes", "+Drafts work without a connection."]);

try {
  await open({ branches: ["main", "offline-drafts"], diffs: { branch: committed } });
  await says("store.ts");
  await expect("asks for the branch's changes first", "asked.length > 0 && asked.every(a => a.mode === 'branch' && a.baseRef)");
  await expect("names what it compares with", "document.querySelector('.ws-diff-bar').textContent.includes('main')");
  await picture("branch");
  await page.close();

  const file = (path, index, worktree) => ({ path, oldPath: null, index, worktree });
  await open({ branches: ["main", "offline-drafts"], diffs: { branch: committed }, theme: "light", files: [file("src/drafts/store.ts", "modified", "unchanged"), file("README.md", "unchanged", "modified")] });
  await says("Commit 1 file");
  await picture("branch-with-work");
  await page.close();

  await open({ branches: ["main", "offline-drafts"], diffs: {} });
  await says("Nothing new");
  await expect("no counters for nothing", "!document.querySelector('.ws-diff-badge, .ws-diff-progress')");
  await picture("empty");
  await page.close();

  await open({ branches: null, diffs: {} });
  await says("Everything is committed");
  await expect("falls back to uncommitted changes", "asked.at(-1).mode === 'workingTree'");
  if (page.errors.length) throw new Error(page.errors.join("\n"));
  console.log(JSON.stringify({ out }));
} catch (error) {
  await page?.screenshot(`${out}/failed.png`).catch(() => {});
  throw error;
} finally {
  await page?.close();
  await server.close();
}
