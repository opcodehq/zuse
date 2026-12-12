// A browser minimum font size makes the composer text larger than 12px. The textarea must still show no scrollbar
// until its text reaches the height limit, and the limit must stay at 226px for the default font size.
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets });
const rows = (n) => Array.from({ length: n }, (_, i) => `row ${i}`).join("\n");
const cases = ["line 1\nline 2\n", "line 1\nline 2\nL", "line 1\nline 2\nL\n", "word ".repeat(80).trim()];

try {
  for (const min of [0, 16, 24]) {
    const page = await openBrowser(engine.url, { width: 1280, height: 820, args: min ? [`--blink-settings=minimumFontSize=${min},minimumLogicalFontSize=${min}`] : [] });
    try {
      await page.waitFor(`!!document.querySelector(".cmp-input")`);
      await page.eval(`document.fonts.ready.then(() => true)`);
      const measure = async (text) => {
        await page.eval(`(() => { const t = document.querySelector(".cmp-input"); t.focus(); t.select(); return true })()`);
        await page.key("Backspace", "Backspace", 8);
        await page.call("Input.insertText", { text });
        await page.waitFor(`document.querySelector(".cmp-input").value.length === ${text.length}`);
        return page.eval(`(() => { const t = document.querySelector(".cmp-input"); return { client: t.clientHeight, scroll: t.scrollHeight, max: parseFloat(getComputedStyle(t).maxHeight) } })()`);
      };
      for (const text of cases) {
        const m = await measure(text);
        assert.equal(m.scroll, m.client, `min font ${min}: ${JSON.stringify(text.slice(0, 20))} must not scroll (${m.scroll} > ${m.client})`);
      }
      const full = await measure(rows(60));
      assert.ok(full.scroll > full.client, `min font ${min}: a long text must scroll`);
      assert.ok(Math.abs(full.client - full.max) <= 1, `min font ${min}: the box must stop at its maximum height`);
      if (!min) assert.equal(full.client, 226, "the default maximum height is 226px");
      console.log(`min font ${min || "off"}: ok`);
    } finally { await page.close(); }
  }
} finally { await engine.close(); }
