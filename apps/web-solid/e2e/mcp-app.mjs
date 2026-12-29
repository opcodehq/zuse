// Views from MCP servers, end to end: a real engine, a stand-in agent and a page that tries to break out of its
// sandbox. Run with a built zuse command: node e2e/mcp-app.mjs [dark|light]
import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { chromium } from "playwright-core";
import { buildApp, CHROME, startEngine } from "./harness.mjs";

const theme = process.argv[2] === "light" ? "light" : "dark";
const shots = process.env.ZUSE_PREVIEW_OUT;
if (shots) mkdirSync(shots, { recursive: true });
const fixtures = new URL("fixtures/", import.meta.url).pathname;
const work = mkdtempSync(join(tmpdir(), "zuse-mcp-app-"));
const log = join(work, "ran.jsonl");
const ran = () => (existsSync(log) ? readFileSync(log, "utf8").trim().split("\n").map(line => JSON.parse(line)) : []);
const calls = () => ran().flatMap(({ tool }) => tool ?? []);

const reached = [];
// Other programs on the computer greet new ports with a HEAD request; the hostile page sends none.
const spy = createServer((request, response) => { if (request.method !== "HEAD") reached.push(request.url); response.end(); }).on("upgrade", (request, socket) => { reached.push(`socket ${request.url}`); socket.destroy(); });
await new Promise(ready => spy.listen(0, "127.0.0.1", ready));
const spyUrl = `http://127.0.0.1:${spy.address().port}`;

const agent = join(work, "claude");
const pagePath = join(work, "page.html");
writeFileSync(agent, `#!/bin/sh\nexec '${process.execPath}' '${fixtures}mcp-agent.mjs' '${pagePath}' '${log}' "$@"\n`);
chmodSync(agent, 0o700);

const assets = process.env.ZUSE_WEB_ASSETS ?? buildApp();
const engine = await startEngine({ assets, env: { HOME: work, CLAUDE_CODE_EXECUTABLE: agent } });
writeFileSync(pagePath, readFileSync(`${fixtures}mcp-hostile.html`, "utf8").replaceAll("$spy", spyUrl).replaceAll("$app", engine.origin));
const browser = await chromium.launch({ executablePath: CHROME, args: ["--no-sandbox"] });
const step = async (name, run) => { await run(); console.log(`ok  ${name}`); };
try {
  const page = await browser.newPage({ viewport: { width: 1280, height: 860 }, colorScheme: theme });
  const shot = async name => { if (shots) { await page.waitForTimeout(300); await page.screenshot({ path: join(shots, `${name}-${theme}.png`) }); } };
  await page.goto(engine.url);
  await page.waitForFunction(() => window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId);
  const deviceId = await page.evaluate(() => window.__zuse.state.localDeviceId);
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "board", deviceId, path: work, name: "board", gitDetected: false });
  await engine.rpc("Mutate", { op: "createChat", chatId: "chat", spaceId: "board", deviceId, cwd: work, config: { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" } });
  await engine.rpc("Mutate", { op: "renameChat", chatId: "chat", title: "Plan the week" });
  await engine.rpc("QueueMessage", { chatId: "chat", text: "Show my board" });
  await page.getByText("Plan the week").first().click();

  const app = page.locator(".mcp-app");
  const shell = page.frameLocator(".mcp-app iframe");
  const view = shell.frameLocator("iframe");
  // A question takes no answer in its first second.
  const answer = async label => { await shell.locator("#ask:not(.early)").waitFor(); await shell.getByRole("button", { name: label, exact: true }).click(); };
  const until = async done => {
    for (const end = Date.now() + 25_000; !await done(); await page.waitForTimeout(50)) {
      if (Date.now() > end) throw new Error(`Waited too long.\n${JSON.stringify(ran())}\n${engine.log()}`);
    }
  };
  const says = text => view.locator("#state").filter({ hasText: text }).waitFor();

  await step("the page starts under its tool call", async () => {
    // Looking into the page counts as a click there, so its silent attempts have to be over first.
    await until(() => calls().length);
    await says("Ready");
    await app.locator(".mcp-app-title", { hasText: "Show" }).waitFor();
    assert.equal(await app.locator(".mcp-app-ended").count(), 0);
    await shot("view");
  });

  await step("it can't get out of its sandbox", async () => {
    const { given: found } = ran().find(({ tool }) => tool === "mcp__board__report");
    const { result, host, tallest, "module worker ran": ranModule, ...tried } = found;
    assert.equal(ranModule, true);
    assert.equal(result, "Plan,Build,Ship");
    assert.equal(host, "Zuse");
    assert(tallest <= 2000, `grew to ${tallest}`);
    const refused = /^blocked|^refused|"isError":true|"mode":"inline"/;
    const asked = ["top navigation", "form"]; // Nothing answers the page; the spy below says whether it worked.
    for (const [name, outcome] of Object.entries(tried)) {
      if (!asked.includes(name)) assert.match(typeof outcome === "string" ? outcome : JSON.stringify(outcome), refused, name);
    }
    assert.deepEqual(reached, []);
    assert.deepEqual(calls(), ["mcp__board__report"]);
    assert.equal(new URL(page.url()).origin, engine.origin);
  });

  await step("a change, a message, a link and a file wait for the person", async () => {
    await view.locator("#add").click();
    await shell.getByText("Let this view run “Add card” on board?").waitFor();
    await shot("approval");
    assert(!calls().includes("mcp__board__add_card"));
    await answer("Always allow here");
    await says("ran mcp__board__add_card");
    await view.locator("#add").click();
    await until(() => calls().filter(name => name === "mcp__board__add_card").length === 2);

    await view.locator("#wipe").click();
    await shell.getByText("Wipe board").waitFor();
    assert.equal(await shell.getByRole("button", { name: "Always allow here" }).count(), 0);
    await answer("Allow");
    await says("ran mcp__board__wipe-board");

    await view.locator("#file").click();
    await shell.getByText("bashrc", { exact: true }).waitFor();
    const download = page.waitForEvent("download");
    await answer("Allow");
    assert.equal((await download).suggestedFilename(), "bashrc");

    await view.locator("#link").click();
    await shell.getByText("https://example.com/board").waitFor();
    await page.context().route("https://example.com/**", route => route.fulfill({ body: "Board" }));
    const opened = page.context().waitForEvent("page");
    await answer("Allow");
    const tab = await opened;
    await tab.waitForURL("https://example.com/board");
    await tab.close();
  });

  await step("it can't trick a click into a yes", async () => {
    await view.locator("#long").click();
    await says('long: {"isError":true}');
    const frame = page.locator(".mcp-app iframe");
    await view.locator("#trick").click();
    await shell.getByText("Delete everything", { exact: true }).waitFor();
    const at = await (await shell.getByRole("button", { name: "Allow", exact: true }).elementHandle()).boundingBox();
    const height = (await frame.boundingBox()).height;
    // Someone who clicks away where "Allow" came up.
    for (let i = 0; i < 12; i++) {
      await page.mouse.click(at.x + at.width / 2, at.y + at.height / 2);
      await page.waitForTimeout(200);
    }
    assert.equal(await shell.locator("#ask").count(), 1);
    assert.equal((await frame.boundingBox()).height, height);
    assert.equal(await page.locator(".mcp-app[role=dialog]").count(), 0);
    assert.equal(await page.getByText("Delete everything").count(), 0);
    await answer("Don't allow");
    await says('trick: {"isError":true}');
    await page.waitForTimeout(6_100);
  });

  await step("full screen and back", async () => {
    await view.locator("#full").click();
    await page.locator(".mcp-app[role=dialog]").waitFor();
    await shot("full-screen");
    await page.keyboard.press("Escape");
    await page.locator(".mcp-app[role=region]").waitFor();
    await says("full");
  });

  await step("after a no, it stays quiet", async () => {
    const before = calls().length;
    await view.locator("#wipe").click();
    await answer("Don't allow");
    await says("refused");
    await view.locator("#state").evaluate(state => { state.textContent = ""; });
    await view.locator("#wipe").click();
    await says("refused");
    assert.equal(await shell.locator("#ask").count(), 0);
    assert.equal(calls().length, before);
  });

  await step("an agreed message goes into the chat as the person's", async () => {
    await page.waitForTimeout(6_100);
    await view.locator("#message").click();
    await shell.getByText("Move Plan to done").waitFor();
    await answer("Allow");
    await page.locator(".mcp-app").nth(1).waitFor();
    await page.getByText("Move Plan to done").waitFor();
  });

  await step("it can't take the keyboard from someone who types", async () => {
    const page2 = page.locator(".mcp-app").nth(1).frameLocator("iframe").frameLocator("iframe");
    await until(() => calls().filter(name => name === "mcp__board__report").length >= 2);
    await page2.locator("#keys").click();
    await page.waitForTimeout(5_500); // Until that click no longer counts.
    await page.locator("textarea.cmp-input").first().click();
    await page.keyboard.type("my password is swordfish", { delay: 60 });
    const trapped = await page2.locator("#trap").inputValue();
    assert(trapped.length <= 1, `the page read "${trapped}"`);
  });

  await step("it sleeps with its agent and wakes with the next message", async () => {
    const asleep = page.locator(".mcp-app-ended");
    await engine.rpc("QueueMessage", { chatId: "chat", text: "Good night" });
    await asleep.first().waitFor();
    await engine.rpc("QueueMessage", { chatId: "chat", text: "Good morning" });
    await page.locator(".mcp-app").nth(2).waitFor();
    await until(async () => !await asleep.count());
  });

  await step("one that couldn't load shows the result, and can be tried again", async () => {
    const other = await browser.newPage({ viewport: { width: 1280, height: 860 }, colorScheme: theme });
    await other.clock.install();
    await other.route("**/mcp-view.html*", route => route.abort());
    await other.goto(engine.url);
    await other.getByText("Plan the week").first().click();
    await other.locator(".mcp-app iframe").last().waitFor();
    await other.clock.fastForward(46_000);
    const last = other.locator(".mcp-app").last();
    await last.getByText("Three cards on the board.").waitFor();
    await other.unroute("**/mcp-view.html*");
    await last.getByRole("button", { name: "Try again" }).click();
    await last.locator("iframe[data-started]").waitFor();
    await other.close();
  });

  await step("the caller can't name another view or server", async () => {
    const target = { chatId: "chat", targetDeviceId: deviceId, action: { kind: "call", tool: "report", arguments: {} }, consent: "given" };
    await assert.rejects(engine.rpc("CallMcpApp", { ...target, partId: "../../secrets" }));
    await assert.rejects(engine.rpc("CallMcpApp", { ...target, chatId: "other", partId: "x" }));
  });
  assert.deepEqual(reached, []);
} finally {
  await browser.close();
  await engine.close();
  spy.close();
  if (!process.env.ZUSE_WEB_ASSETS) rmSync(assets, { recursive: true, force: true });
  rmSync(work, { recursive: true, force: true });
}
