// Real DOM and keyboard coverage with a disposable, in-memory RPC fixture.
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import { openBrowser } from "./harness.mjs";
const port = 31000 + Math.floor(Math.random() * 1000);
const url = process.env.ZUSE_FIXTURE_URL ?? `http://127.0.0.1:${port}/e2e/sidebar-undo-fixture/index.html`;
const server = process.env.ZUSE_FIXTURE_URL ? null : spawn(process.execPath, ["node_modules/vite/bin/vite.js", "--host", "127.0.0.1", "--port", String(port), "--strictPort"], { cwd: fileURLToPath(new URL("..", import.meta.url)), stdio: "ignore" });
let page;
const assert = (value, message) => { if (!value) throw new Error(message); };
try {
  if (server) {
    let ready = false;
    for (let attempt = 0; attempt < 100; attempt++) {
      try { ready = (await fetch(url)).ok; } catch { /* Vite is starting. */ }
      if (ready) break;
      if (server.exitCode !== null) throw new Error("Fixture server exited before startup");
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    if (!ready) throw new Error("Fixture server did not start");
  }
  page = await openBrowser(url, { width: 1100, height: 800 });
  await page.waitFor("!!window.fixture");
  await page.click("#archive");
  await page.waitFor("window.fixture.archived()");
  await page.eval('document.querySelector("#editor").focus()');
  await page.key("z", "KeyZ", 90, 2);
  await page.waitFor("!window.fixture.archived()");
  assert(await page.eval('document.querySelector("#editor").value === "Keep this draft"'), "Sidebar Undo must preserve the composer text");
  console.log("Archive Undo works from the focused draft");
  await page.click("#archive");
  await page.waitFor("window.fixture.archived()");
  await page.click(".toast-action");
  await page.waitFor("!window.fixture.archived()");
  console.log("Undo toast restores a regular archive");
  await page.waitFor("window.fixture.attentionReady()");
  for (const mode of ["snoozed", "settled"]) {
    await page.eval(`window.fixture.attention(${JSON.stringify(mode)})`);
    await page.waitFor(`window.fixture.attentionState() === ${JSON.stringify(mode)}`);
    await page.eval('document.querySelector("#editor").focus()');
    await page.key("z", "KeyZ", 90, 2);
    try { await page.waitFor('window.fixture.attentionState() === "active"'); } catch (error) { console.log(await page.eval("JSON.stringify(window.fixture.debug())")); console.log(page.errors); throw error; }
  }
  console.log("Snooze and settle Undo restore regular chats through conditional requests");
  await page.click("#archive");
  await page.waitFor("window.fixture.archived()");
  await new Promise(resolve => setTimeout(resolve, 5200));
  await page.eval('document.querySelector("#editor").focus()');
  await page.key("z", "KeyZ", 90, 2);
  assert(await page.eval("window.fixture.archived()"), "An expired Undo must not restore the archive");
  assert(await page.eval('!document.querySelector(".toast-action")'), "Undo expires after five seconds");
  console.log("Undo expires without swallowing normal text history");
  await page.eval("window.fixture.multi()");
  await page.waitFor('document.querySelectorAll(".mc-thread[data-chat]").length === 2');
  assert((await page.eval('[...document.querySelectorAll(".mc-thread-title")].map(e => e.textContent)')).join(",") === "Newer remote,Earlier local", "Cross-computer recency order");
  assert(await page.eval('!document.querySelector(".mc-project-heading,.mc-computer-heading")'), "Activity must not contain project/computer accordions");
  assert(await page.eval('!document.querySelector(".mc-computers,.mc-computer-row,.mc-computer-select")'), "Activity must not show a separate computer switcher");
  assert(await page.eval('!!document.querySelector(".mc-settings")'), "Settings remains reachable");
  await page.screenshot("/tmp/activity-browser-unified.png");
  console.log("One Activity list preserves both computers' colliding chat ids");
  await page.click('.mc-activity-row .mc-row-actions button[aria-label="Archive thread"]');
  await page.waitFor('document.querySelectorAll(".mc-thread[data-chat]").length === 1');
  await page.waitFor('!!document.querySelector(".toast-action")');
  await page.eval('document.activeElement?.blur()');
  await page.key("z", "KeyZ", 90, 2);
  await page.waitFor('document.querySelectorAll(".mc-thread[data-chat]").length === 2');
  assert((await page.eval('[...document.querySelectorAll(".mc-thread-title")].map(e => e.textContent)')).join(",") === "Newer remote,Earlier local", "Undo must restore the remote owner without touching the local id");
  console.log("Cross-computer archive and keyboard Undo route to the owning runtime");
  const errors = page.errors.filter(error => !error.includes("relay"));
  assert(errors.length === 0, errors.join("\n"));
} finally { await page?.close(); server?.kill(); }
