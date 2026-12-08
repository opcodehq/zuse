// The sidebar scrolls from the nav to the project list as one region; the title and footer stay fixed.
// A tall Zappers section must grow inside that region (no height cap, no nested scroll), at desktop and
// narrow widths, and typing in Search must keep the search box and the first result in view.
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const gitEnv = { ...process.env, GIT_AUTHOR_NAME: "Fixture", GIT_AUTHOR_EMAIL: "fixture@example.invalid", GIT_COMMITTER_NAME: "Fixture", GIT_COMMITTER_EMAIL: "fixture@example.invalid" };
const project = mkdtempSync(join(tmpdir(), "zuse-sb-region-"));
execFileSync("git", ["init", "-q", "-b", "main"], { cwd: project });
writeFileSync(join(project, "README.md"), "# region\n");
execFileSync("git", ["add", "."], { cwd: project });
execFileSync("git", ["commit", "-qm", "Initial commit"], { cwd: project, env: gitEnv });

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const pages = [];

try {
  const first = await openBrowser(engine.url, { width: 1280, height: 600 });
  pages.push(first);
  await first.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  const deviceId = await first.eval(`window.__zuse.state.localDeviceId`);
  const config = { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" };
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "region-space", deviceId, path: project, name: "region", gitDetected: true });
  for (let i = 0; i < 60; i++) {
    const chatId = `region-${String(i).padStart(3, "0")}`;
    await engine.rpc("Mutate", { op: "createChat", chatId, spaceId: "region-space", branch: "main", config });
    await engine.rpc("Mutate", { op: "renameChat", chatId, title: `Thread ${i}` });
  }
  await first.close();
  pages.pop();

  // 1280: desktop sidebar. 700: below the 800px breakpoint, where the sidebar is a drawer and `.zp-sidebar` had a 40vh cap.
  for (const width of [1280, 700]) {
    const page = await openBrowser(engine.url, { width, height: 600 });
    pages.push(page);
    const top = (selector) => page.eval(`Math.round(document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect().top)`);
    const inView = (selector) => page.eval(`(() => { const s = document.querySelector(".sb-slab").getBoundingClientRect(), r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect(); return r.top >= s.top && r.bottom <= s.bottom })()`);
    const settle = async () => { await page.eval(`new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))`); await sleep(300); };

    await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced`);
    if (width < 800) await page.waitFor(`!!document.querySelector('[aria-label="Show sidebar"]')`).then(() => page.click('[aria-label="Show sidebar"]'));
    await page.waitFor(`document.querySelectorAll(".sb-row").length > 3`);
    const label = `at ${width}px`;

    // The title and footer are outside the scroll region; everything else is inside it.
    assert.equal(await page.eval(`!!document.querySelector(".sb-slab")?.contains(document.querySelector(".sb-nav"))`), true, `${label}: the nav is in the scroll region`);
    assert.equal(await page.eval(`!!document.querySelector(".sb-slab")?.contains(document.querySelector(".sb-list"))`), true, `${label}: the list is in the scroll region`);
    assert.equal(await page.eval(`document.querySelector(".sb-slab")?.contains(document.querySelector(".sb-title")) || document.querySelector(".sb-slab")?.contains(document.querySelector(".sb-footer, .sb-foot"))`), false, `${label}: the title and footer stay outside`);

    // Scrolling moves the nav and keeps the title still.
    const titleBefore = await top(".sb-title");
    const navBefore = await top(".sb-nav");
    await page.eval(`document.querySelector(".sb-slab").scrollTop = 150; true`);
    await settle();
    assert.equal(await top(".sb-title"), titleBefore, `${label}: the title does not move`);
    assert.equal(await top(".sb-nav"), navBefore - 150, `${label}: the nav scrolls with the list`);
    await page.eval(`document.querySelector(".sb-slab").scrollTop = 1e6; true`);
    await settle();
    // The list is newest first, so the oldest chat is the final row. Name it, so a list that drops its trailing chats fails.
    assert.equal(await page.eval(`(() => { const s = document.querySelector(".sb-slab").getBoundingClientRect(), row = document.querySelector('[data-chat-id="region-000"]'); if (!row) return false; const r = row.getBoundingClientRect(); return r.top >= s.top && r.bottom <= s.bottom })()`), true, `${label}: the final chat is reachable`);
    await page.eval(`document.querySelector(".sb-slab").scrollTop = 0; true`);
    await settle();

    // A Zappers section taller than the region: same class as the real section, so the same CSS applies.
    await page.eval(`(() => { const section = document.createElement("section"); section.className = "zp-sidebar"; section.id = "tall-zappers"; section.innerHTML = Array.from({ length: 30 }, (_, i) => '<div style="height:28px">zapper ' + i + '</div>').join(""); document.querySelector(".sb-nav").after(section); return true })()`);
    await settle();
    const geometry = await page.eval(`(() => { const z = document.querySelector("#tall-zappers"), style = getComputedStyle(z); return { maxHeight: style.maxHeight, overflowY: style.overflowY, height: z.offsetHeight, content: z.scrollHeight, headingBelow: document.querySelector(".sb-heading").getBoundingClientRect().top >= z.getBoundingClientRect().bottom - 1, head: document.querySelector(".sb-slab-head").offsetHeight, slab: document.querySelector(".sb-slab").clientHeight } })()`);
    assert.equal(geometry.maxHeight, "none", `${label}: the Zappers section has no height cap`);
    assert.equal(geometry.overflowY, "visible", `${label}: the Zappers section has no own scroll`);
    assert.equal(geometry.height, geometry.content, `${label}: the Zappers section shows all its rows`);
    assert.equal(geometry.headingBelow, true, `${label}: the heading starts below the Zappers section`);
    assert.ok(geometry.head > geometry.slab, `${label}: the header is taller than the region, so the query reset is exercised`);
    assert.equal(await page.eval(`(() => { const f = document.querySelector(".sb-slab").firstElementChild.getBoundingClientRect(), l = document.querySelector(".sb-list").getBoundingClientRect(); return Math.round(l.top - f.bottom) })()`), 0, `${label}: the list starts where the header ends`);

    // Typing in Search keeps the search box and the first result in view, even with the tall header.
    await page.click('[aria-label="Search threads"]');
    await page.waitFor(`!!document.querySelector(".sb-search input")`);
    await page.eval(`document.querySelector(".sb-slab").scrollTop = document.querySelector(".sb-search").offsetTop; true`);
    await settle();
    await page.eval(`document.querySelector(".sb-search input").focus(); true`);
    await page.type("Thread 1");
    await page.waitFor(`document.querySelector(".sb-search input").value === "Thread 1" && !!document.querySelector(".sb-row")`);
    await settle();
    assert.equal(await inView(".sb-search"), true, `${label}: the search box stays in view while typing`);
    assert.equal(await inView(".sb-row"), true, `${label}: the first result is in view`);

    const errors = page.errors.filter((e) => !/github\.com/.test(e));
    assert.deepEqual(errors, [], `${label}: page errors`);
    await page.close();
    pages.pop();
  }
  console.log("sidebar region ok");
} finally {
  for (const page of pages) await page.close();
  await engine.close();
  rmSync(project, { recursive: true, force: true });
  if (!process.env.ZUSE_ASSETS) rmSync(assets, { recursive: true, force: true });
}
