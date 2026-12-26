// The sidebar scrolls from the nav to the project list as one region; the title and footer stay fixed.
// A tall Interns section must grow inside that region (no height cap, no nested scroll), at desktop and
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
    const page = await openBrowser(engine.url, { width, height: 900 });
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

    // Keep the same scroll element and position through two close/open cycles.
    await page.eval(`document.querySelector(".sb-slab").scrollTop = 600; true`);
    await settle();
    await page.eval(`(() => {
      const slab = document.querySelector('.sb-slab').getBoundingClientRect();
      const middle = (slab.top + slab.bottom) / 2;
      const rows = [...document.querySelectorAll('.sb-row-open')];
      rows.sort((a, b) => Math.abs(a.getBoundingClientRect().top - middle) - Math.abs(b.getBoundingClientRect().top - middle));
      rows[0].click();
      return true;
    })()`);
    if (width < 800) await page.click('[aria-label="Show sidebar"]');
    await settle();
    await page.eval(`window.savedSlab = document.querySelector(".sb-slab"); window.savedTop = window.savedSlab.scrollTop; true`);
    for (let cycle = 0; cycle < 2; cycle++) {
      await page.click('[aria-label="Hide projects panel"]');
      await settle();
      assert.equal(await page.eval(`document.querySelector(".sb-slab") === window.savedSlab`), true, `${label}: closing keeps the scroll element`);
      assert.equal(await page.eval(`document.querySelector('.app-sidebar').inert && getComputedStyle(document.querySelector('.app-sidebar')).visibility === 'hidden'`), true, `${label}: the closed sidebar is hidden and inert`);
      await page.eval(`document.querySelector('.sb-row-open').focus(); true`);
      assert.equal(await page.eval(`!!document.activeElement?.closest('.app-sidebar')`), false, `${label}: hidden rows cannot take focus`);
      await page.click('[aria-label="Show sidebar"]');
      await settle();
      assert.equal(await page.eval(`document.querySelector(".sb-slab") === window.savedSlab && window.savedSlab.scrollTop === window.savedTop`), true, `${label}: reopening keeps the scroll position`);
    }
    await page.eval(`document.querySelector(".sb-slab").scrollTop = 0; true`);
    await settle();

    // Reload with the sidebar open and closed. Center the selected chat each time.
    const selectedId = await page.eval(`window.__zuse.view.selectedChatId`);
    for (const closed of [false, true]) {
      if (closed) await page.click('[aria-label="Hide projects panel"]');
      await settle();
      await page.call("Page.reload", { ignoreCache: true });
      await sleep(300);
      await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced`);
      if (width < 800 || closed) await page.click('[aria-label="Show sidebar"]');
      await page.waitFor(`!!document.querySelector('[data-chat-id="${selectedId}"]')`);
      await settle();
      const distance = await page.eval(`(() => {
        const slab = document.querySelector('.sb-slab').getBoundingClientRect();
        const row = document.querySelector('[data-chat-id="${selectedId}"]').getBoundingClientRect();
        return Math.abs((row.top + row.bottom - slab.top - slab.bottom) / 2);
      })()`);
      assert.ok(distance < 16, `${label}: the restored chat is centered (${distance}px)`);
    }
    // Content above the list can arrive while the sidebar is closed.
    const script = await page.call("Page.addScriptToEvaluateOnNewDocument", { source: `
      const addHeader = () => {
        const head = document.querySelector('.sb-slab-head');
        if (!head) return setTimeout(addHeader, 20);
        const block = document.createElement('div');
        block.id = 'loaded-sidebar-header';
        block.style.height = '600px';
        head.prepend(block);
      };
      const waitForList = () => {
        if (!window.__zuse?.state.workspaceSynced || !document.querySelector('.sb-row')) return setTimeout(waitForList, 20);
        setTimeout(addHeader, 400);
      };
      waitForList();
    ` });
    for (const chatId of ['region-059', selectedId]) {
      await page.eval(`document.querySelector('.sb-slab').scrollTop = ${chatId === 'region-059' ? 0 : 600}; true`);
      await settle();
      await page.click(`[data-chat-id="${chatId}"] .sb-row-open`);
      if (width >= 800) await page.click('[aria-label="Hide projects panel"]');
      await settle();
      await page.call('Page.reload', { ignoreCache: true });
      await sleep(300);
      await page.waitFor(`window.__zuse?.state.workspaceSynced && !!document.querySelector('#loaded-sidebar-header')`);
      await settle();
      await page.click('[aria-label="Show sidebar"]');
      await settle();
      const distance = await page.eval(`(() => {
        const slab = document.querySelector('.sb-slab').getBoundingClientRect();
        const row = document.querySelector('[data-chat-id="${chatId}"]').getBoundingClientRect();
        return Math.abs((row.top + row.bottom - slab.top - slab.bottom) / 2);
      })()`);
      assert.ok(distance < 16, `${label}: ${chatId} is centered after header loading (${distance}px)`);
      await page.eval(`document.querySelector('#loaded-sidebar-header').remove(); true`);
      await settle();
    }
    await page.call('Page.removeScriptToEvaluateOnNewDocument', { identifier: script.result.identifier });

    await page.click('[aria-label="New chat"]');
    await settle();
    await page.call("Page.reload", { ignoreCache: true });
    await sleep(300);
    await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced`);
    if (width < 800) await page.click('[aria-label="Show sidebar"]');
    await page.waitFor(`document.querySelectorAll('.sb-row').length > 3`);
    await settle();
    assert.equal(await page.eval(`document.querySelector('.sb-slab').scrollTop`), 0, `${label}: an empty chat starts at the top`);

    // A Interns section taller than the region: same class as the real section, so the same CSS applies.
    await page.eval(`(() => { const section = document.createElement("section"); section.className = "zp-sidebar"; section.id = "tall-interns"; section.innerHTML = Array.from({ length: 30 }, (_, i) => '<div style="height:28px">intern ' + i + '</div>').join(""); document.querySelector(".sb-nav").after(section); return true })()`);
    await settle();
    const geometry = await page.eval(`(() => { const z = document.querySelector("#tall-interns"), style = getComputedStyle(z); return { maxHeight: style.maxHeight, overflowY: style.overflowY, height: z.offsetHeight, content: z.scrollHeight, headingBelow: document.querySelector(".sb-heading").getBoundingClientRect().top >= z.getBoundingClientRect().bottom - 1, head: document.querySelector(".sb-slab-head").offsetHeight, slab: document.querySelector(".sb-slab").clientHeight } })()`);
    assert.equal(geometry.maxHeight, "none", `${label}: the Interns section has no height cap`);
    assert.equal(geometry.overflowY, "visible", `${label}: the Interns section has no own scroll`);
    assert.equal(geometry.height, geometry.content, `${label}: the Interns section shows all its rows`);
    assert.equal(geometry.headingBelow, true, `${label}: the heading starts below the Interns section`);
    assert.ok(geometry.head > geometry.slab, `${label}: the header is taller than the region, so the query reset is exercised`);
    assert.equal(await page.eval(`(() => { const f = document.querySelector(".sb-slab").firstElementChild.getBoundingClientRect(), l = document.querySelector(".sb-list").getBoundingClientRect(); return Math.round(l.top - f.bottom) })()`), 0, `${label}: the list starts where the header ends`);

    // Typing in Search keeps the search box and the first result in view, even with the tall header.
    await page.eval(`document.querySelector('[aria-label="View options"]').scrollIntoView({ block: "center" }); true`);
    await settle();
    await page.press('[aria-label="View options"]');
    await page.waitFor(`!!document.querySelector(".menu")`);
    await page.eval(`(() => { const item = [...document.querySelectorAll(".menu-item")].find((el) => el.textContent.trim() === "Search threads"); item.focus(); return true; })()`);
    await page.key("Enter", "Enter", 13, 0);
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
