// Keeping the computer awake, against a disposable engine: a stand-in for `systemd-inhibit` says when it is held.
// Usage: node e2e/keep-awake.mjs   (ZUSE_SHOTS=/dir saves screenshots, ZUSE_ASSETS reuses a build)
import assert from "node:assert/strict";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { agentPath, writeComposerAgent } from "./composer-fixture.mjs";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";

const scratch = mkdtempSync(join(tmpdir(), "zuse-awake-"));
const bin = join(scratch, "bin");
const held = join(scratch, "held");
const refuse = join(scratch, "refuse");
mkdirSync(bin);
mkdirSync(join(scratch, "home"));
// Zuse ends it by closing its input or by killing it; either way the pipe it reads closes.
writeFileSync(join(bin, "systemd-inhibit"), `#!/bin/sh
[ -e '${refuse}' ] && { echo 'Failed to inhibit: Access denied' >&2; exit 1; }
echo $$ > '${held}'
echo held
exec cat
`);
chmodSync(join(bin, "systemd-inhibit"), 0o700);

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const CUP = '.sb-foot [aria-label="Keeping this computer awake"]';
const MARK = `document.querySelector('${CUP}')`;
const SWITCHES = `[...document.querySelectorAll(".sb-awake [role=switch]")].map((e) => e.getAttribute("aria-checked")).join()`;
const ROW = `document.querySelector('[aria-label^="Keep this computer awake"]')`;
const NOW = `${ROW}.closest(".st-row").querySelector("[role=status]")`;
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** A connected page on its own engine. */
async function open(check) {
  const engine = await startEngine({ assets, env: { HOME: join(scratch, "home"), PATH: `${bin}:/usr/bin:/bin` } });
  writeComposerAgent(agentPath(engine.root));
  let page;
  try {
    page = await openBrowser(engine.url, { width: 1280, height: 820 });
    await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
    await check(page, engine);
    assert.deepEqual(page.errors, []);
  } finally {
    await page?.close();
    await engine.close();
  }
}
const shot = async (page, name) => {
  if (!process.env.ZUSE_SHOTS) return;
  for (const scheme of ["dark", "light"]) {
    await page.call("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: scheme }] });
    await sleep(300);
    await page.screenshot(join(process.env.ZUSE_SHOTS, `web-${name}-${scheme}.png`));
  }
};
const settings = async (page) => {
  await page.click('[aria-label="Settings"]');
  await page.waitFor(`!!${ROW}`);
  await page.eval(`(${ROW}.scrollIntoView({ block: "center" }), true)`);
};
/** The stand-in runs, so the system would hold. */
const holding = () => {
  try { process.kill(Number(readFileSync(held, "utf8")), 0); return true; } catch { return false; }
};

try {
  await open(async (page, engine) => {
    const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
    mkdirSync(join(scratch, "demo"));
    await engine.rpc("Mutate", { op: "createSpace", spaceId: "awake-space", deviceId, path: join(scratch, "demo"), name: "demo", gitDetected: false });
    await engine.rpc("Mutate", { op: "createChat", chatId: "awake-chat", spaceId: "awake-space", branch: null, config: { harness: "claude-code", model: "claude-sonnet-5", reasoning: null, sandbox: "workspace-write" } });
    await engine.rpc("Mutate", { op: "renameChat", chatId: "awake-chat", title: "Refactor the importer" });
    const row = '[data-chat-id="awake-chat"] .sb-row-open';
    await page.waitFor(`!!document.querySelector('${row}')`);
    assert.equal(await page.eval(`!!${MARK}`), false, "an idle computer may sleep");
    await page.press(row);
    await page.waitFor(`window.__zuse.view.selectedChatId === "awake-chat" && !!document.querySelector(".cmp-input")`);
    await page.eval(`(document.querySelector(".cmp-input").focus(), true)`);
    await page.type("Move the importer to the new parser, slowly");
    await page.key("Enter", "Enter", 13);
    await page.waitFor(`!!${MARK}`);
    assert.equal(holding(), true);
    // The cup's card names the chat, opens it, and has the setting.
    await page.click('[aria-label="New chat"]');
    await page.waitFor(`window.__zuse.view.selectedChatId === null`);
    await page.press(CUP);
    await page.waitFor(`document.querySelector(".sb-awake-chats")?.innerText.includes("Refactor the importer")`);
    assert.equal(await page.eval(SWITCHES), "true,false");
    await shot(page, "card");
    // Asking what a switch does explains it and leaves it alone.
    await page.press('.sb-awake [aria-label^="Also on battery: "]');
    await page.waitFor(`document.querySelector(".tooltip")?.innerText.startsWith("Stays awake unplugged too")`);
    assert.equal(await page.eval(SWITCHES), "true,false");
    await page.press(".sb-awake-chat");
    await page.waitFor(`window.__zuse.view.route.kind === "chat" && window.__zuse.view.selectedChatId === "awake-chat"`);
    await page.waitFor(`!document.querySelector(".sb-awake")`);
    // The card stays open and says what a switch does.
    await page.press(CUP);
    await page.waitFor(`!!document.querySelector(".sb-awake")`);
    await page.press('.sb-awake [aria-label="Keep awake"]');
    await page.waitFor(`${SWITCHES} === "false,false" && document.querySelector(".sb-awake-title").innerText === "This computer can sleep now"`);
    assert.equal(holding(), false, "off lets a working chat's computer sleep");
    await shot(page, "card-never");
    await page.press('.sb-awake [aria-label="Keep awake"]');
    await page.waitFor(`${SWITCHES} === "true,false"`);
    await page.press('.sb-awake [aria-label="Also on battery"]');
    await page.waitFor(`${SWITCHES} === "true,true" && document.querySelector(".sb-awake-title").innerText === "Keeping this computer awake"`);
    await page.key("Escape", "Escape", 27);
    await page.waitFor(`!document.querySelector(".sb-awake")`);
    await settings(page);
    await page.waitFor(`${ROW}.innerText.includes("Always")`);
    await page.waitFor(`${NOW}?.textContent === 'Kept awake for "Refactor the importer"'`);
    await shot(page, "settings");
    // Settings hides the sidebar, so its own line says when the turn ended.
    await page.waitFor(`!${NOW}`);
    assert.equal(holding(), false, "the system may put the computer to sleep again");

    await page.press(`button[aria-label^="Keep this computer awake"]`);
    await page.waitFor(`[...document.querySelectorAll("[role=option]")].some((e) => e.innerText === "Never")`);
    await shot(page, "choices");
    await page.eval(`([...document.querySelectorAll("[role=option]")].find((e) => e.innerText === "Never").setAttribute("data-pick", ""), true)`);
    await page.press("[data-pick]");
    await page.waitFor(`${ROW}.innerText.includes("Never")`);
  });

  writeFileSync(refuse, "");
  await open(async (page) => {
    await settings(page);
    await page.waitFor(`${NOW}?.textContent.startsWith("Not available here. Linux offers it only in a login session")`);
    assert.equal(await page.eval(`document.querySelector('button[aria-label^="Keep this computer awake"]').disabled`), true);
    await shot(page, "unavailable");
  });
  console.log("keep-awake: ok");
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
