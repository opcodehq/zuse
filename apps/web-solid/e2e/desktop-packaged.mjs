// The exact assets packaged with desktop must support owner and encrypted paired sessions.
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { readFileSync, readdirSync } from "node:fs";
import { openBrowser, startEngine } from "./harness.mjs";
const assets = process.env.ZUSE_TEST_ASSETS ?? fileURLToPath(new URL("../../../dist/web", import.meta.url));
const index = readFileSync(`${assets}/index.html`, "utf8");
assert(!index.includes("TrunkApplicationStarted"), "The package still serves the separate canvas UI");
assert(readdirSync(`${assets}/assets`).some(name => name.endsWith(".wasm")), "Packaged web client has no encrypted transport");
const engine = await startEngine({ assets });
let owner, paired;
try {
  owner = await openBrowser(engine.url);
  await owner.waitFor("window.__zuse?.state.workspaceSynced && window.__zuse.state.connection.kind === 'connected'");
  const device = await owner.eval("window.__zuse.state.localDeviceId");
  const invitation = await engine.rpc("CreatePairing", { label: "Browser acceptance fixture" });
  assert(invitation.fragment?.startsWith("#pair="));
  paired = await openBrowser(`${engine.origin}/${invitation.fragment}`);
  await paired.waitFor("window.__zuse?.state.workspaceSynced && window.__zuse.state.connection.kind === 'connected'");
  assert.equal(await paired.eval("window.__zuse.state.localDeviceId"), device);
  assert.equal(await paired.eval("location.hash"), "");
  await paired.waitFor("!!document.querySelector('.sb-title svg') && [...document.querySelectorAll('.sb-nav-row')].some(row => row.textContent.trim() === 'New thread')");
  assert.deepEqual(owner.errors, []);
  assert.deepEqual(paired.errors, []);
  console.log("PASS packaged desktop web UI, owner session, fresh encrypted browser pairing, matching engine identity and private-link cleanup");
} catch (error) {
  console.error("Packaged screen:", await paired?.eval("document.body.textContent"));
  console.error("Browser errors:", paired?.errors);
  await paired?.screenshot("/tmp/zuse-packaged-failure.png");
  throw error;
} finally { await paired?.close(); await owner?.close(); await engine.close(); }
