// Run beside checks/mixed-motion.c; count desktop frame IDs at presentation.
import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const require = createRequire(
  resolve(process.env.PLAYWRIGHT_NODE_MODULES || "node_modules", "../monitor.cjs"),
);
const { chromium, webkit } = require("playwright");
const useWebKit = process.env.MONITOR_BROWSER === "webkit";
const browser = await (useWebKit ? webkit : chromium).launch(
  useWebKit ? {} : { executablePath: process.env.CHROMIUM || "/usr/bin/chromium" },
);
try {
  const page = await browser.newPage({ viewport: { width: 1920, height: 1128 } });
  const port = Number(process.env.MONITOR_VIEWER_PORT || 6901);
  if (!Number.isInteger(port) || port < 1 || port > 65535) throw Error("Invalid port");
  const password = process.env.MONITOR_VIEWER_TOKEN || execFileSync(
    "zuse-monitor", ["password"], { encoding: "utf8" },
  ).trim();
  await page.goto(`http://127.0.0.1:${port}/#${encodeURIComponent(password)}`);
  await page.waitForFunction(() => window.zuseMonitorStats?.codec);
  await page.waitForTimeout(2000);
  const result = await page.evaluate((timingOnly) => new Promise((resolve) => {
    const source = document.querySelector("canvas");
    const sampler = document.createElement("canvas");
    sampler.width = 256;
    sampler.height = 1;
    const ctx = sampler.getContext("2d", { willReadFrequently: true });
    const videoContext = source.getContext("2d");
    const originalDraw = videoContext.drawImage;
    let timestamp, draws = 0, drawMs = 0, callbacks = 0;
    if (timingOnly) videoContext.drawImage = function(...args) {
      const start = performance.now();
      const result = originalDraw.apply(this, args);
      if (args[0] instanceof VideoFrame) {
        timestamp = args[0].timestamp;
        draws++;
        drawMs += performance.now() - start;
      }
      return result;
    };
    const start = performance.now();
    let last = start, previous, count = 0, total = 0;
    const buckets = [];
    function sample(now) {
      callbacks++;
      let id = timestamp;
      if (!timingOnly) {
        ctx.drawImage(source, 0, 8, 256, 1, 0, 0, 256, 1);
        const pixels = ctx.getImageData(0, 0, 256, 1).data;
        id = 0;
        for (let i = 0; i < 16; i++) {
          if (pixels[(i * 16 + 8) * 4] > 128) id |= 1 << i;
        }
      }
      if (previous !== undefined && id !== previous) { count++; total++; }
      previous = id;
      if (now - last >= 1000) {
        buckets.push(count * 1000 / (now - last));
        count = 0;
        last = now;
      }
      if (now - start < 10000) requestAnimationFrame(sample);
      else {
        if (timingOnly) videoContext.drawImage = originalDraw;
        resolve({
        sampleMode: timingOnly ? "drawn-video-timestamps" : "pixel-markers",
        animationCallbacksFps: callbacks * 1000 / (now - start),
        ...(timingOnly ? { videoDrawsFps: draws * 1000 / (now - start),
          meanVideoDrawMs: drawMs / Math.max(draws, 1) } : {}),
        distinctFps: total * 1000 / (now - start),
        worstSecondFps: Math.min(...buckets),
        seconds: buckets,
        stream: window.zuseMonitorStats,
        });
      }
    }
    requestAnimationFrame(sample);
  }), process.env.MONITOR_SAMPLE_MODE === "timing");
  console.log(JSON.stringify(result));
} finally {
  await browser.close();
}
