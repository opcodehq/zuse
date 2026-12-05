// Full production app + real Rust engine + filesystem reads. No RPC or agent mocks.
// ZUSE_SERVER=/path/to/zuse-cli ZUSE_ASSETS=/path/to/web-build ZUSE_CHROME=/path/to/chrome node e2e/file-download-live.mjs
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, existsSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, basename } from "node:path";
import { openBrowser, repo } from "./harness.mjs";
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const scratch = mkdtempSync(join(tmpdir(), "zuse-real-files-"));
const output = process.env.ZUSE_CAPTURE_DIR ?? join(scratch, "screenshots");
const downloads = join(scratch, "downloads");
mkdirSync(output, { recursive: true });
mkdirSync(downloads);
const pdf = process.env.ZUSE_LIVE_PDF ?? "crates/ui/testdata/pdf-preview.pdf";
const note = process.env.ZUSE_LIVE_NOTE ?? "README.md";
assert.ok(process.env.ZUSE_SERVER && process.env.ZUSE_ASSETS, "Supply the built Rust server and web assets");
const env = { ...process.env, RUST_LOG: "error" };
for (const key of ["ZUSE_BROWSER_TOKEN", "ZUSE_PUBLIC_ORIGIN", "ZUSE_TLS_CERT", "ZUSE_TLS_KEY", "ZUSE_IPC_PORT"]) delete env[key];
const server = spawn(process.env.ZUSE_SERVER, ["serve", "--listen", "127.0.0.1:0", "--ipc-port", "0", "--data-dir", join(scratch, "profile"), "--assets", process.env.ZUSE_ASSETS, "--language", "en"], { env, stdio: ["ignore", "pipe", "pipe"] });
let log = "";
server.stdout.on("data", data => { log += data; });
server.stderr.on("data", data => { log += data; });
let page;
async function call(method, params) {
  const port = Number(log.match(/Agent tools listen on 127\.0\.0\.1:(\d+)/)?.[1]);
  const socket = new WebSocket(`ws://127.0.0.1:${port}`);
  await new Promise((resolve, reject) => { socket.onopen = resolve; socket.onerror = reject; });
  try {
    return await new Promise((resolve, reject) => {
      const timeout = setTimeout(() => reject(new Error(`${method} timed out`)), 15000);
      socket.onmessage = event => {
        const frame = JSON.parse(event.data);
        if (frame.id !== 1) return;
        clearTimeout(timeout);
        frame.err ? reject(new Error(frame.err)) : resolve(frame.ok);
      };
      socket.send(JSON.stringify({ id: 1, method, params }));
    });
  } finally { socket.close(); }
}
try {
  for (let i = 0; i < 300 && !/Open (http\S+)/.test(log); i++) {
    if (server.exitCode !== null) throw new Error(`Server failed: ${log}`);
    await sleep(100);
  }
  const url = log.match(/Open (http\S+)/)?.[1];
  assert.ok(url, "Engine did not publish its browser access link");
  page = await openBrowser(url, { width: 1800, height: 1100 });
  await page.waitFor('window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced', 30000);
  await page.eval(`localStorage.setItem('zuse.web.preferences.v1', JSON.stringify({theme:'dark', rightPanelWidth:1100})); location.reload()`);
  await page.waitFor('window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced', 30000);
  const deviceId = await page.eval("window.__zuse.state.localDeviceId");
  await call("Mutate", { op: "createSpace", spaceId: "live-project", deviceId, path: repo, name: "Zuse workspace", gitDetected: true });
  await call("Mutate", { op: "createChat", chatId: "live-files", spaceId: "live-project", config: { harness: "zuse", model: null, reasoning: null, sandbox: "workspace-write" } });
  await call("Mutate", { op: "renameChat", chatId: "live-files", title: "PDF preview and downloads" });
  await page.waitFor('!!document.querySelector(\'[data-chat-id="live-files"] .sb-row-open\')');
  await page.click('[data-chat-id="live-files"] .sb-row-open');
  await page.waitFor('window.__zuse.view.selectedChatId === "live-files"');
  await page.key("e", "KeyE", 69, 2);
  await page.waitFor("!!document.querySelector('.ws-files')");
  await page.click('button[aria-label="Expand panel"]');
  async function openFile(path) {
    await page.click('button[aria-label="Search files"]');
    await page.waitFor("!!document.querySelector('.ws-files-search input')");
    await page.click(".ws-files-search input");
    await page.key("a", "KeyA", 65, 2);
    await page.type(basename(path));
    const selector = `[role="option"].ws-tree-row`;
    await page.waitFor(`Array.from(document.querySelectorAll(${JSON.stringify(selector)})).some(el => el.textContent.includes(${JSON.stringify(basename(path))}))`);
    await page.eval(`Array.from(document.querySelectorAll(${JSON.stringify(selector)})).find(el => el.textContent.includes(${JSON.stringify(basename(path))})).click()`);
    await page.waitFor(`document.querySelector('.ws-editor-name')?.getAttribute('title') === ${JSON.stringify(path)}`);
  }
  await openFile(pdf);
  await page.waitFor("document.querySelector('.ws-pdf-page canvas')?.width > 0 && !!document.querySelector('button[aria-label=\"Download file\"]')", 30000);
  await page.waitFor("!document.querySelector('.ws-pdf-toolbar button:last-child')?.disabled", 30000);
  const download = 'button[aria-label="Download file"]';
  assert.equal(await page.eval(`document.querySelector(${JSON.stringify(download)}).textContent.trim()`), "", "download should be icon-only");
  await page.call("Browser.setDownloadBehavior", { behavior: "allow", downloadPath: downloads, eventsEnabled: true });
  await page.screenshot(join(output, "pdf-preview.png"));
  await page.click(download);
  const saved = join(downloads, basename(pdf));
  for (let i = 0; i < 150 && !existsSync(saved); i++) await sleep(100);
  assert.deepEqual(readFileSync(saved), readFileSync(join(repo, pdf)), "actual downloaded bytes must match the host file");
  await page.click('.ws-pdf-toolbar button:last-child');
  await page.waitFor("document.querySelector('.ws-pdf-page canvas')?.getAttribute('aria-label')?.startsWith('PDF page 2 ') && !document.querySelector('.ws-pdf-toolbar button:first-child')?.disabled");
  await page.click('button[aria-label="Search files"]');
  await openFile(note);
  await page.waitFor("!!document.querySelector('.cm-content')?.textContent", 30000);
  await page.screenshot(join(output, "cloud-file-download.png"));
  await page.click(download);
  const savedNote = join(downloads, basename(note));
  for (let i = 0; i < 150 && !existsSync(savedNote); i++) await sleep(100);
  assert.deepEqual(readFileSync(savedNote), readFileSync(join(repo, note)));
  const failures = page.errors.filter(error => /REACTIVITY_HALTED|Unhandled error|PRIMITIVE_IN_EFFECT/.test(error));
  assert.deepEqual(failures, []);
  console.log("Real app passed: real Rust engine, real workspace files, PDF page navigation, icon-only download and byte-exact browser saves. No mocked host responses or agent runs.");
  console.log(`Screenshots: ${output}`);
} finally {
  await page?.close();
  server.kill("SIGTERM");
  for (let i = 0; i < 50 && server.exitCode === null; i++) await sleep(100);
  if (server.exitCode === null) server.kill("SIGKILL");
  rmSync(scratch, { recursive: true, force: true });
}
