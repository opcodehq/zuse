// A real engine under an administrator's policy: settings lock what it decides, the engine refuses it, and a changed
// policy arrives without a restart. Needs a debug build, the only kind that reads a policy from another folder.
// Run: node e2e/managed-policy.mjs   (ZUSE_PREVIEW_OUT also saves a picture of each page, dark and light)
import assert from "node:assert/strict";
import { chmodSync, mkdirSync, mkdtempSync, realpathSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";

const LOCK = "Managed by your organization";
const out = process.env.ZUSE_PREVIEW_OUT;
const root = realpathSync(mkdtempSync(join(tmpdir(), "zuse-policy-")));
const folder = join(root, "etc/zuse");
mkdirSync(folder, { recursive: true });
for (const path of [root, join(root, "etc"), folder]) chmodSync(path, 0o755);
const put = (policy, mode = 0o644) => {
  writeFileSync(join(folder, "next"), JSON.stringify(policy));
  chmodSync(join(folder, "next"), mode);
  renameSync(join(folder, "next"), join(folder, "policy.json"));
};
put({
  organization: "Example Corp",
  allowedAgents: ["claude-code", "codex"],
  allowedModels: ["claude-*", "gpt-*"],
  maxAccess: "auto",
  remoteAccess: false,
  sharing: false,
  pluginsAndMcp: false,
  automaticUpdates: false,
  usageData: "off",
});

const assets = buildApp();
const engine = await startEngine({ assets, env: { ZUSE_POLICY_ROOT: root } });
const page = await openBrowser(engine.url, { height: 1000 });
const says = (text, timeout) => page.waitFor(`document.body.textContent.includes(${JSON.stringify(text)})`, timeout);
const open = async (label) => {
  const tab = `[...document.querySelectorAll("nav button, nav a, [role=tab]")].find((e) => e.textContent.trim() === ${JSON.stringify(label)})`;
  await page.waitFor(`!!${tab}`);
  await page.eval(`${tab}.click()`);
};
const settings = async () => {
  await page.waitFor(`!!document.querySelector('button[aria-label="Settings"]')`);
  await page.eval(`document.querySelector('button[aria-label="Settings"]').click()`);
};
const picture = async (name) => {
  if (!out) return;
  mkdirSync(out, { recursive: true });
  for (const value of ["dark", "light"]) {
    await page.call("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value }] });
    await new Promise((resolve) => setTimeout(resolve, 400));
    await page.screenshot(join(out, `${name}-${value}.png`));
  }
};
try {
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced`);
  await settings();

  await open("General");
  await says("Example Corp sets what Zuse may do on this computer.");
  await says("usageData: Use true or false.");
  assert.equal(await page.eval(`document.querySelector('[aria-label="Share engine usage analytics"]').disabled`), true);
  await picture("general");
  for (const [section, name, title = section] of [["Local agents", "agents", "Providers"], ["Default models", "defaults"], ["Remote access", "remote-access"], ["Plugins", "plugins"]]) {
    await open(section);
    await page.waitFor(`document.querySelector("h1")?.textContent.trim() === ${JSON.stringify(title)}`);
    if (name !== "defaults") await says(LOCK);
    await page.waitFor(`!document.querySelector(".st-skeleton")`, 60_000);
    await picture(name);
  }

  // The lock is a courtesy; this is what holds.
  await assert.rejects(engine.rpc("StartDirectAccess", {}), /Example Corp doesn’t allow remote access/);
  await assert.rejects(engine.rpc("Plugins", { action: "addServer", name: "docs", url: "https://mcp.example.com" }), /Example Corp doesn’t allow plugins/);

  await settings();
  await open("General");
  put({ organization: "Example Corp" }, 0o666);
  await says("none of it applies", 60_000);
  await picture("refused");
  assert.equal(await page.eval(`document.querySelector('[aria-label="Share engine usage analytics"]').disabled`), false);
  rmSync(join(folder, "policy.json"));
  await page.waitFor(`!document.body.textContent.includes(${JSON.stringify(LOCK)})`, 60_000);
  console.log("managed policy ok");
} finally {
  await page.close();
  await engine.close();
  rmSync(assets, { recursive: true, force: true });
  rmSync(root, { recursive: true, force: true });
}
