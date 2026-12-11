// Check the warning after a connection closes during an action.
import assert from "node:assert/strict";
import { buildApp, openBrowser, startEngine, repo } from "./harness.mjs";
const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets });
let page;
try {
  for (const width of [1280, 390]) {
    console.log(`connection-banner: width ${width}`);
    page = await openBrowser(engine.url, { width: 1280, height: 800 });
    await page.call("Page.addScriptToEvaluateOnNewDocument", { source: `
      const send = WebSocket.prototype.send;
      WebSocket.prototype.send = function(data) {
        if (window.__dropMutation && JSON.parse(data).method === "Mutate") {
          window.__dropMutation = false;
          queueMicrotask(() => this.close());
          return;
        }
        return send.call(this, data);
      };
    ` });
    await page.call("Page.reload", { ignoreCache: true });
    await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
    if (width === 1280) {
      const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
      await engine.rpc("Mutate", { op: "createSpace", spaceId: "banner-space", deviceId, path: repo, name: "Banner test", gitDetected: true });
      await engine.rpc("Mutate", { op: "createChat", chatId: "banner-chat", spaceId: "banner-space", branch: "main", config: { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" } });
    }
    const row = '[data-chat-id="banner-chat"]';
    await page.waitFor(`!!document.querySelector('${row} .sb-row-open')`);
    await page.eval(`document.querySelector('${row} .sb-row-open').focus()`);
    await page.key("F2", "F2", 113);
    await page.waitFor(`!!document.querySelector('.sb-rename')`);
    await page.type("Trigger warning");
    await page.eval(`window.__dropMutation = true`);
    await page.call("Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" });
    await page.call("Input.dispatchKeyEvent", { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 });
    const banner = '.cx-banner[data-tone="warning"]';
    const toggle = `${banner} .cx-banner-toggle`;
    await page.waitFor(`!!document.querySelector('${toggle}') && window.__zuse.state.connection.kind === "connected"`);
    await page.call("Emulation.setDeviceMetricsOverride", { width, height: 800, deviceScaleFactor: 1, mobile: width === 390 });
    assert.equal(await page.eval(`document.querySelector('${toggle}').getAttribute('aria-expanded')`), "false");
    const height = await page.eval(`document.querySelector('${banner}').offsetHeight`);
    if (width === 390) {
      assert.equal(await page.eval(`(() => { const e = document.querySelector('${toggle} .cx-banner-text'); return e.scrollWidth > e.clientWidth })()`), true);
      await page.call("Emulation.setTouchEmulationEnabled", { enabled: true });
      const point = await page.eval(`(() => { const r = document.querySelector('${toggle}').getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 } })()`);
      await page.call("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [point] });
      await page.call("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    } else await page.press(toggle);
    await page.waitFor(`document.querySelector('${toggle}').getAttribute('aria-expanded') === 'true'`);
    assert.ok(await page.eval(`document.querySelector('${banner}').offsetHeight > ${height}`));
    assert.equal(await page.eval(`(() => { const e = document.querySelector('${toggle} .cx-banner-text'); return e.scrollWidth <= e.clientWidth && e.scrollHeight <= e.clientHeight })()`), true);
    await page.eval(`document.querySelector('${toggle}').focus()`);
    await page.call("Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" });
    await page.call("Input.dispatchKeyEvent", { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 });
    await page.waitFor(`document.querySelector('${toggle}').getAttribute('aria-expanded') === 'false'`);
    assert.equal(await page.eval(`document.querySelector('${banner}').offsetHeight`), height);
    await page.call("Input.dispatchKeyEvent", { type: "keyDown", key: " ", code: "Space", windowsVirtualKeyCode: 32, text: " " });
    await page.call("Input.dispatchKeyEvent", { type: "keyUp", key: " ", code: "Space", windowsVirtualKeyCode: 32 });
    await page.waitFor(`document.querySelector('${toggle}').getAttribute('aria-expanded') === 'true'`);
    await page.press(`${banner} .cx-btn`);
    await page.waitFor(`!document.querySelector('${banner}') && !window.__zuse.state.uncertainMutation`);
    await page.close();
    page = null;
  }
  console.log("connection-banner: ok");
} finally {
  await page?.close();
  await engine.close();
}
