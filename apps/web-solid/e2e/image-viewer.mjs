// Every kind of image in a chat opens full size and zooms: an attachment, a drawing's images behind tabs and side by
// side, and images a reply links to by relative or absolute path. Real engine, fixture agent; nothing leaves the machine.
// Usage: node e2e/image-viewer.mjs   (ZUSE_ASSETS reuses a build; ZUSE_SHOTS keeps screenshots)
import { agentPath } from "./composer-fixture.mjs";
import { buildApp, openBrowser, repo, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";
import { readdirSync, renameSync, chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { crc32, deflateSync } from "node:zlib";

/** A gradient with a grid, so position and zoom show in screenshots. */
function png(width, height, tint) {
  const rows = Buffer.alloc(height * (width * 3 + 1));
  for (let y = 0, at = 0; y < height; y++) {
    at++;
    for (let x = 0; x < width; x++) {
      const grid = x % 100 < 2 || y % 100 < 2;
      rows[at++] = grid ? 240 : (x * 160) / width + tint;
      rows[at++] = grid ? 240 : (y * 160) / height + 30;
      rows[at++] = grid ? 240 : 150 - tint;
    }
  }
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type), data]);
    const out = Buffer.alloc(body.length + 8);
    out.writeUInt32BE(data.length, 0);
    body.copy(out, 4);
    out.writeUInt32BE(crc32(body), body.length + 4);
    return out;
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(width, 0);
  head.writeUInt32BE(height, 4);
  head.set([8, 2, 0, 0, 0], 8);
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", head), chunk("IDAT", deflateSync(rows)), chunk("IEND", Buffer.alloc(0))]);
}

mkdirSync(join(repo, "tmp"), { recursive: true });
const scratch = mkdtempSync(join(repo, "tmp", "image-viewer-e2e-"));
const home = join(scratch, "home");
const go = join(scratch, "go");
mkdirSync(home);
writeFileSync(join(scratch, "attached.png"), png(900, 600, 90));
const script = readFileSync(join(repo, "crates/ui/examples/support/image-tabs.luau"), "utf8");
const assets = process.env.ZUSE_ASSETS ?? buildApp();
const shots = process.env.ZUSE_SHOTS;
if (shots) mkdirSync(shots, { recursive: true });

/** Answers once `go` exists, with a relative, an absolute and a bare-name image link. */
function writeAgent(path) {
  const reply = "Two shots:\\n\\n![First shot](shots/first%20one.png)\\n\\n[Second shot](@CWD@/shots/second.png)\\n\\n![Missing](shots/missing.png)\\n\\nSaved as shots/second.png, or [by name](second.png)";
  const say = (event) => `printf '%s\\n' '${JSON.stringify(event).replaceAll("\\\\n", "\\n")}' | sed "s#@CWD@#$PWD#g"`;
  writeFileSync(path, `#!/bin/sh
case "$*" in *--version*) echo '2.1.0'; exit 0;; esac
while IFS= read -r prompt; do
  case "$prompt" in
    *'"subtype":"initialize"'*)
      id=$(printf '%s' "$prompt" | sed -n 's/.*"request_id":"\\([^"]*\\)".*/\\1/p')
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{"commands":[]}}}\\n' "$id"
      [ "$id" = "zuse-command-probe" ] && exit 0;;
    *) break;;
  esac
done
${say({ type: "system", subtype: "init", session_id: "fixture", model: "fixture", tools: [] })}
while [ ! -f '${go}' ]; do sleep 0.1; done
${say({ type: "stream_event", event: { type: "content_block_delta", index: 0, delta: { type: "text_delta", text: reply } } })}
${say({ type: "assistant", message: { role: "assistant", model: "fixture", content: [{ type: "text", text: reply }], usage: { input_tokens: 1, output_tokens: 1 } } })}
${say({ type: "result", subtype: "success", session_id: "fixture", is_error: false, result: reply, usage: { input_tokens: 1, output_tokens: 1 } })}
`);
  chmodSync(path, 0o700);
}

let engine;
let page;
const q = JSON.stringify;
const E = (expression) => page.eval(expression);
const shot = (name) => shots && page.screenshot(join(shots, `${name}.png`));
const percent = () => E(`Number.parseInt(document.querySelector(".iv-percent").textContent)`);
const box = (selector) => E(`(() => { const r = document.querySelector(${q(selector)}).getBoundingClientRect(); return { x: r.x, y: r.y, width: r.width, height: r.height }; })()`);
const mouse = (type, x, y, more = {}) => page.call("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1, ...more });

/** Click an element where a person would first scroll it to. */
async function press(selector) {
  await E(`document.querySelector(${q(selector)}).scrollIntoView({ block: "center" }); new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))`);
  await page.press(selector);
}
async function opened(name) {
  await page.waitFor(`document.querySelector(".iv")?.getAttribute("aria-label") === ${q(name)} && document.querySelector(".iv-stage img")?.style.width`);
}
async function closed() {
  await page.key("Escape", "Escape", 27);
  await page.waitFor(`!document.querySelector(".iv")`);
}
async function tab(name) {
  await E(`[...document.querySelectorAll(".x-vtabs .tab")].find((t) => t.textContent === ${q(name)}).setAttribute("data-e2e", ${q(name)}); true`);
  await press(`[data-e2e=${q(name)}]`);
  await page.waitFor(`document.querySelector('.x-vtabs .tab[aria-selected="true"]')?.textContent === ${q(name)}`);
}

try {
  engine = await startEngine({ assets, env: { HOME: home } });
  writeAgent(agentPath(engine.root));
  page = await openBrowser(engine.url, { width: 1280, height: 860 });
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  await page.waitFor(`document.querySelector(".cmp-onboarding .cmp-link")`);
  await page.press(".cmp-onboarding .cmp-link");
  await page.waitFor(`document.activeElement === document.querySelector(".cmp-input")`);
  const doc = await page.call("DOM.getDocument", {});
  const input = await page.call("DOM.querySelector", { nodeId: doc.result.root.nodeId, selector: ".cmp-root input[type=file]" });
  await page.call("DOM.setFileInputFiles", { nodeId: input.result.nodeId, files: [join(scratch, "attached.png")] });
  await page.waitFor(`document.querySelector('.cmp-thumb[data-state=ready] img')`);

  // A staged attachment, before it is sent.
  await page.press(".cmp-thumb-open");
  await opened("attached.png");
  await closed();
  await page.type("Show me the screens");
  await page.key("Enter", "Enter", 13);
  await page.waitFor(`window.__zuse.state.chats[window.__zuse.view.selectedChatId]?.cwd && window.__zuse.state.transcript?.messages.some((m) => m.role === "user")`, 30000);
  const chatId = await E(`window.__zuse.view.selectedChatId`);
  // The app names a chat's own folder by its stand-in path; the engine keeps it in the profile.
  const cwd = join(engine.root, "profile/scratch", basename(await E(`window.__zuse.state.chats[${q(chatId)}].cwd`)));
  mkdirSync(join(cwd, "shots"), { recursive: true });
  writeFileSync(join(cwd, "shots/first one.png"), png(1200, 700, 10));
  writeFileSync(join(cwd, "shots/second.png"), png(700, 1200, 60));

  const files = { "card.png": png(1600, 1000, 0), "light.png": png(900, 600, 70), "chart.png": png(800, 500, 40), "tall.png": png(600, 900, 95) };
  const publish = () => engine.rpc("PublishVisual", { chatId, title: "New screens", script, assets: Object.fromEntries(Object.entries(files).map(([name, bytes]) => [name, bytes.toString("base64")])) });
  for (let attempt = 0; ; attempt++) {
    try { await publish(); break; } catch (error) {
      // The turn starts a moment after the message shows.
      if (attempt > 50 || !/turn/i.test(error.message)) throw error;
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
  }
  writeFileSync(go, "");
  await page.waitFor(`document.querySelector(".x-vimage-open img")?.naturalWidth === 1600`, 30000);
  await page.waitFor(`document.querySelectorAll('.md-ref[data-ref-kind="image"]').length === 4`, 10000);
  await shot("1-chat");

  // A drawing's image behind a tab: click, wheel, drag, keys, double-click, backdrop.
  await press(".x-vimage-open");
  await opened("The card on a dark background");
  const fitted = await percent();
  assert.ok(fitted < 100, "a large image is fitted to the window");
  await shot("2-open");
  const stage = await box(".iv-stage");
  const at = { x: stage.x + stage.width / 2 + 150, y: stage.y + stage.height / 2 + 80 };
  const before = await box(".iv-stage img");
  for (let i = 0; i < 6; i++) await page.call("Input.dispatchMouseEvent", { type: "mouseWheel", ...at, deltaX: 0, deltaY: -120 });
  await page.waitFor(`Number.parseInt(document.querySelector(".iv-percent").textContent) > ${fitted * 3}`);
  const after = await box(".iv-stage img");
  const under = (r) => [(at.x - r.x) / r.width, (at.y - r.y) / r.height];
  under(before).forEach((side, i) => assert.ok(Math.abs(side - under(after)[i]) < 0.005, "the pixel under the pointer stays there"));
  await shot("3-zoomed");
  await mouse("mousePressed", at.x, at.y);
  await mouse("mouseMoved", at.x - 60, at.y - 40);
  await mouse("mouseMoved", at.x - 120, at.y - 80);
  await mouse("mouseReleased", at.x - 120, at.y - 80);
  const dragged = await box(".iv-stage img");
  assert.ok(Math.abs(dragged.x - after.x + 120) < 1 && Math.abs(dragged.y - after.y + 80) < 1, "dragging moves the image with the pointer");
  await page.key("0", "Digit0", 48);
  assert.equal(await percent(), fitted, "0 fits the image again");
  await page.key("1", "Digit1", 49);
  assert.equal(await percent(), 100, "1 shows the actual size");
  await page.key("0", "Digit0", 48);
  for (const clickCount of [1, 2]) { await mouse("mousePressed", at.x, at.y, { clickCount }); await mouse("mouseReleased", at.x, at.y, { clickCount }); }
  assert.ok((await percent()) >= 100, "a double-click zooms in");
  await page.press(".iv-fit");
  await mouse("mousePressed", 8, stage.y + 8);
  await mouse("mouseReleased", 8, stage.y + 8);
  await page.waitFor(`!document.querySelector(".iv")`);
  assert.ok(await E(`document.activeElement.classList.contains("x-vimage-open")`), "focus returns to the image");

  // The next tab, then two images side by side.
  // Its file can't be read at first.
  const uploads = readdirSync(engine.root, { recursive: true }).find((path) => path.endsWith("-asset-light.png"));
  const asset = join(engine.root, uploads);
  renameSync(asset, `${asset}.away`);
  await tab("Light");
  await page.waitFor(`!!document.querySelector(".x-vimage-retry")`);
  await shot("9-retry");
  renameSync(`${asset}.away`, asset);
  await press(".x-vimage-retry");
  await page.waitFor(`document.querySelector(".x-vimage-open img")?.naturalWidth === 900`);
  await press(".x-vimage-open");
  await opened("The card on a light background");
  await closed();
  await tab("Pair");
  await page.waitFor(`document.querySelectorAll(".x-vimage-open").length === 2`);
  await shot("4-pair");
  await press(".x-vnode:last-child > .x-vimage-open");
  await opened("Portrait");
  await shot("5-portrait");
  // Dragged while fitted, it still follows the window.
  const size = (height) => page.call("Emulation.setDeviceMetricsOverride", { width: 1280, height, deviceScaleFactor: 1, mobile: false });
  const full = await percent();
  await mouse("mousePressed", 640, 400);
  await mouse("mouseMoved", 600, 360);
  await mouse("mouseReleased", 600, 360);
  await size(500);
  await page.waitFor(`Number.parseInt(document.querySelector(".iv-percent").textContent) < ${full}`);
  await size(860);
  await page.waitFor(`Number.parseInt(document.querySelector(".iv-percent").textContent) === ${full}`);
  await closed();

  // Inside the script's own button a click stays the script's.
  await tab("Button");
  await page.waitFor(`document.querySelector(".x-vimage")`);
  await press(".x-vimage");
  await page.waitFor(`document.querySelector(".x-visual").textContent.includes("Picked 1")`);
  assert.ok(!(await E(`!!document.querySelector(".iv")`)), "the script's button does not open the viewer");

  // Links in the reply, relative and absolute, and one to a file that isn't there.
  for (const [ref, name] of [["first one.png", "first one.png"], ["second.png", "second.png"]]) {
    await press(`.md-ref[data-ref=${q(ref)}]`);
    await opened(name);
    await closed();
  }
  await page.waitFor(`document.querySelectorAll('.md-ref[data-ref="second.png"][data-target="shots/second.png"]').length === 1`);
  await press('.md-ref[data-ref="second.png"][data-target="shots/second.png"]');
  await opened("second.png");
  await closed();
  await press(`.md-ref[data-ref="missing.png"]`);
  await page.waitFor(`document.querySelector(".iv-note") && document.querySelector(".iv-note").textContent !== "Loading image…"`);
  await shot("7-missing");
  await closed();
  // The sent attachment, by keyboard.
  await E(`document.querySelector(".t-thumb").focus(); true`);
  const enter = { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 };
  await page.call("Input.dispatchKeyEvent", { type: "keyDown", text: "\r", ...enter });
  await page.call("Input.dispatchKeyEvent", { type: "keyUp", ...enter });
  await opened("attached.png");
  await closed();

  // The same picture in the Files panel.
  await page.press('[aria-label="Show panel"]');
  const filesRow = `[...document.querySelectorAll(".ws-launcher-row")].find((e) => e.textContent.trim() === "Files")`;
  await page.waitFor(`!!(${filesRow})`);
  await E(`${filesRow}.click(); true`);
  for (const name of ["shots", "second.png"]) {
    const row = `[...document.querySelectorAll('.ws-tree-row[role="treeitem"]')].find((e) => e.textContent.trim() === ${q(name)})`;
    await page.waitFor(`!!(${row})`);
    await E(`${row}.click(); true`);
  }
  await page.waitFor(`document.querySelector(".ws-image-preview img")?.naturalWidth === 700`);
  await shot("8-files");
  await page.press(".ws-image-preview button");
  await opened("second.png");
  // A window with no room for the image does no harm.
  await size(90);
  await page.waitFor(`document.querySelector(".iv-stage img").style.visibility === "hidden"`);
  await page.key("1", "Digit1", 49);
  await size(860);
  await page.waitFor(`document.querySelector(".iv-stage img").getBoundingClientRect().height > 300`);
  await closed();
  assert.ok(await E(`document.activeElement.matches(".ws-image-preview button")`), "focus returns to the preview");
  await page.press('[aria-label="Hide panel"]');

  // A phone: the viewer fills it and pinching zooms.
  await page.call("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await page.call("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 2 });
  await tab("Card");
  await page.waitFor(`document.querySelector(".x-vimage-open img")?.naturalWidth === 1600`);
  await press(".x-vimage-open");
  await opened("The card on a dark background");
  const small = await percent();
  const touch = (type, gap) => page.call("Input.dispatchTouchEvent", { type, touchPoints: gap ? [{ x: 195 - gap, y: 400, id: 0 }, { x: 195 + gap, y: 400, id: 1 }] : [] });
  await touch("touchStart", 30);
  for (const gap of [45, 60, 75, 90]) await touch("touchMove", gap);
  await touch("touchEnd");
  assert.ok((await percent()) >= small * 2, "a pinch zooms");
  await shot("6-phone");
  await closed();

  assert.deepEqual(page.errors, []);
  console.log("PASS: attachments, drawings and reply images open full size and zoom.");
} catch (error) {
  if (page && shots) await shot("failed").catch(() => {});
  if (page?.errors.length) console.error(page.errors.join("\n"));
  throw error;
} finally {
  await page?.close();
  await engine?.close();
  rmSync(scratch, { recursive: true, force: true });
  if (!process.env.ZUSE_ASSETS) rmSync(assets, { recursive: true, force: true });
}
