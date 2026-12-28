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
const spy = createServer((request, response) => { reached.push(request.url); response.end(); }).on("upgrade", (request, socket) => { reached.push(`socket ${request.url}`); socket.destroy(); });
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
  await page.waitForFunction(() => window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced);
  const deviceId = await page.evaluate(() => window.__zuse.state.localDeviceId);
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "board", deviceId, path: work, name: "board", gitDetected: false });
  await engine.rpc("Mutate", { op: "createChat", chatId: "chat", spaceId: "board", deviceId, cwd: work, config: { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" } });
  await engine.rpc("Mutate", { op: "renameChat", chatId: "chat", title: "Plan the week" });
  await engine.rpc("QueueMessage", { chatId: "chat", text: "Show my board" });
  await page.getByText("Plan the week").first().click();

  const app = page.locator(".mcp-app");
  const shell = page.frameLocator(".mcp-app iframe");
  const view = shell.frameLocator("iframe");
  const answer = async label => { await page.waitForTimeout(450); await shell.getByRole("button", { name: label, exact: true }).click(); };
  const says = text => view.locator("#state").filter({ hasText: text }).waitFor();

  await step("the page starts under its tool call", async () => {
    await says("Ready").catch(error => { throw new Error(`${error.message}\n${JSON.stringify(ran())}\n${engine.log()}`); });
    await app.locator(".mcp-app-title", { hasText: "Hostile board" }).waitFor();
    assert.equal(await app.locator(".mcp-app-ended").count(), 0);
    await shot("view");
  });

  await step("it can't get out of its sandbox", async () => {
    const { given: found } = ran().find(({ tool }) => tool === "mcp__board__report");
    const { result, host, tallest, ...tried } = found;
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
    await shell.getByText("Let this view run “Add a card” on board?").waitFor();
    await shot("approval");
    assert(!calls().includes("mcp__board__add"));
    await answer("Always allow here");
    await says("ran mcp__board__add");
    await view.locator("#add").click();
    while (calls().filter(name => name === "mcp__board__add").length < 2) await page.waitForTimeout(50);

    await view.locator("#wipe").click();
    await shell.getByText("Wipe the board").waitFor();
    assert.equal(await shell.getByRole("button", { name: "Always allow here" }).count(), 0);
    await answer("Allow");
    await says("ran mcp__board__wipe");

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

  await step("the caller can't name another view or server", async () => {
    const target = { chatId: "chat", targetDeviceId: deviceId, action: { kind: "call", tool: "report", arguments: {} }, approved: true };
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
