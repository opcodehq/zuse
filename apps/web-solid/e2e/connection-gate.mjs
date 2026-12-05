// A browser host without an owner engine must offer pairing instead of retrying its socket.
import assert from "node:assert/strict";
import { createServer } from "vite";
import { openBrowser } from "./harness.mjs";

let sessionStatus = 404;
let cloudUnavailable = false;
let sockets = 0;
const server = await createServer({
  server: { host: "127.0.0.1", port: 0 },
  plugins: [{
    name: "connection-fixture",
    configureServer(vite) {
      vite.middlewares.use((req, res, next) => {
        if (req.url !== "/api/session/check") return next();
        res.writeHead(sessionStatus, { "content-type": "application/json" });
        res.end(cloudUnavailable ? '{"controllerUnavailable":true}' : sessionStatus === 200 ? "{}" : "");
      });
      vite.httpServer.on("upgrade", (req, socket) => {
        if (req.url !== "/api/rpc") return;
        sockets++;
        socket.end("HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n");
      });
    },
  }],
});
await server.listen();
const url = `http://127.0.0.1:${server.httpServer.address().port}`;
let page;
try {
  page = await openBrowser(url);
  for (const status of [404, 405]) {
    sessionStatus = status;
    await page.goto(url);
    await page.waitFor('window.__zuse?.state.connection.kind === "pairingRequired"');
    assert.equal(sockets, 0, "origins without owner sessions must not open an owner socket");
    assert.equal(await page.eval('document.querySelector("h1").textContent'), "Connect your computer");
    assert.ok(await page.eval('!!document.querySelector("input[type=url]")'));
    assert.equal(await page.eval('getComputedStyle(document.querySelector(".cx-screen-body")).boxShadow'), "none");
  }
  sessionStatus = 401;
  await page.goto(url);
  await page.waitFor('window.__zuse?.state.connection.kind === "authRequired"');
  assert.equal(sockets, 0);
  for (const status of [503, 200]) {
    sessionStatus = status;
    await page.goto(url);
    await page.waitFor('window.__zuse?.state.connection.kind === "reconnecting"');
    assert.ok(sockets > 0, "owner engines keep retrying after transient socket failures");
    sockets = 0;
  }
  sessionStatus = 503;
  cloudUnavailable = true;
  await page.goto(url);
  await page.waitFor('window.__zuse?.state.connection.kind === "reconnecting"');
  assert.equal(sockets, 0, "unavailable cloud services do not attempt a local engine socket");
  assert.equal(await page.eval('document.querySelector("h1").textContent'), "Connecting to your cloud workspace…");
  assert.equal(await page.eval('!!document.querySelector("input[type=url]")'), false);
  cloudUnavailable = false;
  sessionStatus = 404;
  await page.goto(url);
  await page.waitFor('window.__zuse?.state.connection.kind === "pairingRequired"');
  await page.eval('document.documentElement.dataset.theme = "dark"');
  assert.equal(await page.eval('getComputedStyle(document.querySelector(".cx-screen-body")).boxShadow'), "none");
  if (process.env.ZUSE_GATE_SCREENSHOT) await page.screenshot(process.env.ZUSE_GATE_SCREENSHOT);
  await page.call("Emulation.setDeviceMetricsOverride", { width: 375, height: 812, deviceScaleFactor: 1, mobile: true });
  assert.ok(await page.eval('document.documentElement.scrollWidth <= innerWidth'), "connection form fits a narrow viewport");
  await page.eval('document.documentElement.dataset.theme = "light"');
  assert.equal(await page.eval('getComputedStyle(document.querySelector(".cx-screen-body")).boxShadow'), "none");
  assert.deepEqual(page.errors, []);
  console.log("connection gate ok: static host, owner authentication, retries, light theme and mobile layout");
} finally {
  await page?.close();
  await server.close();
}
