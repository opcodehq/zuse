// Written commit messages and pull request text in the Git panel: fill, keep on failure, undo and stop. No model is asked.
// Run: ZUSE_CHROME=/path/to/chromium bun e2e/git-writing.mjs   Pictures go to ZUSE_GIT_WRITING_OUT.
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createServer } from "vite";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const out = process.env.ZUSE_GIT_WRITING_OUT ?? mkdtempSync(join(tmpdir(), "zuse-git-writing-"));
mkdirSync(out, { recursive: true });
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, server: { host: "127.0.0.1", port: 0 } });
await server.listen();
let page;
const expect = async (what, script) => { if (!(await page.eval(script))) throw new Error(what); };
const picture = async (name, selector = ".ws-git") => {
  const box = await page.eval(`(() => { const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect(); return { x: r.x, y: r.y, width: r.width, height: Math.min(r.height, 460), scale: 2 }; })()`);
  const shot = await page.call("Page.captureScreenshot", { format: "png", clip: box });
  writeFileSync(`${out}/${name}.png`, Buffer.from(shot.result.data, "base64"));
};
const MESSAGE = '[aria-label="Commit message"]';
const typed = (text) => page.eval(`(() => { const f = document.querySelector('${MESSAGE}'); f.value = ${JSON.stringify(text)}; f.dispatchEvent(new InputEvent('input', { bubbles: true })); })()`);
const press = (label) => page.eval(`[...document.querySelectorAll('.ws-git button')].find(b => b.getAttribute('aria-label') === ${JSON.stringify(label)} || b.textContent.trim() === ${JSON.stringify(label)}).click()`);
const WRITE = "Write a message from the staged changes";
const WRITING = "[...document.querySelectorAll('.ws-write')].some(b => b.textContent.trim() === 'Stop')";
const answer = (text) => page.eval(`gitText.resolve(${JSON.stringify(text)})`);

try {
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/fixture.html`, { width: 1280, height: 820 });
  await page.waitFor("!!window.parity");
  await page.eval(`(async () => {
    const { rpc } = await import('/src/core/connection.ts');
    const { setState } = await import('/src/core/store.ts');
    const { setWorkspace } = await import('/src/features/workspace/store.ts');
    const { setView } = await import('/src/core/view.ts');
    const { flush } = await import('/node_modules/.vite/deps/solid-js.js');
    window.gitText = { asked: [], others: [], stopped: 0 };
    const call = rpc.call;
    rpc.call = (method, params, options) => {
      if (method === 'SetTitleSettings') return Promise.resolve(gitText.saved = params);
      if (method !== 'WriteGitText') { if (method === 'GitWorkspaceAction') gitText.others.push(params); return call(method, params, options); }
      gitText.asked.push(params);
      return new Promise((resolve, reject) => {
        Object.assign(gitText, { resolve, reject });
        options.signal.addEventListener('abort', () => { gitText.stopped++; reject(new Error('Stopped.')); });
      });
    };
    const file = (path, index, worktree) => ({ path, oldPath: null, index, worktree });
    parity.workspace(); parity.panel('git'); parity.theme('dark');
    // Let the fixture's own Git feed answer first.
    await new Promise(done => setTimeout(done, 200));
    window.showGit = (staged = true) => {
      setView(d => { d.preferences.rightPanelWidth = 420; });
      setState(d => { d.connection = { kind: 'connected' }; d.devices.remote = { ...d.devices.remote, id: 'remote', capabilities: ['git-text-v1'] }; });
      setWorkspace(d => { d.git.parent = { ...d.git.parent, error: null, refreshing: false, snapshot: { chatId: 'parent', checkoutId: 'fixture', cwd: '/workspace/fieldnotes', branch: 'offline-drafts', headSha: 'abc1234', upstream: 'origin/offline-drafts', ahead: 2, behind: 0, complete: true, revision: '1', files: [
        file('src/drafts/store.ts', staged ? 'modified' : 'unchanged', staged ? 'unchanged' : 'modified'),
        file('src/drafts/sync.ts', staged ? 'added' : 'untracked', staged ? 'unchanged' : 'untracked'),
        file('README.md', 'unchanged', 'modified') ] } }; });
      flush();
    };
    showGit(false);
  })()`);
  await page.waitFor(`!!document.querySelector('${MESSAGE}')`);

  await expect("nothing staged, nothing to write", "document.querySelector('[aria-label=\"Stage changes to write a message\"]').disabled");
  await picture("commit-empty");
  await page.eval("showGit()");
  await picture("commit-ready");

  await press(WRITE);
  await page.waitFor("!!document.querySelector('.ws-prose-lines')");
  await picture("commit-waiting");
  await press("Stop");
  await expect("the lines go with the request", "!document.querySelector('.ws-prose-lines')");
  await page.eval("gitText.asked.length = gitText.stopped = 0");

  await typed("wip drafts");
  await press(WRITE);
  await page.waitFor(WRITING);
  await expect("typed text is never covered", "!document.querySelector('.ws-prose-lines')");
  await expect("asks about the staged changes", "gitText.asked[0].text.kind === 'commitMessage' && gitText.asked[0].targetDeviceId === 'remote'");
  await expect("typed text stays while writing", `document.querySelector('${MESSAGE}').value === 'wip drafts'`);
  await picture("commit-writing");
  await answer({ title: "Keep drafts when the connection drops", body: "Drafts were only saved after a successful sync, so closing the app offline lost them. Save first, then sync." });
  await page.waitFor(`document.querySelector('${MESSAGE}').value.startsWith('Keep drafts')`);
  await picture("commit-written");
  await press("Undo");
  await page.waitFor(`document.querySelector('${MESSAGE}').value === 'wip drafts'`);

  await press(WRITE);
  await page.eval("gitText.reject(new Error('The model took too long. Try again.'))");
  await page.waitFor("!!document.querySelector('.ws-git [role=alert]')");
  await expect("a failure keeps typed text", `document.querySelector('${MESSAGE}').value === 'wip drafts'`);
  await picture("commit-error");

  await press(WRITE);
  await page.waitFor(WRITING);
  await press("Stop");
  await expect("stopping ends the request", "gitText.stopped === 1 && !document.querySelector('.ws-git [role=alert]') && !" + WRITING);

  const menu = '[aria-label="More Git actions"]';
  await page.press(menu);
  await page.waitFor("[...document.querySelectorAll('[role=menuitem]')].some(i => i.textContent.includes('Create pull request'))");
  const onCreate = "document.activeElement?.matches('[role=menuitem]') && document.activeElement.textContent.includes('Create pull request')";
  for (let step = 0; step < 8 && !(await page.eval(onCreate)); step++) await page.key("ArrowDown", "ArrowDown", 40);
  await page.waitFor(onCreate);
  await page.eval("showGit()");
  await expect("a Git refresh keeps the menu's highlight", onCreate);
  await page.key("Enter");
  await page.waitFor("!!document.querySelector('[aria-label=\"Pull request title\"]')");
  await expect("Create waits for a title", "document.querySelector('form[aria-label=\"Create pull request\"] [type=submit]').disabled");
  const base = (name) => page.eval(`(() => { const f = document.querySelector('[aria-label="Base branch"]'); f.value = ${JSON.stringify(name)}; f.dispatchEvent(new InputEvent('input', { bubbles: true })); })()`);
  await press("Write the title and description");
  await page.waitFor(WRITING);
  await base("release");
  await page.waitFor("gitText.stopped === 2 && !" + WRITING);
  await base("");
  await press("Write the title and description");
  await answer({ title: "Keep drafts offline", body: "Drafts are saved before they sync, so closing the app without a connection no longer loses them.\n\n- Saves every draft to disk first\n- Syncs when the connection returns" });
  await page.waitFor("document.querySelector('[aria-label=\"Pull request title\"]').value === 'Keep drafts offline'");
  await expect("a written title can be created", "!document.querySelector('form[aria-label=\"Create pull request\"] [type=submit]').disabled");
  await expect("the description is filled too", "document.querySelector('[aria-label=\"Pull request description\"]').value.includes('Syncs when')");
  await picture("pull-request-dark");
  await page.eval("parity.theme('light')");
  await picture("pull-request-light");
  await expect("writing never commits, pushes or opens anything", "gitText.others.length === 0");

  await press("Cancel");
  await page.waitFor(`!!document.querySelector('${MESSAGE}')`);
  await typed("Keep drafts");
  await page.eval(`document.querySelector('${MESSAGE}').focus()`);
  await page.key("Enter", "Enter", 13, 2);
  await page.waitFor("gitText.others.length === 1");
  await expect("Ctrl+Enter commits the message", "gitText.others[0].operation.action === 'commit' && gitText.others[0].operation.message === 'Keep drafts'");

  const FIELD = ".st-instructions textarea";
  await page.eval("parity.page({ kind: 'settings', section: 'general' })");
  await page.waitFor(`!!document.querySelector("${FIELD}")`);
  await page.eval(`(() => { const f = document.querySelector("${FIELD}"); f.closest(".st-card").scrollIntoView({ block: "center" }); f.value = "Use Conventional Commits.\\nKeep descriptions short."; f.dispatchEvent(new InputEvent("input", { bubbles: true })); f.dispatchEvent(new Event("change", { bubbles: true })); })()`);
  await expect("instructions are saved beside the chosen model", "gitText.saved.gitInstructions.startsWith('Use Conv') && gitText.saved.harness === 'codex'");
  await picture("settings-light", ".st-card:has(.st-instructions)");
  await page.eval("parity.theme('dark')");
  await picture("settings-dark", ".st-card:has(.st-instructions)");
  if (page.errors.length) throw new Error(page.errors.join("\n"));
  console.log(JSON.stringify({ out }));
} catch (error) {
  await page?.screenshot(`${out}/failed.png`).catch(() => {});
  throw error;
} finally {
  await page?.close();
  await server.close();
}
