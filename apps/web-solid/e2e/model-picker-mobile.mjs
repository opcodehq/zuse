import assert from "node:assert/strict";
import { openPickerFixture } from "./model-picker-fixture.mjs";

const { page, close } = await openPickerFixture({ width: 390, height: 700 });
try {
  await page.call("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.eval("parity.workspace(); parity.newChatPicker()");
  await page.waitFor("!!document.querySelector('.cmp-model')");
  for (const height of [700, 400]) {
    await page.call("Emulation.setDeviceMetricsOverride", { width: 390, height, deviceScaleFactor: 1, mobile: false });
    await page.click(".cmp-model");
    await page.waitFor("document.querySelectorAll('.cmp-model-row').length === 4 && !!document.querySelector('.cmp-model-detail')");
    await page.waitFor("document.activeElement?.classList.contains('cmp-models-frame')");
    await page.waitFor("(() => { const r=document.querySelector('.cmp-models-frame').getBoundingClientRect(); return r.top >= 0 && Math.abs(r.bottom - innerHeight) <= 2 && r.width >= innerWidth - 2; })()");
    await page.click('.cmp-rail-tab');
    assert.equal(await page.eval("document.activeElement?.tagName === 'INPUT'"), false, "provider selection keeps the keyboard closed");
    await page.press('.cmp-models-field input');
    assert.equal(await page.eval("document.activeElement?.tagName"), "INPUT", "search accepts focus after a tap");
    await page.press('.cmp-model-row');
    await page.waitFor("!!document.querySelector('.cmp-model-row[aria-selected=true]') && !!document.querySelector('.cmp-preview')");
    assert.equal(await page.eval("document.activeElement?.tagName === 'INPUT'"), false);
    await page.eval("document.querySelector('.cmp-preview').focus()");
    await page.key("End", "End", 35);
    await page.waitFor("parity.pickerState().resolved.reasoning === 'xhigh'");
    if (height === 700) {
      await page.eval("[...document.querySelectorAll('.cmp-model-row')].find(row => row.textContent.includes('Opus')).click()");
      await page.waitFor("!!document.querySelector('.cmp-detail-context')");
      assert.equal(await page.eval(`(() => {
        const rect = selector => document.querySelector(selector).getBoundingClientRect();
        const flag = rect('.cmp-detail-default'), favorite = rect('.cmp-favorite-action');
        return Math.abs(flag.top - favorite.top) < 2 && flag.right <= favorite.left && favorite.bottom <= innerHeight;
      })()`), true, "default and favorite share one row below context settings");
      await page.eval("[...document.querySelectorAll('.cmp-model-row')].find(row => row.textContent.includes('GPT-5.3')).click()");
    }
    await page.press('.cmp-model-close');
    await page.waitFor("!document.querySelector('.cmp-models-frame')");
  }
  await page.call("Emulation.setTouchEmulationEnabled", { enabled: false });
  await page.call("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  await page.eval("(() => { const original = window.matchMedia.bind(window); window.matchMedia = query => query === '(hover: none), (pointer: coarse)' ? { matches: false } : original(query); })()");
  await page.click(".cmp-model");
  await page.waitFor("document.activeElement?.matches('.cmp-models-field input')");
  console.log("PASS mobile picker bounds, provider focus, search focus, selection, reasoning and close");
} finally { await close(); }
