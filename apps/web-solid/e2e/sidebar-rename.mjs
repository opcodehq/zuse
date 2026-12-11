// Check menu rename, keyboard rename, save, and cancel at both sidebar widths.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";

const project = mkdtempSync(join(tmpdir(), "zuse-rename-"));
execFileSync("git", ["init", "-q", "-b", "main"], { cwd: project });
const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets });
let page;
const enter = async () => {
  await page.call("Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r", unmodifiedText: "\r" });
  await page.call("Input.dispatchKeyEvent", { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 });
};
const desktopMenuCases = async (row, view) => {
  const results = [];
  const open = async () => {
    const point = await page.eval(`(() => { const r = document.querySelector(${JSON.stringify(row)} + ' .sb-row-open').getBoundingClientRect(); return { x: r.left + 24, y: r.top + r.height / 2 } })()`);
    for (const type of ["mousePressed", "mouseReleased"]) {
      await page.call("Input.dispatchMouseEvent", { type, ...point, button: "right", clickCount: 1 });
    }
    await page.waitFor(`!!document.querySelector('.menu [role="menuitem"]') && document.activeElement?.matches('.menu')`);
  };
  for (const action of ["Enter", "Space", "mouse"]) {
    const original = await page.eval(`window.__zuse.state.chats[document.querySelector(${JSON.stringify(row)}).dataset.chatId].title`);
    await open();
    if (action === "mouse") {
      await page.eval(`new Promise(resolve => setTimeout(resolve, 200))`);
      await page.press('.menu [role="menuitem"]');
    } else {
      await page.key("ArrowDown", "ArrowDown", 40);
      await page.waitFor(`document.activeElement?.getAttribute('role') === 'menuitem' && document.activeElement.textContent.trim() === 'Rename'`);
      if (action === "Enter") await enter();
      else {
        await page.call("Input.dispatchKeyEvent", { type: "keyDown", key: " ", code: "Space", windowsVirtualKeyCode: 32, text: " ", unmodifiedText: " " });
        await page.call("Input.dispatchKeyEvent", { type: "keyUp", key: " ", code: "Space", windowsVirtualKeyCode: 32 });
      }
    }
    await page.eval(`new Promise(resolve => setTimeout(resolve, 100))`);
    results.push(await page.eval(`(() => { const field = document.querySelector('.sb-rename'); return { action: ${JSON.stringify(action)}, focused: !!field && document.activeElement === field, unchanged: !!field && field.value === ${JSON.stringify(original)}, selected: !!field && field.selectionStart === 0 && field.selectionEnd === field.value.length, menuClosed: !document.querySelector('.menu') }; })()`));
    await page.key("Escape", "Escape", 27);
    await page.waitFor(`!document.querySelector('.sb-rename') && !document.querySelector('.menu')`);
  }
  assert.deepEqual(results, ["Enter", "Space", "mouse"].map(action => ({ action, focused: true, unchanged: true, selected: true, menuClosed: true })), `${view}: menu activation keeps Rename open without consuming its activation key`);
  await open();
  await page.key("Escape", "Escape", 27);
  await page.waitFor(`!document.querySelector('.menu')`);
  assert.equal(await page.eval(`document.activeElement === document.querySelector(${JSON.stringify(row)} + ' .sb-row-open')`), true, `${view}: menu Escape restores row focus`);
};
const tap = async (selector, rightEdge = false) => {
  const point = await page.eval(`(() => { const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect(); return { x: ${rightEdge ? "r.right - 8" : "r.x + r.width / 2"}, y: r.y + r.height / 2 } })()`);
  await page.call("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [point] });
  await page.call("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
};
try {
  for (const width of [1280, 390]) {
    page = await openBrowser(engine.url, { width, height: 800 });
    if (width < 800) await page.call("Emulation.setTouchEmulationEnabled", { enabled: true });
    await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
    if (width === 1280) {
      const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
      await engine.rpc("Mutate", { op: "createSpace", spaceId: "rename-space", deviceId, path: project, name: "Rename test", gitDetected: true });
      await engine.rpc("Mutate", { op: "createChat", chatId: "rename-chat", spaceId: "rename-space", branch: "main", config: { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" } });
      await engine.rpc("Mutate", { op: "createChat", chatId: "other-chat", spaceId: "rename-space", branch: "main", config: { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" } });
      await engine.rpc("Mutate", { op: "renameChat", chatId: "rename-chat", title: "Rename this session" });
    } else {
      await page.click('[aria-label="Show sidebar"]');
    }
    const row = '[data-chat-id="rename-chat"]';
    await page.waitFor(`!!document.querySelector('${row} .sb-row-more')`);
    if (width >= 800) await desktopMenuCases(row, "Standard");
    if (width < 800) {
      await page.click(`${row} .sb-row-open`);
      await page.click('[aria-label="Show sidebar"]');
      await page.press(`${row} .sb-row-more`);
    } else {
      await page.eval(`document.querySelector('${row} .sb-row-open').focus()`);
      await page.key("F10", "F10", 121, 8);
    }
    await page.waitFor(`!!document.querySelector('.menu [role="menuitem"]')`);
    await page.eval(`new Promise(resolve => setTimeout(resolve, 200))`);
    if (width < 800) {
      const point = await page.eval(`(() => { const r = document.querySelector('.menu [role="menuitem"]').getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 } })()`);
      await page.call("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [point] });
      await page.call("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    } else await page.press('.menu [role="menuitem"]');
    await page.waitFor(`document.activeElement?.matches('.sb-rename') && !document.querySelector('.menu')`);
    // Wait past menu teardown to detect an immediate blur that ends editing.
    await page.eval(`new Promise(resolve => setTimeout(resolve, 100))`);
    assert.equal(await page.eval(`document.activeElement?.matches('.sb-rename')`), true, `${width}: rename keeps focus`);
    if (width < 800) {
      const idle = await page.eval(`new Promise(resolve => {
        const field = document.querySelector('.sb-rename');
        const events = [];
        const focus = event => events.push({ type: event.type, target: event.target.tagName + '.' + event.target.className, at: Math.round(performance.now()) });
        document.addEventListener('focusin', focus, true);
        document.addEventListener('focusout', focus, true);
        setTimeout(() => {
          document.removeEventListener('focusin', focus, true);
          document.removeEventListener('focusout', focus, true);
          resolve({ same: field === document.querySelector('.sb-rename'), focused: document.activeElement === field, connected: field.isConnected, events });
        }, 16000);
      })`);
      assert.deepEqual(idle, { same: true, focused: true, connected: true, events: [] }, "Idle background updates keep the same focused rename field");
    }
    if (width < 800) {
      assert.equal(await page.eval(`document.activeElement.selectionStart === 0 && document.activeElement.selectionEnd === document.activeElement.value.length`), true, "Mobile rename starts with the name selected");
      const point = await page.eval(`(() => { const r = document.querySelector('.sb-rename').getBoundingClientRect(); return { x: r.left + 20, y: r.y + r.height / 2 } })()`);
      await page.call("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [point] });
      await page.call("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
      await page.waitFor(`document.activeElement.selectionStart === document.activeElement.selectionEnd && document.activeElement.selectionEnd < document.activeElement.value.length`);
      await page.eval(`document.querySelector('.sb-rename').select()`);
    }
    let title = `Renamed at ${width}`;
    await page.type(title);
    await enter();
    await page.waitFor(`window.__zuse.state.chats['rename-chat'].title === ${JSON.stringify(title)} && !document.querySelector('.sb-rename')`);

    await page.eval(`document.querySelector('${row} .sb-row-open').focus()`);
    await page.key("F2", "F2", 113);
    await page.waitFor(`document.activeElement?.matches('.sb-rename')`);
    assert.equal(await page.eval(`document.activeElement.form instanceof HTMLFormElement && !document.activeElement.closest('button') && document.activeElement.enterKeyHint === 'done'`), true, "Rename uses a native form outside the row button");
    title += " native";
    await page.type(title);
    await page.eval(`document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Unidentified', keyCode: 229, isComposing: true, bubbles: true }))`);
    assert.equal(await page.eval(`!!document.querySelector('.sb-rename')`), true, "A composition key does not save the name");
    await page.eval(`document.querySelector('.sb-rename').form.requestSubmit()`);
    await page.waitFor(`window.__zuse.state.chats['rename-chat'].title === ${JSON.stringify(title)} && !document.querySelector('.sb-rename')`);

    await page.eval(`document.querySelector('${row} .sb-row-open').focus()`);
    await page.key("F2", "F2", 113);
    await page.waitFor(`document.activeElement?.matches('.sb-rename')`);
    if (width < 800) {
      await page.eval(`new Promise(resolve => setTimeout(resolve, 200))`);
      const point = await page.eval(`(() => { const r = document.querySelector('.sb-rename').getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 } })()`);
      await page.call("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [point] });
      await page.call("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
      await page.waitFor(`document.activeElement?.matches('.sb-rename') && !document.querySelector('.menu')`);
      // Hold past the row menu's 700 ms long-press timer.
      await page.call("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [point] });
      await page.eval(`new Promise(resolve => setTimeout(resolve, 900))`);
      assert.equal(await page.eval(`!!document.querySelector('.menu')`), false, "Text selection must not open the session menu");
      await page.call("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
      assert.equal(await page.eval(`document.querySelector('.sb-rename').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))`), true, "The field keeps its native context menu");
      assert.equal(await page.eval(`!!document.querySelector('.menu')`), false);
    }
    await page.type("Cancel this title");
    await page.key("Escape", "Escape", 27);
    await page.waitFor(`!document.querySelector('.sb-rename')`);
    assert.equal(await page.eval(`window.__zuse.state.chats['rename-chat'].title`), title, `${width}: Escape keeps the saved title`);
    if (width < 800) {
      const edit = async () => {
        await page.eval(`new Promise(resolve => setTimeout(resolve, 200))`);
        await page.eval(`document.querySelector('${row} .sb-row-open').focus()`);
        await page.key("F2", "F2", 113);
        await page.waitFor(`document.activeElement?.matches('.sb-rename')`);
        await page.type("Discard this edit");
      };
      await edit();
      await tap('[data-chat-id="other-chat"] .sb-row-open');
      await page.waitFor(`!document.querySelector('.sb-rename')`);
      assert.equal(await page.eval(`window.__zuse.view.selectedChatId`), "rename-chat", "The first tap cancels without opening another session");
      assert.equal(await page.eval(`window.__zuse.view.drawerOpen`), true);
      assert.equal(await page.eval(`window.__zuse.state.chats['rename-chat'].title`), title);
      assert.equal(await page.eval(`getComputedStyle(document.querySelector('[data-chat-id="other-chat"]')).backgroundColor`), "rgba(0, 0, 0, 0)", "The cancelled tap must not highlight the other row");
      await tap('[data-chat-id="other-chat"] .sb-row-open');
      await page.waitFor(`window.__zuse.view.selectedChatId === 'other-chat' && !window.__zuse.view.drawerOpen`);
      await page.click('[aria-label="Show sidebar"]');
      await edit();
      await tap('[aria-label="Close sidebar"]', true);
      await page.waitFor(`!document.querySelector('.sb-rename')`);
      assert.equal(await page.eval(`window.__zuse.view.drawerOpen`), true, "The first outside tap cancels without closing the sidebar");
      assert.equal(await page.eval(`window.__zuse.state.chats['rename-chat'].title`), title);
      await tap('[aria-label="Close sidebar"]', true);
      await page.waitFor(`!window.__zuse.view.drawerOpen`);
      await page.click('[aria-label="Show sidebar"]');
      await edit();
      await page.eval(`window.renameField = document.querySelector('.sb-rename'); window.renameDraft = window.renameField.value`);
      for (let index = 0; index < 65; index++) {
        await engine.rpc("Mutate", { op: "createChat", chatId: `scroll-${index}`, spaceId: "rename-space", branch: "main", config: { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" } });
      }
      const swipe = await page.eval(`(() => { const r = document.querySelector('.sb-slab').getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height * 0.7, end: r.top + r.height * 0.2 } })()`);
      await page.call("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: swipe.x, y: swipe.y }] });
      for (let step = 1; step <= 10; step++) {
        await page.call("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: swipe.x, y: swipe.y + (swipe.end - swipe.y) * step / 10 }] });
      }
      await page.call("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
      await page.eval(`new Promise(resolve => setTimeout(resolve, 300))`);
      assert.equal(await page.eval(`window.renameField === document.querySelector('.sb-rename') && window.renameField.value === window.renameDraft`), true, "Releasing a scroll keeps the field and draft");
      for (const end of [true, false]) {
        await page.eval(`document.querySelector('.sb-slab').scrollTop = ${end ? "document.querySelector('.sb-slab').scrollHeight" : "0"}`);
        await page.eval(`new Promise(resolve => setTimeout(resolve, 300))`);
        assert.equal(await page.eval(`window.renameField === document.querySelector('.sb-rename') && window.renameField.value === window.renameDraft`), true, "Scrolling beyond the virtual range keeps the same field and draft");
      }
      await page.eval(`window.renameField.blur()`);
      assert.equal(await page.eval(`window.renameField === document.querySelector('.sb-rename')`), true, "Losing focus on mobile keeps the edit");
      await tap('[aria-label="Close sidebar"]', true);
      await page.waitFor(`!document.querySelector('.sb-rename')`);
    }
    await page.press('[aria-label="View options"]');
    await page.waitFor(`!!document.querySelector('.menu [role="menuitemcheckbox"]')`);
    await page.eval(`[...document.querySelectorAll('.menu [role="menuitemcheckbox"]')].find(item => item.textContent.trim() === 'Activity').dataset.renameTest = 'activity'`);
    await page.eval(`new Promise(resolve => setTimeout(resolve, 200))`);
    await page.press('[data-rename-test="activity"]');
    await page.waitFor(`!document.querySelector('.menu') && !!document.querySelector('.sb-activity-row .sb-row-open')`);
    if (width >= 800) await desktopMenuCases(row, "Activity");
    const activityId = await page.eval(`(() => { const button = document.querySelector('.sb-activity-row .sb-row-open'); button.focus(); return button.closest('[data-chat-id]').dataset.chatId })()`);
    await page.key("F2", "F2", 113);
    await page.waitFor(`document.activeElement?.matches('.sb-rename')`);
    assert.equal(await page.eval(`!document.activeElement.closest('button') && !!document.activeElement.form`), true, "Activity rename uses a native form outside the row button");
    await page.type("Activity form rename");
    await enter();
    await page.waitFor(`window.__zuse.state.chats[${JSON.stringify(activityId)}].title === 'Activity form rename' && !document.querySelector('.sb-rename')`);
    assert.deepEqual(page.errors, [], `${width}: page errors`);
    await page.close();
    page = null;
  }
  console.log("sidebar rename ok");
} catch (error) {
  console.error("Rename test state:", await page?.eval(`({ connection: window.__zuse?.state.connection.kind, synced: window.__zuse?.state.workspaceSynced, active: document.activeElement?.tagName + '.' + document.activeElement?.className, field: !!document.querySelector('.sb-rename'), drawer: window.__zuse?.view.drawerOpen, layout: window.__zuse?.view.preferences['sidebar.layout'], menu: !!document.querySelector('.menu') })`));
  console.error("Page errors:", page?.errors);
  throw error;
} finally {
  await page?.close();
  await engine.close();
  rmSync(project, { recursive: true, force: true });
  if (!process.env.ZUSE_ASSETS) rmSync(assets, { recursive: true, force: true });
}
