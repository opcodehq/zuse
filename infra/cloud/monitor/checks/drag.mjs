// Exercise real pointer input and WebCodecs in an isolated 1080p guest.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const require = createRequire(resolve(process.env.PLAYWRIGHT_NODE_MODULES || "node_modules", "../monitor.cjs"));
const { chromium } = require("playwright");
const docker = (...args) => execFileSync("docker", args, { encoding: "utf8" }).trim();
const container = docker("run", "--rm", "-d", "--shm-size=256m", "-p", "127.0.0.1::6912",
  "-e", "POOF_DOCKER_DEMO=1", process.argv[2] || "poof-mac-test");
const guest = (...args) => docker("exec", container, ...args);
// Sample the guest only, excluding Playwright and the viewer on the host.
function counters() {
  const data = guest("sh", "-c", `awk '/^usage_usec / {print $2}' /sys/fs/cgroup/cpu.stat
    awk '/eth0:/ {print $10}' /proc/net/dev`);
  const [cpuUs, txBytes] = data.split("\n").map(Number);
  return { cpuUs, txBytes, time: performance.now() };
}
let browser;
try {
  const port = docker("port", container, "6912/tcp").split(":")[1];
  guest("timeout", "15", "sh", "-c", "until test -s ~/.local/state/zuse-monitor/control-password; do sleep .1; done");
  const token = guest("zuse-monitor", "attach-control");
  docker("exec", "-d", container, "zuse-monitor", "launch", "xterm", "-geometry", "110x34+400+250", "-T", "Drag");
  guest("timeout", "10", "xdotool", "search", "--sync", "--onlyvisible", "--name", "^Drag$");
  await sleep(500);
  browser = await chromium.launch({ executablePath: process.env.CHROMIUM || "/usr/bin/chromium" });
  const page = await browser.newPage({ viewport: { width: 1920, height: 1128 } });
  let streams = 0;
  page.on("request", request => { if (request.url().endsWith("/stream")) streams++; });
  await page.addInitScript(() => {
    // Delay reads without blocking input or decoder callbacks.
    const read = ReadableStreamDefaultReader.prototype.read;
    let last = performance.now();
    ReadableStreamDefaultReader.prototype.read = async function () {
      if (window.delayMs && performance.now() - last >= 1000) {
        last = performance.now();
        await new Promise(resolve => setTimeout(resolve, window.delayMs));
      }
      return read.call(this);
    };
  });
  await page.goto(`http://127.0.0.1:${port}/#${token}`);
  await page.waitForFunction(() => document.body.innerText.includes("Click desktop") && window.zuseMonitorStats?.codec);
  // Cross disjoint scanlines, including the clipped cursor at the bottom.
  // A stale alternating capture buffer would leave a second cursor behind.
  let previous = null;
  for (const y of [100, 200, 300, 1079, 1030, 100]) {
    await page.mouse.move(150, y + 48);
    await page.waitForFunction(({ y, previous }) => {
      const ctx = document.querySelector("canvas").getContext("2d");
      function cursorAt(row) {
        const [r, g, b] = ctx.getImageData(150, row, 1, 1).data;
        return r === 16 && g === 16 && b === 16;
      }
      return cursorAt(y) && (previous === null || !cursorAt(previous));
    }, { y, previous }, { timeout: 3000 });
    previous = y;
  }
  for (const [motion, delay] of [["cursor", 0], ["drag", 0], ["drag", 130]]) {
    if (motion === "drag" && !delay) {
      await page.mouse.move(580, 315);
      await page.mouse.down();
    }
    const before = counters();
    const result = await page.evaluate(async delay => {
      window.delayMs = delay;
      const canvas = document.querySelector("canvas");
      const start = performance.now();
      const times = [start];
      const record = () => times.push(performance.now());
      window.addEventListener("monitor-frame", record);
      while (performance.now() - start < 8000) {
        const t = (await new Promise(requestAnimationFrame) - start) / 1000;
        canvas.dispatchEvent(new PointerEvent("pointermove", {
          clientX: 580 + 320 * Math.sin(6 * t), clientY: 315 + 150 * Math.sin(9 * t),
        }));
      }
      window.removeEventListener("monitor-frame", record);
      times.push(performance.now());
      const gaps = times.slice(1).map((time, i) => time - times[i]);
      return { draws: times.length - 2, maxGapMs: Math.round(Math.max(...gaps)) };
    }, delay);
    const after = counters();
    const ms = after.time - before.time;
    const cpuPercent = (after.cpuUs - before.cpuUs) / (10 * ms);
    const mbps = (after.txBytes - before.txBytes) * 8 / (1000 * ms);
    console.log({ motion, delay, streams, ...result,
      cpuPercent: +cpuPercent.toFixed(1), mbps: +mbps.toFixed(2) });
    assert.equal(streams, 1, "Viewer reconnected during motion");
    assert(result.draws > 240 && result.maxGapMs < 1000, "Motion stalled");
  }
  await page.mouse.up();
  execFileSync("docker", ["exec", "-i", container, "python3", "-"], {
    input: readFileSync(new URL("./window-shape.py", import.meta.url)),
  });
} finally {
  await browser?.close();
  docker("rm", "-f", container);
}
