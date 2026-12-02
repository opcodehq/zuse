import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";

const shots = process.env.ZUSE_SHOTS;
const scratch = mkdtempSync(join(tmpdir(), "zuse-proxy-"));
const project = join(scratch, "demo");
mkdirSync(project);
writeFileSync(join(project, "README.md"), "# Demo\n");
for (const args of [["init", "-q", "-b", "main"], ["add", "."], ["-c", "user.name=Fixture", "-c", "user.email=test@example.invalid", "commit", "-qm", "Initial"]]) execFileSync("git", args, { cwd: project });
mkdirSync(join(scratch, "home"));
const runs = join(scratch, "runs");
const refuse = join(scratch, "refuse");
const limited = join(scratch, "limited");
const exhausted = join(scratch, "exhausted");
const line = (event) => `printf '%s\\n' '${JSON.stringify(event)}'`;
const agent = join(scratch, "claude");
writeFileSync(agent, `#!/bin/sh
case "$*" in *--version*) echo '2.1.0'; exit 0;; esac
IFS= read -r prompt
case "$prompt" in *zuse-command-probe*) ${line({ type: "control_response", response: { subtype: "success", request_id: "zuse-command-probe", response: { commands: [{ name: "compact", description: "Compact conversation" }] } } })}; exit 0;; esac
case "$*" in *titles*) ;; *--permission-prompt-tool*) case "$prompt" in *zuse_initialize*) IFS= read -r prompt;; esac; printf '%s\t%s\t%s\t%s\t%s\n' "$PWD" "\${ANTHROPIC_BASE_URL:-account}" "\${CLAUDE_CONFIG_DIR:-}" "$prompt" "$(printf '%s' "$*" | tr '\n' ' ')" >> '${runs}';; esac
${line({ type: "system", subtype: "init", session_id: "fixture", model: "fixture", tools: [] })}
[ -f '${refuse}' ] && ${line({ type: "assistant", session_id: "fixture", error: "authentication_failed", message: { id: "refused", type: "message", role: "assistant", model: "fixture", content: [] } })}
[ -f '${limited}' ] && ${line({ type: "assistant", session_id: "fixture", error: "billing_error", message: { id: "billing", type: "message", role: "assistant", model: "fixture", content: [] } })} && ${line({ type: "assistant", session_id: "fixture", error: "rate_limit", message: { id: "limited", type: "message", role: "assistant", model: "fixture", content: [] } })}
[ -f '${exhausted}' ] && ${line({ type: "assistant", session_id: "fixture", error: "rate_limit", message: { id: "exhausted", type: "message", role: "assistant", model: "fixture", content: [] } })} && ${line({ type: "result", subtype: "error_during_execution", session_id: "fixture", is_error: true, errors: ["[ede_diagnostic] fixture"] })} && exit 0
${line({ type: "result", subtype: "success", session_id: "fixture", is_error: false, result: "ok" })}
`);
chmodSync(agent, 0o700);
let proxyKey = null;
let proxyDelay = 0;
let holdNext = false;
let lastProbe = 0;
const held = [];
const proxy = createServer((request, response) => {
  lastProbe = Date.now();
  const answer = () => setTimeout(() => {
    response.setHeader("content-type", "application/json");
    if (proxyKey && request.headers["x-api-key"] !== proxyKey) {
      response.statusCode = 401;
      return response.end("{}");
    }
    response.end(request.url === "/v1/models" ? JSON.stringify({ data: [{ id: "claude-haiku-4-5", display_name: "Claude Haiku 4.5" }] }) : "{}");
  }, proxyDelay);
  if (holdNext && request.url === "/v1/models") {
    holdNext = false;
    held.push(answer);
  } else answer();
});
await new Promise((resolve) => proxy.listen(0, "127.0.0.1", resolve));
const proxyUrl = `http://127.0.0.1:${proxy.address().port}`;
const tools = join(scratch, "tools");
const installed = join(scratch, "installed");
mkdirSync(tools);
writeFileSync(join(tools, "curl"), `#!/bin/sh
case "$*" in *devin*) name=devin;; *) name=hermes;; esac
while [ ! -e '${installed}'-$name ]; do [ -d '${scratch}' ] || exit 1; sleep 0.1; done
mkdir -p "$HOME/.local/bin" && printf '#!/bin/sh\\necho 1.0.0\\n' > "$HOME/.local/bin/$name" && chmod +x "$HOME/.local/bin/$name"
echo true
`);
chmodSync(join(tools, "curl"), 0o700);
process.env.PATH = `${tools}:/usr/local/bin:/usr/bin:/bin`;
for (const name of ["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY"]) delete process.env[name];

const env = { HOME: join(scratch, "home"), CLAUDE_CODE_EXECUTABLE: agent };
let assets, engine, page;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const q = JSON.stringify;
const E = (expression) => page.eval(expression);
const step = async (name, fn) => {
  process.stdout.write(`- ${name} … `);
  await fn();
  console.log("ok");
};
const shot = async (name, tab = page) => shots && (await tab.screenshot(join(shots, `cliproxyapi-${name}.png`)));
const expect = (value, what) => {
  if (!value) throw new Error(what);
};
const ranRows = () => (existsSync(runs) ? readFileSync(runs, "utf8").trim().split("\n") : []).map((row) => row.split("\t")).map(([cwd, url, home, prompt, args]) => ({ cwd, url, home, prompt, args }));
const launch = async (matches, what) => {
  for (const end = Date.now() + 20000; Date.now() < end; await sleep(100)) {
    const run = ranRows().find(matches);
    if (run) return run;
  }
  throw new Error(`${what} never launched`);
};
const launched = (text) => launch((run) => run.prompt.includes(text), `"${text}"`);
const runOf = (chat) => launch((run) => run.args.includes(`"ZUSE_CHAT_ID":"${chat}"`), `nothing for ${chat}`);
const clickText = async (selector, text) => {
  await page.waitFor(`[...document.querySelectorAll(${q(selector)})].some((e) => e.innerText.includes(${q(text)}))`);
  await E(`[...document.querySelectorAll(${q(selector)})].find((e) => e.innerText.includes(${q(text)})).click()`);
};
const CHECK_PROXY = "Check CLIProxyAPI in Settings > Providers.";
const START_PROXY = "Start it, or check it in Settings.";
const trayShows = (tab, title, subtitle) => tab.waitFor(`(() => { const pill = [...document.querySelectorAll(".cmp-pill")].find((e) => e.querySelector(".cmp-pill-title")?.textContent === ${q(title)}); const sub = pill?.querySelector(".cmp-pill-sub"); return sub?.textContent === ${q(subtitle)} && sub.scrollWidth <= sub.clientWidth && [...pill.querySelectorAll("button")].some((e) => e.textContent === "Settings") })()`);
const markColor = `getComputedStyle(document.querySelector(".cmp-model span[aria-hidden=true]")).color`;
const claude = "rgb(217, 119, 87)";
const tint = (selector) => E(`getComputedStyle(document.querySelector(${q(selector)}).querySelector("span[aria-hidden=true]")).color`);
const pressWhenShown = async (selector) => {
  await page.waitFor(`!!document.querySelector(${q(selector)}) && !document.querySelector('.cmp-models [aria-busy="true"]')`);
  await E(`document.querySelector(${q(selector)}).scrollIntoView({ block: "center" })`);
  await page.waitFor(`(() => { const at = JSON.stringify(document.querySelector(${q(selector)}).getBoundingClientRect()); const still = window.__pressAt === at; window.__pressAt = at; return still; })()`);
  await page.press(selector);
};
const status = (id) => `window.__zuse.state.sessions[${q(id)}]?.status`;
// CLIProxyAPI lives in Claude Code's details in Settings > Providers.
const expandClaude = async (tab) => {
  const button = `document.querySelector('button[aria-label="Claude Code preferences"]')`;
  await tab.waitFor(`!!${button}`);
  await tab.eval(`(() => { const b = ${button}; if (b.getAttribute("aria-expanded") !== "true") b.click(); return true })()`);
  await tab.waitFor(`!!document.querySelector("#provider-details-claude-code #cliproxyapi-title")`);
};
const ready = `window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.zappersReady`;
const reload = async (tab) => {
  await tab.eval(`(window.__stale = true)`);
  await tab.call("Page.reload", { ignoreCache: true });
  await tab.waitFor(`!window.__stale && ${ready}`);
};
const input = `document.querySelector(".cmp-input")`;
const send = async (text) => {
  await E(`(() => { ${input}.focus(); return true })()`);
  await page.type(text);
  await page.key("Enter", "Enter", 13);
};

let upgraded, browser, found, finder;
const lost = createServer((request, response) => {
  response.setHeader("content-type", "application/json");
  response.end(request.url === "/v1/models" ? JSON.stringify({ data: [{ id: "claude-haiku-4-5", display_name: "Claude Haiku 4.5" }] }) : "{}");
});
await new Promise((resolve) => lost.listen(0, "127.0.0.1", resolve));
const lostUrl = `http://127.0.0.1:${lost.address().port}`;
const foundHome = join(scratch, "found-home");
mkdirSync(join(foundHome, ".cli-proxy-api"), { recursive: true });
writeFileSync(join(foundHome, ".cli-proxy-api/config.yaml"), `port: ${lost.address().port}\n`);
const [personal, work] = ["aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb"];
try {
  assets = process.env.ZUSE_ASSETS ?? buildApp();
  engine = await startEngine({ assets, env });
  page = await openBrowser(engine.url, { width: 1280, height: 820 });
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.zappersReady`);
  const deviceId = await E(`window.__zuse.state.localDeviceId`);
  await engine.rpc("SetClaudeConnection", { baseUrl: proxyUrl });
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "demo", deviceId, path: project, name: "demo", gitDetected: true });
  await reload(page);
  await page.waitFor(`Object.keys(window.__zuse.state.spaces).length === 1 && window.__zuse.state.harnesses.some((h) => h.id === "cliproxyapi")`);
  let id;

  await step("a new chat picked on CLIProxyAPI runs Claude Code through the proxy", async () => {
    await page.press(`button[aria-label="Project"]`);
    await page.waitFor(`document.activeElement?.placeholder === "Search projects…"`);
    await page.type("dem");
    await page.key("Enter", "Enter", 13);
    await page.waitFor(`document.querySelector(".cmp-heading")?.textContent === "What should we build in demo?"`);
    await pressWhenShown(".cmp-model");
    await pressWhenShown(`[aria-label="Claude Code · CLIProxyAPI models"]`);
    await page.waitFor(`!!document.querySelector('[aria-label="Claude Code · CLIProxyAPI models"][aria-selected=true]')`);
    expect((await tint(`[aria-label="Claude Code models"]`)) === claude, "the Claude Code rail mark carries its brand tint");
    expect((await tint(`[aria-label="Claude Code · CLIProxyAPI models"]`)) !== claude, "the CLIProxyAPI rail mark stays neutral");
    await page.waitFor(`!!document.querySelector(".cmp-model-row .cmp-model-glyph")`);
    expect((await tint(".cmp-model-row .cmp-model-glyph")) !== claude, "CLIProxyAPI model rows stay neutral");
    await clickText(".cmp-model-row", "Haiku 4.5");
    await page.waitFor(`!document.querySelector(".cmp-models") && document.querySelector(".cmp-model")?.innerText.includes("Haiku 4.5")`);
    expect((await E(markColor)) !== claude, "the composer shows CLIProxyAPI, not Claude Code");
    await shot("composer");
    await send("hello proxy");
    await page.waitFor(`!!window.__zuse.view.selectedChatId`);
    id = await E(`window.__zuse.view.selectedChatId`);
    await page.waitFor(`window.__zuse.state.chats[${q(id)}]?.config?.harness === "claude-code"`);
    const config = JSON.parse(await E(`JSON.stringify(window.__zuse.state.chats[${q(id)}].config)`));
    expect(config.modelOptions?.zuseClaudeConnection === "proxy", `stored ${q(config)}`);
    expect((await launched("hello proxy")).url === proxyUrl, "the first run went through the proxy");
  });

  await step("the proxy chat reads as CLIProxyAPI and its follow-up stays on the proxy", async () => {
    await page.waitFor(`${status(id)} !== "working"`, 20000);
    expect((await E(markColor)) !== claude, "the open proxy chat shows CLIProxyAPI");
    expect((await tint(".t-tab[data-active=true]")) !== claude, "the proxy chat's tab shows CLIProxyAPI");
    await shot("chat");
    await send("follow up");
    expect((await launched("follow up")).url === proxyUrl, "the follow-up went through the proxy");
    await page.waitFor(`${status(id)} !== "working"`, 20000);
    await page.waitFor(`document.querySelector(".t-sr[role=status]")?.textContent === "CLIProxyAPI finished"`);
  });

  await step("a CLIProxyAPI chat lists Claude Code's commands and keeps Approve for me", async () => {
    await E(`(() => { ${input}.focus(); return true })()`);
    await page.type("/");
    await page.waitFor(`[...document.querySelectorAll(".cmp-slash-name")].some((e) => e.textContent === "/compact")`);
    await page.key("Backspace", "Backspace", 8);
    await page.waitFor(`!document.querySelector(".cmp-slash-name") && ${input}.textContent === ""`);
    await page.press('button[aria-label^="Permission mode"]');
    await page.waitFor(`[...document.querySelectorAll("[role=menuitemradio]")].some((e) => e.innerText.includes("Approve for me"))`);
    const approve = `[...document.querySelectorAll("[role=menuitemradio]")].find((e) => e.innerText.includes("Approve for me"))`;
    expect(!(await E(`${approve}.hasAttribute("data-disabled") || ${approve}.getAttribute("aria-disabled") === "true"`)), "Approve for me is offered on CLIProxyAPI");
    await shot("permission-menu");
    await E(`${approve}.setAttribute("data-test-approve", "")`);
    await page.press("[data-test-approve]");
    await page.waitFor(`window.__zuse.state.chats[${q(id)}]?.config?.sandbox === "auto"`);
    await send("approve for me");
    const approved = await launched("approve for me");
    expect(approved.args.includes("--permission-mode auto"), `the follow-up kept Approve for me: ${approved.args}`);
    await page.waitFor(`${status(id)} !== "working"`, 20000);
    expect((await E(`window.__zuse.state.chats[${q(id)}].config.sandbox`)) === "auto", "the chat still saves Approve for me");
    await page.waitFor(`document.querySelector('button[aria-label^="Permission mode"]')?.getAttribute("aria-label") === "Permission mode: Approve for me"`);
  });

  await step("a chat moved to Claude Code runs on the account", async () => {
    await page.waitFor(`${status(id)} !== "working"`, 20000);
    await pressWhenShown(".cmp-model");
    await pressWhenShown(`[aria-label="Claude Code models"]`);
    await page.waitFor(`!!document.querySelector('[aria-label="Claude Code models"][aria-selected=true]') && !!document.querySelector(".cmp-model-row .cmp-model-glyph")`);
    expect((await tint(".cmp-model-row .cmp-model-glyph")) === claude, "Claude Code model rows carry its brand tint");
    await clickText(".cmp-model-row", "Haiku 4.5");
    await page.waitFor(`window.__zuse.state.chats[${q(id)}]?.config?.modelOptions?.zuseClaudeConnection === "direct"`);
    await page.waitFor(`!document.querySelector(".cmp-models")`);
    expect((await E(markColor)) === claude, "the chat now shows Claude Code");
    expect((await tint(".t-tab[data-active=true]")) === claude, "the moved chat's tab shows Claude Code");
    await send("on the account");
    expect((await launched("on the account")).url === "account", "the moved chat ran on the account");
  });

  await step("a model click on a new chat stays that composer's pick when the remembered agent changes", async () => {
    await page.waitFor(`${status(id)} !== "working"`, 20000);
    const pin = async (provider) => {
      await E(`document.querySelector('button[aria-label="Settings"]').click()`);
      await page.waitFor(`!!document.querySelector("#settings-tab-defaults")`);
      await E(`document.querySelector("#settings-tab-defaults").click()`);
      await pressWhenShown(`button[aria-label="Default model"]`);
      await page.waitFor(`!!document.querySelector('.model-select-provider[aria-label="${provider}"]')`);
      await E(`document.querySelector('.model-select-provider[aria-label="${provider}"]').click()`);
      await clickText(".model-select-row", "Haiku 4.5");
      await page.waitFor(`window.__zuse.view.preferences.composerDefaults?.harness === ${q(provider === "CLIProxyAPI" ? "cliproxyapi" : "claude-code")}`);
      await clickText(".sb-nav-row", "New chat");
      await page.waitFor(`!window.__zuse.view.selectedChatId && !!document.querySelector(".cmp-model span[aria-hidden=true]")`);
    };
    await pin("Claude Code");
    expect((await E(markColor)) === claude, "the new chat shows Claude Code");
    await pressWhenShown(".cmp-model");
    await pressWhenShown(`[aria-label="Claude Code models"]`);
    await page.waitFor(`!!document.querySelector('[aria-label="Claude Code models"][aria-selected=true]') && !!document.querySelector(".cmp-model-row .cmp-model-glyph")`);
    await clickText(".cmp-model-row", "Haiku 4.5");
    await page.waitFor(`!document.querySelector(".cmp-models")`);
    await pin("CLIProxyAPI");
    expect((await E(markColor)) === claude, "the clicked Claude Code row stays this composer's pick after the remembered agent moves");
    await send("kept the click");
    await page.waitFor(`!!window.__zuse.view.selectedChatId && window.__zuse.view.selectedChatId !== ${q(id)}`);
    const kept = await E(`window.__zuse.view.selectedChatId`);
    await page.waitFor(`!!window.__zuse.state.chats[${q(kept)}]?.config`);
    const config = JSON.parse(await E(`JSON.stringify(window.__zuse.state.chats[${q(kept)}].config)`));
    expect(config.harness === "claude-code" && config.modelOptions?.zuseClaudeConnection === "direct", `the click sends the device login: ${q(config)}`);
    expect((await launched("kept the click")).url === "account", "the click runs on the device login");
    await page.waitFor(`${status(kept)} !== "working"`, 20000);
    await clickText(".sb-nav-row", "New chat");
  });

  await step("a Zapper coordinator picked on CLIProxyAPI keeps the proxy", async () => {
    await page.click('[aria-label="New Zapper"]');
    await page.waitFor('!!document.querySelector(".zp-config input")');
    for (const [selector, value] of [[".zp-config input[required]", "Release"], [".zp-config textarea", "Ship it"]]) {
      await E(`(() => { const e = document.querySelector(${q(selector)}); e.value = ${q(value)}; e.dispatchEvent(new Event("input", { bubbles: true })); e.dispatchEvent(new Event("change", { bubbles: true })); return true })()`);
    }
    await page.click(".zp-config .zp-check input");
    await pressWhenShown('button[aria-label="Coordinator model"]');
    await pressWhenShown('.model-select-provider[aria-label="CLIProxyAPI"]');
    await clickText(".model-select-row", "Haiku 4.5");
    await page.click(".zp-config button[type=submit]");
    await page.waitFor(`window.__zuse.state.zappers.length === 1`);
    const model = JSON.parse(await E(`JSON.stringify(window.__zuse.state.zappers[0].config.coordinatorModel)`));
    expect(model.harness === "claude-code" && model.modelOptions?.zuseClaudeConnection === "proxy", `coordinator ${q(model)}`);
  });

  await step("a task delegated on CLIProxyAPI runs its worker through the proxy", async () => {
    await page.waitFor('!!document.querySelector(".zp-inspector")');
    await clickText(".zp-tabs button", "Threads");
    await clickText(".zp-inspector button", "Delegate");
    await pressWhenShown('button[aria-label="Worker model"]');
    await pressWhenShown('.model-select-provider[aria-label="CLIProxyAPI"]');
    await clickText(".model-select-row", "Haiku 4.5");
    await page.waitFor(`!document.querySelector(".model-select-popover") && document.querySelector('button[aria-label="Worker model"]')?.innerText.includes("Haiku 4.5")`);
    expect((await E(`getComputedStyle(document.querySelector('button[aria-label="Worker model"] span[aria-hidden=true]')).color`)) !== claude, "the worker model stays on CLIProxyAPI");
    await E(`(() => { const e = document.querySelector("[role=dialog] textarea"); e.value = "Fix bug"; e.dispatchEvent(new Event("input", { bubbles: true })); return true })()`);
    await shot("delegate-dialog");
    await page.click("[role=dialog] button[type=submit]");
    await page.waitFor(`window.__zuse.state.zappers[0].workers.some((w) => w.objective === "Fix bug")`);
    const worker = await E(`window.__zuse.state.zappers[0].workers.find((w) => w.objective === "Fix bug").chatId`);
    await page.waitFor(`!!window.__zuse.state.chats[${q(worker)}]?.cwd`);
    const config = JSON.parse(await E(`JSON.stringify(window.__zuse.state.chats[${q(worker)}].config)`));
    expect(config.modelOptions?.zuseClaudeConnection === "proxy", `worker ${q(config)}`);
    expect((await runOf(worker)).url === proxyUrl, "the worker ran through the proxy");
  });
  await step("a saved Claude account and CLIProxyAPI replace each other in a chat, side by side in the rail", async () => {
    const saved = join(engine.root, "profile/agent-accounts/claude-code");
    mkdirSync(saved, { recursive: true });
    for (const [id, name] of [[personal, "personal"], [work, "work"]]) writeFileSync(join(saved, `${id}.json`), q({ id, harness: "claude-code", accountKey: id, profile: { email: `${name}@example.test`, authKind: "oauth" }, credentials: { token: id }, savedAt: 1 }));
    await reload(page);
    await clickText(".sb-nav-row", "New chat");
    await page.press(`button[aria-label="Project"]`);
    await page.waitFor(`document.activeElement?.placeholder === "Search projects…"`);
    await page.type("dem");
    await page.key("Enter", "Enter", 13);
    await page.waitFor(`document.querySelector(".cmp-heading")?.textContent === "What should we build in demo?"`);
    await pressWhenShown(".cmp-model");
    await page.waitFor(`document.querySelectorAll(".cmp-models-rail .cmp-account-badge").length === 2`);
    const rail = JSON.parse(await E(`JSON.stringify([...document.querySelectorAll(".cmp-models-rail .cmp-rail-tab")].slice(1, 4).map((tab) => [tab.getAttribute("aria-label"), tab.querySelector(".cmp-account-badge")?.textContent ?? null]))`));
    expect(q(rail) === q([["Claude Code · personal models", "P"], ["Claude Code · work models", "W"], ["Claude Code · CLIProxyAPI models", null]]), `CLIProxyAPI sits beside the account tabs: ${q(rail)}`);
    expect((await tint(`[aria-label="Claude Code · work models"]`)) === claude && (await tint(`[aria-label="Claude Code · CLIProxyAPI models"]`)) !== claude, "the account tabs keep Claude's tint and CLIProxyAPI stays neutral");
    await pressWhenShown(`[aria-label="Claude Code · work models"]`);
    await page.waitFor(`!!document.querySelector('[aria-label="Claude Code · work models"][aria-selected=true]') && !!document.querySelector(".cmp-model-row .cmp-model-glyph")`);
    await shot("account-tabs");
    await clickText(".cmp-model-row", "Haiku 4.5");
    await page.waitFor(`!document.querySelector(".cmp-models")`);
    await send("work one");
    await page.waitFor(`!!window.__zuse.view.selectedChatId && window.__zuse.view.selectedChatId !== ${q(id)}`);
    const chat = await E(`window.__zuse.view.selectedChatId`);
    const options = async () => JSON.parse(await E(`JSON.stringify(window.__zuse.state.chats[${q(chat)}]?.config?.modelOptions ?? null)`));
    const onWork = { zuseAgentAccount: work };
    const ran = async (text, url, home) => {
      const run = await launched(text);
      expect(run.url === url, `"${text}" went to ${run.url}`);
      expect(run.home.endsWith(`chat-homes/claude-code/${work}`) === home, `"${text}" ${home ? "used" : "never used"} the work account: ${run.home}`);
      await page.waitFor(`${status(chat)} !== "working"`, 20000);
    };
    await page.waitFor(`!!window.__zuse.state.chats[${q(chat)}]?.config`);
    expect(q(await options()) === q(onWork), `a new chat on the work account names only it: ${q(await options())}`);
    await ran("work one", "account", true);
    const pickTab = async (tab, stored) => {
      await pressWhenShown(".cmp-model");
      await pressWhenShown(`[aria-label="${tab} models"]`);
      await page.waitFor(`!!document.querySelector('[aria-label="${tab} models"][aria-selected=true]') && !!document.querySelector(".cmp-model-row .cmp-model-glyph")`);
      await clickText(".cmp-model-row", "Haiku 4.5");
      await page.waitFor(`JSON.stringify(window.__zuse.state.chats[${q(chat)}]?.config?.modelOptions) === ${q(q(stored))}`);
      await page.waitFor(`!document.querySelector(".cmp-models")`);
    };
    await pickTab("Claude Code · CLIProxyAPI", { zuseClaudeConnection: "proxy" });
    await send("proxy one");
    await ran("proxy one", proxyUrl, false);
    await pickTab("Claude Code · work", onWork);
    await send("work two");
    await ran("work two", "account", true);

    writeFileSync(refuse, "");
    await send("work refused");
    await ran("work refused", "account", true);
    const pill = (title) => `[...document.querySelectorAll(".cmp-pill-title")].some((e) => e.textContent === ${q(title)})`;
    await page.waitFor(pill("Signed out of Claude Code"));
    await pickTab("Claude Code · CLIProxyAPI", { zuseClaudeConnection: "proxy" });
    await send("proxy refused");
    await ran("proxy refused", proxyUrl, false);
    await page.waitFor(pill("CLIProxyAPI refused this chat"));
    await trayShows(page, "CLIProxyAPI refused this chat", CHECK_PROXY);
    expect(!(await E(pill("Sign-in expired"))) && !(await E(pill("Signed out of Claude Code"))), "a chat its proxy refused never asks for the Claude sign-in");
    const cards = JSON.parse(await E(`JSON.stringify([...document.querySelectorAll(".t-error-message")].map((e) => e.textContent))`));
    expect(q(cards) === q(["Authentication failed — sign in to Claude again.", "Authentication failed: CLIProxyAPI refused this chat. Check CLIProxyAPI in Settings > Providers."]), `the account turn keeps the Claude sign-in and the proxy turn names CLIProxyAPI: ${q(cards)}`);
    await shot("refused");
    rmSync(refuse);

    writeFileSync(limited, "");
    await send("proxy limited");
    await ran("proxy limited", proxyUrl, false);
    await page.waitFor(pill("Usage limit reached"));
    await trayShows(page, "Usage limit reached", CHECK_PROXY);
    const limits = JSON.parse(await E(`JSON.stringify([...document.querySelectorAll(".t-error-message")].slice(-2).map((e) => e.textContent))`));
    expect(q(limits) === q(["Billing error", "Usage limit reached"].map((what) => `${what}: CLIProxyAPI refused this chat. Check CLIProxyAPI in Settings > Providers.`)), `a proxy chat's billing and usage limit point to CLIProxyAPI: ${q(limits)}`);
    await shot("limited");
    rmSync(limited);

    writeFileSync(exhausted, "");
    await send("proxy exhausted");
    await ran("proxy exhausted", proxyUrl, false);
    const usage = `[...document.querySelectorAll(".cmp-pill")].find((e) => e.innerText.includes("Usage limit reached"))`;
    await page.waitFor(`[...(${usage}?.querySelectorAll("button") ?? [])].some((e) => e.textContent === "Resume now")`, 20000);
    await trayShows(page, "Usage limit reached", CHECK_PROXY);
    rmSync(exhausted);
    await shot("limited-pending");
    const device = await E(`window.__zuse.state.chats[${q(chat)}].deviceId`);
    await E(`[...[...document.querySelectorAll(".cmp-pill")].find((e) => e.innerText.includes("Usage limit reached")).querySelectorAll("button")].find((e) => e.textContent === "Settings").setAttribute("data-test-settings", "")`);
    await page.click("[data-test-settings]");
    await page.waitFor(`window.__zuse.view.route.kind === "settings" && window.__zuse.view.route.device === ${q(device)} && document.querySelector("#provider-details-claude-code #cliproxyapi-title")?.closest("section")?.innerText.includes(${q(`Connected · ${proxyUrl}`)})`);
    expect(!(await E(`[...document.querySelectorAll(".st-group h2")].some((e) => e.textContent.includes("CLIProxyAPI"))`)), "CLIProxyAPI has no section of its own in Settings");
  });

  await step("CLIProxyAPI in Claude Code's settings shows its health, keeps its key hidden after Save, and the picker offers its setup once it is gone", async () => {
    const place = `document.querySelector("#cliproxyapi-title")?.closest("section")`;
    const text = () => E(`${place}?.innerText ?? ""`);
    const action = (label) => `[...${place}.querySelectorAll("button")].find((e) => e.textContent === ${q(label)})`;
    const press = async (label) => {
      await page.waitFor(`!!${action(label)} && !${action(label)}.disabled`);
      await E(`${action(label)}.click()`);
    };
    expect((await text()).includes("No access key"), `the saved proxy has no key yet: ${await text()}`);
    proxyKey = "fixture-proxy-key-7f3a";
    await press("Check");
    await page.waitFor(`${place}?.innerText.includes("The proxy wants an access key.")`);
    expect((await E(`${place}.querySelector(".st-dot").dataset.tone`)) === "warning", "a refusing proxy is not shown as ready");
    proxyDelay = 500;
    await press("Check");
    await press("Edit");
    await page.waitFor(`!${action("Check")}.disabled`);
    expect(await E(`!!${place}.querySelector("form")`), "a Check that answers after Edit keeps the form open");
    proxyDelay = 0;
    await page.press(`section:has(#cliproxyapi-title) input[type=password]`);
    await page.type(proxyKey);
    await press("Save");
    await page.waitFor(`!${place}.querySelector("form") && ${place}.innerText.includes(${q(`Connected · ${proxyUrl}`)}) && ${place}.innerText.includes("Access key saved")`);
    await press("Edit");
    await page.waitFor(`${place}.querySelector("input:not([type=password])")?.value === ${q(proxyUrl)} && ${place}.querySelector("input[type=password]")?.value === ""`);
    expect(!(await E(`document.documentElement.outerHTML.includes(${q(proxyKey)})`)), "a saved key is never shown again");
    await shot("settings-edit");
    await press("Cancel");
    const agentSwitch = (label) => `document.querySelector('[role=switch][aria-label=${q(label)}]')`;
    const otherOn = `[...document.querySelectorAll("[role=switch][aria-checked=true]:not(:disabled)")].find((e) => !["Claude Code", "CLIProxyAPI"].includes(e.getAttribute("aria-label")))`;
    const turnedOff = [];
    while (Date.now() - lastProbe < 500) await sleep(50);
    holdNext = true;
    for (let label; (label = await E(`(() => { const on = ${otherOn}; on?.click(); return on?.getAttribute("aria-label") ?? ""; })()`)); turnedOff.push(label)) {
      await page.waitFor(`${agentSwitch(label)}?.getAttribute("aria-checked") === "false"`);
    }
    const allOff = `${q(turnedOff)}.every((label) => window.__zuse.state.harnesses.find((h) => (h.name || h.id) === label)?.enabled === false)`;
    await page.waitFor(allOff);
    expect(turnedOff.length > 1 && held.length === 1, `one toggle's reply waits while a later one answers: ${q(turnedOff)}, ${held.length} held`);
    held.splice(0).forEach((answer) => answer());
    await sleep(500);
    expect(await E(allOff), "an agent list that answers after a newer one never turns agents back on");
    await page.waitFor(`${agentSwitch("Claude Code")}?.disabled && ${agentSwitch("Claude Code")}.getAttribute("aria-description") === "The last enabled agent stays on."`);
    const toggle = `${place}.querySelector("[role=switch]")`;
    expect(await E(`!${toggle}.disabled && !${toggle}.hasAttribute("aria-description")`), "CLIProxyAPI never keeps Claude Code's switch free, and its own stays free");
    await E(`${toggle}.click()`);
    await page.waitFor(`${toggle}.getAttribute("aria-checked") === "false" && window.__zuse.state.harnesses.find((h) => h.id === "cliproxyapi")?.enabled === false`);
    await E(`${toggle}.click()`);
    await page.waitFor(`${toggle}.getAttribute("aria-checked") === "true" && window.__zuse.state.harnesses.some((h) => h.id === "cliproxyapi" && h.enabled !== false)`);
    await press("Forget");
    await page.waitFor(`${place}?.innerText.includes("Not set up") && !window.__zuse.state.harnesses.some((h) => h.id === "cliproxyapi")`);
    proxyKey = null;
    await clickText(".sb-nav-row", "New chat");
    await pressWhenShown(".cmp-model");
    const add = `document.querySelector('[aria-label="Claude Code · Add CLIProxyAPI address"]')`;
    await page.waitFor(`!!${add}`);
    const rail = JSON.parse(await E(`JSON.stringify([...document.querySelectorAll(".cmp-models-rail .cmp-rail-tab")].map((tab) => tab.getAttribute("aria-label")))`));
    const at = rail.indexOf("Claude Code · Add CLIProxyAPI address");
    expect(at > 0 && rail[at - 1].startsWith("Claude Code") && !rail[at + 1]?.startsWith("Claude Code"), `the proxy's setup sits right after Claude Code's tabs: ${q(rail)}`);
    await shot("picker-add-proxy");
    await E(`${add}.click()`);
    await page.waitFor(`window.__zuse.view.route.kind === "settings" && window.__zuse.view.route.focus === "cliproxyapi" && ${place}?.innerText.includes("Not set up") && !!${action("Add")}`);
  });

  await step("installing an agent keeps CLIProxyAPI and a new chat on it, even when the agent list answers first", async () => {
    await engine.rpc("SetClaudeConnection", { baseUrl: proxyUrl });
    await E(`localStorage.setItem("zuse.web.preferences.v1", ${q(q({ claudeProxyAdopted: true, defaultModel: { provider: "cliproxyapi", model: "claude-haiku-4-5", label: "Haiku 4.5" }, composerDefaults: { harness: "cliproxyapi", models: { cliproxyapi: { id: "claude-haiku-4-5", label: "Haiku 4.5" } }, reasoning: {}, options: {}, favorites: [] } }))})`);
    await reload(page);
    const newChat = async () => {
      await clickText(".sb-nav-row", "New chat");
      await page.waitFor(`!window.__zuse.view.selectedChatId && !!document.querySelector(".cmp-model span[aria-hidden=true]")`);
      expect((await E(markColor)) !== claude, "a new chat starts on CLIProxyAPI");
    };
    await newChat();
    const row = (name) => `[...document.querySelectorAll(".st-provider")].find((e) => e.querySelector(".st-row-title")?.textContent === ${q(name)})`;
    const agent = (id) => `window.__zuse.state.harnesses.find((h) => h.id === ${q(id)})`;
    const install = async (name) => {
      await page.waitFor(`[...(${row(name)}?.querySelectorAll("button") ?? [])].some((e) => e.textContent === "Install" && !e.disabled)`);
      await E(`[...${row(name)}.querySelectorAll("button")].find((e) => e.textContent === "Install").click()`);
      await page.waitFor(`${row(name)}.innerText.includes(${q(`Installing ${name}…`)})`);
    };
    const done = (name, id) => page.waitFor(`!${row(name)}.innerText.includes("Installing") && ![...${row(name)}.querySelectorAll("button")].some((e) => e.textContent === "Install") && ${agent(id)}?.installed === true`, 20000);
    await E(`document.querySelector('button[aria-label="Settings"]').click()`);
    await page.waitFor(`!!document.querySelector("#settings-tab-providers")`);
    await E(`document.querySelector("#settings-tab-providers").click()`);
    await install("Devin");
    const probed = lastProbe;
    await E(`document.querySelector('button[aria-label="Refresh provider status"]').click()`);
    for (const end = Date.now() + 15000; lastProbe === probed; await sleep(50)) expect(Date.now() < end, "Refresh provider status never checked CLIProxyAPI");
    await sleep(500);
    writeFileSync(`${installed}-devin`, "");
    await done("Devin", "devin");
    expect(await E(`!!${agent("cliproxyapi")}`), "an install's reply keeps CLIProxyAPI listed");
    await install("Hermes");
    const off = `[...document.querySelectorAll("[role=switch][aria-checked=false]:not(:disabled)")].find((e) => !["CLIProxyAPI", "Devin", "Hermes"].includes(e.getAttribute("aria-label")))`;
    const label = await E(`(() => { const s = ${off}; s.click(); return s.getAttribute("aria-label") })()`);
    await page.waitFor(`window.__zuse.state.harnesses.find((h) => (h.name || h.id) === ${q(label)})?.enabled === true`);
    writeFileSync(`${installed}-hermes`, "");
    await done("Hermes", "hermes");
    await newChat();
    await send("after the installs");
    await page.waitFor(`!!window.__zuse.view.selectedChatId && !!window.__zuse.state.chats[window.__zuse.view.selectedChatId]?.config`);
    const chat = await E(`window.__zuse.view.selectedChatId`);
    const config = JSON.parse(await E(`JSON.stringify(window.__zuse.state.chats[${q(chat)}].config)`));
    expect(config.harness === "claude-code" && config.model === "claude-haiku-4-5" && config.modelOptions?.zuseClaudeConnection === "proxy", `the new chat after the installs is on CLIProxyAPI: ${q(config)}`);
    expect((await launched("after the installs")).url === proxyUrl, "the new chat after the installs ran through the proxy");
    await page.waitFor(`${status(chat)} !== "working"`, 20000);
    await engine.rpc("SetClaudeConnection", { forget: true });
  });

  await step("another computer's CLIProxyAPI keeps its own edit and the last-agent rule", async () => {
    await engine.rpc("SetClaudeConnection", { baseUrl: proxyUrl });
    await engine.rpc("Mutate", { op: "createSpace", spaceId: "studio-demo", deviceId: "studio-device", path: "/srv/studio-demo", name: "studio-demo", gitDetected: true });
    await page.call("Page.addScriptToEvaluateOnNewDocument", { source: `(() => {
      const Real = window.WebSocket;
      const agent = (id, name, enabled) => ({ id, name, installed: true, enabled, signedIn: id === "cliproxyapi" ? false : undefined, reasoningLevels: [], supportsSteering: true, steeringMode: "step-boundary" });
      window.__studio = { frames: [], agents: [agent("claude-code", "Claude Code", sessionStorage.getItem("studio-claude-off") !== "1"), { ...agent("cliproxyapi", "CLIProxyAPI", sessionStorage.getItem("studio-proxy-off") !== "1"), claudeDefault: sessionStorage.getItem("studio-marker") === "1" }, ...(sessionStorage.getItem("studio-codex") === "1" ? [agent("codex", "Codex", true)] : [])], agent, slow: Number(sessionStorage.getItem("studio-slow") ?? 0) };
      const connection = { baseUrl: "http://studio.invalid:8317", saved: true, hasKey: true, enabled: true, health: "unreachable", message: "Nothing answered at http://studio.invalid:8317" };
      window.WebSocket = class extends Real {
        send(data) {
          const frame = typeof data === "string" ? JSON.parse(data) : null;
          if (frame?.params?.targetDeviceId !== "studio-device") return super.send(data);
          window.__studio.frames.push(frame);
          if (frame.method === "SetClaudeConnection" && frame.params.baseUrl) connection.baseUrl = frame.params.baseUrl;
          const reply = frame.method === "ListHarnesses" ? { ok: window.__studio.agents }
            : frame.method === "GetClaudeConnection" || frame.method === "SetClaudeConnection" ? { ok: connection }
            : frame.method === "ListAgentAccounts" ? { ok: { accounts: [], warnings: [] } }
            : frame.method === "ListModels" && sessionStorage.getItem("studio-models-" + frame.params.harness) ? { ok: JSON.parse(sessionStorage.getItem("studio-models-" + frame.params.harness)) }
            : frame.method === "ListModels" && frame.params.harness === "cliproxyapi" ? { err: "CLIProxyAPI isn't answering at http://studio.invalid:8317. Start it, or pick another model." }
            : frame.method === "ListModels" ? { ok: [] }
            : frame.method === "QueueCommand" || (frame.method === "Mutate" && frame.params.op === "setChatConfig") ? { ok: {} }
            : { err: "offline" };
          const delay = frame.method === "ListHarnesses" && window.__studio.slow ? window.__studio.slow : 5;
          if (delay > 5) { window.__studio.slow = 0; sessionStorage.removeItem("studio-slow"); }
          setTimeout(() => this.onmessage?.(new MessageEvent("message", { data: JSON.stringify({ id: frame.id, ...reply }) })), delay);
        }
      };
    })();` });
    await reload(page);
    await clickText(".sb-nav-row", "New chat");
    await page.press(`button[aria-label="Project"]`);
    await page.waitFor(`document.activeElement?.placeholder === "Search projects…"`);
    await page.type("studio");
    await page.key("Enter", "Enter", 13);
    await page.waitFor(`document.querySelector(".cmp-heading")?.textContent === "What should we build in studio-demo?"`);
    await pressWhenShown(".cmp-model");
    await pressWhenShown(`[aria-label="Claude Code · CLIProxyAPI models"]`);
    const note = `[...document.querySelectorAll(".cmp-models-retry")].find((e) => e.innerText.includes("http://studio.invalid:8317"))`;
    await page.waitFor(`!!${note}`);
    await E(`[...${note}.querySelectorAll("button")].find((e) => e.textContent === "Settings").click()`);
    const place = `document.querySelector("#cliproxyapi-title")?.closest("section")`;
    const action = (label) => `[...${place}.querySelectorAll("button")].find((e) => e.textContent === ${q(label)})`;
    const press = async (label) => {
      await page.waitFor(`!!${action(label)} && !${action(label)}.disabled`);
      await E(`${action(label)}.click()`);
    };
    const fill = async (address, key) => {
      await page.waitFor(`!!${place}.querySelector("input[type=password]")`);
      await E(`(() => { const i = ${place}.querySelector("input:not([type=password])"); i.focus(); i.select(); return true })()`);
      await page.type(address);
      await page.press(`section:has(#cliproxyapi-title) input[type=password]`);
      await page.type(key);
    };
    await page.waitFor(`window.__zuse.view.route.device === "studio-device" && ${place}?.innerText.includes("Nothing answered at http://studio.invalid:8317")`);
    await press("Edit");
    await fill("http://studio-new.invalid:8317", "studio-secret-one");
    await press("Save");
    await page.waitFor(`!${place}.querySelector("form") && window.__studio.frames.some((f) => f.method === "SetClaudeConnection" && f.params.baseUrl === "http://studio-new.invalid:8317" && f.params.apiKey === "studio-secret-one")`);
    await E(`(window.__studio.agents = [window.__studio.agent("claude-code", "Claude Code", false), window.__studio.agent("cliproxyapi", "CLIProxyAPI", true)], true)`);
    const listed = await E(`window.__studio.frames.filter((f) => f.method === "ListHarnesses").length`);
    await press("Check");
    await page.waitFor(`window.__studio.frames.filter((f) => f.method === "ListHarnesses").length > ${listed} && !${place}.querySelector("[role=switch]").disabled`);
    await sleep(300);
    expect(await E(`!${place}.querySelector("[role=switch]").disabled && !${place}.querySelector("[role=switch]").hasAttribute("aria-description")`), "another computer's CLIProxyAPI switch stays free when it's the only agent on there");
    const lists = `window.__studio.frames.filter((f) => f.method === "ListHarnesses").length`;
    const slowFrom = await E(lists);
    await E(`(window.__studio.slow = 1500, true)`);
    await press("Check");
    await page.waitFor(`${lists} > ${slowFrom}`);
    await E(`(window.__studio.agents = [window.__studio.agent("claude-code", "Claude Code", true)], true)`);
    await press("Check");
    await page.waitFor(`${lists} > ${slowFrom + 1}`);
    await sleep(2000);
    await press("Edit");
    await fill("http://studio-other.invalid:8317", "studio-secret-two");
    await E(`document.querySelector("#settings-tab-providers").click()`);
    await expandClaude(page);
    await page.waitFor(`window.__zuse.view.route.device === undefined && ${place}?.innerText.includes(${q(`Connected · ${proxyUrl}`)})`);
    expect(await E(`!${place}.querySelector("form") && !document.documentElement.outerHTML.includes("studio-secret-two")`), "the open form stays with the computer it was opened for");
    await sleep(300);
    const local = await engine.rpc("GetClaudeConnection", {});
    expect(local.baseUrl === proxyUrl && !local.hasKey, `this computer's proxy is untouched: ${q(local)}`);
    expect(!(await E(`window.__studio.frames.some((f) => f.params.baseUrl === "http://studio-other.invalid:8317")`)), "nothing half-typed was sent anywhere");
    await clickText(".sb-nav-row", "New chat");
    await page.press(`button[aria-label="Project"]`);
    await page.waitFor(`document.activeElement?.placeholder === "Search projects…"`);
    await page.type("studio");
    await page.key("Enter", "Enter", 13);
    await page.waitFor(`document.querySelector(".cmp-heading")?.textContent === "What should we build in studio-demo?"`);
    await pressWhenShown(".cmp-model");
    const tab = (name) => `!!document.querySelector('[aria-label="${name} models"]')`;
    await page.waitFor(`${tab("Claude Code")} || ${tab("Claude Code · CLIProxyAPI")}`);
    expect((await E(tab("Claude Code"))) && !(await E(tab("Claude Code · CLIProxyAPI"))), "an older agent list that answers last never brings back what that computer changed since");
    await page.key("Escape", "Escape", 27);
    await engine.rpc("SetClaudeConnection", { forget: true });
  });

  await step("on another computer, a Claude Code choice from before the upgrade follows that computer's own Claude default", async () => {
    const haiku = { id: "claude-haiku-4-5", label: "Haiku 4.5", reasoningLevels: [], options: [] };
    const opus = { id: "claude-opus-5-5", label: "Opus 5.5", reasoningLevels: [], options: [] };
    const gpt = { id: "gpt-6-codex", label: "GPT-6 Codex", reasoningLevels: [], options: [] };
    const sonnet = { id: "claude-sonnet-5", label: "Sonnet 5", reasoningLevels: [], options: [] };
    const request = (text) => `window.__studio.frames.find((f) => f.method === "QueueCommand" && f.params.command.request.prompt.includes(${q(text)}))?.params.command.request`;
    const studioChat = async (text, label) => {
      await reload(page);
      await clickText(".sb-nav-row", "New chat");
      await page.press(`button[aria-label="Project"]`);
      await page.waitFor(`document.activeElement?.placeholder === "Search projects…"`);
      await page.type("studio");
      await page.key("Enter", "Enter", 13);
      await page.waitFor(`document.querySelector(".cmp-heading")?.textContent === "What should we build in studio-demo?" && document.querySelector(".cmp-model")?.innerText.includes(${q(label)})`);
      if (!text) return;
      await send(text);
      await page.waitFor(`!!window.__zuse.view.selectedChatId && !!${request(text)}`);
      const chat = await E(`window.__zuse.view.selectedChatId`);
      await page.waitFor(`!!window.__zuse.state.chats[${q(chat)}]?.config`);
      const sent = JSON.parse(await E(`JSON.stringify(${request(text)})`));
      return { chat, harness: sent.harness, sent: sent.modelOptions?.zuseClaudeConnection, model: sent.model, stored: await E(`window.__zuse.state.chats[${q(chat)}].config.modelOptions?.zuseClaudeConnection`) };
    };
    await E(`(sessionStorage.setItem("studio-models-claude-code", ${q(q([haiku, sonnet]))}), sessionStorage.setItem("studio-models-cliproxyapi", ${q(q([opus]))}), sessionStorage.setItem("studio-models-codex", ${q(q([gpt]))}), sessionStorage.setItem("studio-slow", "8000"), true)`);
    await E(`localStorage.setItem("zuse.web.preferences.v1", ${q(q({ defaultModel: { provider: "claude-code", model: haiku.id, label: haiku.label }, composerDefaults: { harness: "claude-code", models: { "claude-code": { id: haiku.id, label: haiku.label } }, reasoning: {}, options: {}, favorites: [] } }))})`);
    const held = await studioChat("before studio's list", "Haiku 4.5");
    expect(held.sent === "computer" && held.stored === "computer", `before that computer's agent list loads, the choice is left to it: ${q(held)}`);
    await page.waitFor(`window.__studio.frames.some((f) => f.method === "ListHarnesses")`);
    await send("studio follow-up");
    await page.waitFor(`!!${request("studio follow-up")}`);
    expect((await E(`${request("studio follow-up")}.modelOptions?.zuseClaudeConnection`)) === "computer", "an open chat left to its computer keeps that on a follow-up");
    const edits = `window.__studio.frames.filter((f) => f.method === "Mutate" && f.params.op === "setChatConfig").map((f) => f.params.config)`;
    const edit = async (tab, row) => {
      const before = await E(`${edits}.length`);
      await pressWhenShown(".cmp-model");
      await pressWhenShown(`[aria-label="${tab} models"]`);
      await page.waitFor(`!!document.querySelector('[aria-label="${tab} models"][aria-selected=true]') && [...document.querySelectorAll(".cmp-model-row")].some((e) => e.innerText.includes(${q(row)}))`);
      await clickText(".cmp-model-row", row);
      await page.waitFor(`${edits}.length > ${before}`);
      return JSON.parse(await E(`JSON.stringify(${edits}.at(-1))`));
    };
    const sameAgent = await edit("Claude Code", "Sonnet 5");
    expect(sameAgent.harness === "claude-code" && sameAgent.model === sonnet.id && sameAgent.modelOptions?.zuseClaudeConnection === "computer", `a model change in a chat left to its computer keeps that: ${q(sameAgent)}`);
    const switched = await edit("Claude Code · CLIProxyAPI", "Opus 5.5");
    expect(switched.harness === "claude-code" && switched.modelOptions?.zuseClaudeConnection === "proxy", `switching that chat to CLIProxyAPI sends CLIProxyAPI's own route: ${q(switched)}`);
    await E(`sessionStorage.setItem("studio-marker", "1")`);
    const marked = await studioChat("studio marks CLIProxyAPI", "Opus 5.5");
    expect(marked.harness === "claude-code" && marked.sent === "computer" && marked.stored === "computer" && marked.model === opus.id, `a computer that marks CLIProxyAPI shows its model and still leaves the connection to that computer: ${q(marked)}`);
    await E(`sessionStorage.removeItem("studio-marker")`);
    const plain = await studioChat("studio marks nothing", "Haiku 4.5");
    expect(plain.harness === "claude-code" && plain.sent === "computer" && plain.stored === "computer", `a computer that marks nothing still decides an old Claude Code choice: ${q(plain)}`);
    await E(`sessionStorage.setItem("studio-claude-off", "1")`);
    const fallback = await studioChat("studio has only CLIProxyAPI", "Opus 5.5");
    expect(fallback.harness === "claude-code" && fallback.sent === "proxy" && fallback.stored === "proxy", `an old Claude Code choice that computer doesn't offer falls back to the CLIProxyAPI it shows: ${q(fallback)}`);
    await E(`(sessionStorage.setItem("studio-proxy-off", "1"), sessionStorage.setItem("studio-codex", "1"), true)`);
    const codex = await studioChat("studio has only Codex", "GPT-6 Codex");
    expect(codex.harness === "codex" && codex.model === gpt.id && codex.sent === undefined, `an old Claude Code choice that computer doesn't offer falls back to the agent it shows: ${q(codex)}`);
    await E(`(sessionStorage.removeItem("studio-proxy-off"), sessionStorage.removeItem("studio-codex"), true)`);
    const remembered = await E(`localStorage.getItem("zuse.web.preferences.v1")`);
    await E(`localStorage.setItem("zuse.web.preferences.v1", "{}")`);
    const first = await studioChat("studio's first agent is CLIProxyAPI", "Opus 5.5");
    expect(first.harness === "claude-code" && first.sent === "proxy" && first.stored === "proxy", `with nothing remembered, CLIProxyAPI shown as the first agent runs on its own proxy: ${q(first)}`);
    await E(`sessionStorage.setItem("studio-marker", "1")`);
    const firstMarked = await studioChat("studio's first agent is its marked CLIProxyAPI", "Opus 5.5");
    expect(firstMarked.harness === "claude-code" && firstMarked.sent === "computer" && firstMarked.stored === "computer", `with nothing remembered, a CLIProxyAPI that computer marks as its Claude default is left to it: ${q(firstMarked)}`);
    await E(`sessionStorage.removeItem("studio-marker")`);
    await E(`(localStorage.setItem("zuse.web.preferences.v1", ${q(remembered)}), sessionStorage.removeItem("studio-claude-off"), true)`);
    await E(`sessionStorage.setItem("studio-marker", "1")`);
    await studioChat(undefined, "Opus 5.5");
    expect((await E(markColor)) !== claude, "the new chat there shows CLIProxyAPI");
    await pressWhenShown(".cmp-model");
    await pressWhenShown(`[aria-label="Claude Code models"]`);
    await page.waitFor(`!!document.querySelector('[aria-label="Claude Code models"][aria-selected=true]') && !!document.querySelector(".cmp-model-row")`);
    await clickText(".cmp-model-row", "Haiku 4.5");
    await page.waitFor(`!document.querySelector(".cmp-models") && window.__zuse.view.preferences.composerDefaults?.connection === "direct"`);
    const picked = await studioChat("picked on studio", "Haiku 4.5");
    expect(picked.sent === "direct" && picked.stored === "direct", `a Claude Code pick there outlasts that computer's marker: ${q(picked)}`);
    await E(`sessionStorage.setItem("studio-claude-off", "1")`);
    const afterPick = await studioChat("studio drops Claude Code after a pick", "Opus 5.5");
    expect(afterPick.harness === "claude-code" && afterPick.sent === "computer" && afterPick.stored === "computer", `a Claude Code pick that computer no longer offers falls back to its marked CLIProxyAPI, left to it: ${q(afterPick)}`);
    await E(`localStorage.setItem("zuse.web.preferences.v1", ${q(q({ defaultModel: { provider: "claude-code", model: haiku.id, label: haiku.label, connection: "direct" }, composerDefaults: { models: {}, reasoning: {}, options: {}, favorites: [] } }))})`);
    const pinFallback = await studioChat("a recorded pin studio doesn't offer", "Opus 5.5");
    expect(pinFallback.harness === "claude-code" && pinFallback.sent === "computer" && pinFallback.stored === "computer", `a recorded Claude Code pin that computer doesn't offer falls back to its marked CLIProxyAPI, left to it: ${q(pinFallback)}`);
    await E(`sessionStorage.removeItem("studio-claude-off")`);
    await E(`(sessionStorage.removeItem("studio-marker"), sessionStorage.setItem("studio-codex", "1"), localStorage.setItem("zuse.web.preferences.v1", ${q(remembered)}), true)`);
    await studioChat(undefined, "Haiku 4.5");
    await pressWhenShown(".cmp-model");
    await pressWhenShown(`[aria-label="Codex models"]`);
    await page.waitFor(`!!document.querySelector('[aria-label="Codex models"][aria-selected=true]') && !!document.querySelector(".cmp-model-row")`);
    await clickText(".cmp-model-row", "GPT-6 Codex");
    await page.waitFor(`!document.querySelector(".cmp-models") && window.__zuse.view.preferences.composerDefaults?.harness === "codex"`);
    const pinned = await studioChat("the pin starts the next chat", "Haiku 4.5");
    expect(pinned.harness === "claude-code" && pinned.sent === "computer", `the Default models pin starts the next new chat over a later pick: ${q(pinned)}`);
    await E(`(["studio-marker", "studio-models-claude-code", "studio-models-cliproxyapi", "studio-models-codex", "studio-claude-off", "studio-proxy-off", "studio-codex"].forEach((key) => sessionStorage.removeItem(key)), true)`);
  });

  await step("a delegated worker keeps the coordinator's saved account on its computer and leaves it behind on another", async () => {
    await page.call("Page.addScriptToEvaluateOnNewDocument", { source: `(() => {
      const Real = window.WebSocket;
      window.__delegated = [];
      window.WebSocket = class extends Real {
        send(data) {
          const frame = typeof data === "string" ? JSON.parse(data) : null;
          if (frame?.method !== "ZotCommand" || frame.params.action?.type !== "delegate" || frame.params.action.worker.deviceId !== "studio-device") return super.send(data);
          window.__delegated.push(frame.params.action);
          const zapper = window.__zuse.state.zappers.find((z) => z.id === frame.params.zotId);
          setTimeout(() => this.onmessage?.(new MessageEvent("message", { data: JSON.stringify({ id: frame.id, ok: zapper }) })), 5);
        }
      };
    })();` });
    await reload(page);
    const zapper = JSON.parse(await E(`JSON.stringify(window.__zuse.state.zappers[0])`));
    await engine.rpc("ZapperCommand", { commandId: crypto.randomUUID(), zapperId: zapper.id, expectedRevision: null, action: { type: "configure", config: { ...zapper.config, coordinatorModel: { harness: "claude-code", model: null, modelOptions: { zuseAgentAccount: work } }, repositories: [...zapper.config.repositories, { deviceId: "studio-device", spaceId: "studio-demo" }] } } });
    await page.waitFor(`window.__zuse.state.zappers[0].config.repositories.length === 2 && window.__zuse.state.zappers[0].config.coordinatorModel.modelOptions?.zuseAgentAccount === ${q(work)}`);
    await page.click(`button[aria-label="Open Zapper ${zapper.config.name}"]`);
    await page.waitFor('!!document.querySelector(".zp-inspector")');
    const delegate = async (objective) => {
      await clickText(".zp-tabs button", "Threads");
      await clickText(".zp-inspector button", "Delegate");
      await page.waitFor(`!!document.querySelector("[role=dialog] textarea")`);
      await E(`(() => { const e = document.querySelector("[role=dialog] textarea"); e.value = ${q(objective)}; e.dispatchEvent(new Event("input", { bubbles: true })); return true })()`);
    };
    await delegate("Keep the account");
    await pressWhenShown('button[aria-label="Worker model"]');
    await pressWhenShown('.model-select-provider[aria-label="Claude Code"]');
    await clickText(".model-select-row", "Haiku 4.5");
    await page.waitFor(`!document.querySelector(".model-select-popover") && document.querySelector('button[aria-label="Worker model"]')?.innerText.includes("Haiku 4.5")`);
    await page.click("[role=dialog] button[type=submit]");
    await page.waitFor(`window.__zuse.state.zappers[0].workers.some((w) => w.objective === "Keep the account")`);
    const worker = await E(`window.__zuse.state.zappers[0].workers.find((w) => w.objective === "Keep the account").chatId`);
    await page.waitFor(`!!window.__zuse.state.chats[${q(worker)}]?.cwd`);
    const config = JSON.parse(await E(`JSON.stringify(window.__zuse.state.chats[${q(worker)}].config)`));
    expect(config.model === "claude-haiku-4-5" && q(config.modelOptions) === q({ zuseAgentAccount: work }), `a model change on the same agent keeps the saved account: ${q(config)}`);
    const run = await runOf(worker);
    expect(run.url === "account" && run.home.endsWith(`chat-homes/claude-code/${work}`), `the worker ran on the work account: ${q(run)}`);
    const elsewhere = async (objective, provider) => {
      await delegate(objective);
      await E(`(() => { const e = document.querySelector("[role=dialog] select"); e.value = "1"; e.dispatchEvent(new Event("change", { bubbles: true })); return true })()`);
      await pressWhenShown('button[aria-label="Worker model"]');
      await pressWhenShown(`.model-select-provider[aria-label="${provider}"]`);
      await clickText(".model-select-row", "Agent default");
      await page.waitFor(`!document.querySelector(".model-select-popover")`);
      const before = await E(`window.__delegated.length`);
      await page.click("[role=dialog] button[type=submit]");
      await page.waitFor(`window.__delegated.length === ${before + 1} && !document.querySelector("[role=dialog] textarea")`);
      return JSON.parse(await E(`JSON.stringify(window.__delegated.at(-1).model)`));
    };
    const direct = await elsewhere("Elsewhere on Claude Code", "Claude Code");
    expect(direct.harness === "claude-code" && q(direct.modelOptions) === q({}), `a Claude Code worker on another computer leaves this computer's saved account behind and names no proxy: ${q(direct)}`);
    const proxied = await elsewhere("Elsewhere on CLIProxyAPI", "CLIProxyAPI");
    expect(proxied.harness === "claude-code" && q(proxied.modelOptions) === q({ zuseClaudeConnection: "proxy" }), `a CLIProxyAPI worker on another computer stays on its proxy: ${q(proxied)}`);
  });
  expect(page.errors.length === 0, `page errors: ${page.errors.join("\n")}`);
  await page.close();
  await engine.close();

  upgraded = await startEngine({
    assets,
    env,
    prepare: (profile) => {
      mkdirSync(join(profile, "agent-accounts"), { recursive: true });
      writeFileSync(join(profile, "agent-accounts/claude-connection.json"), q({ mode: "proxy", proxy: { baseUrl: proxyUrl } }));
    },
  });
  browser = await openBrowser(upgraded.url, { width: 1280, height: 820 });
  const B = (expression) => browser.eval(expression);
  const remembered = (adopted, options = {}) => q({ ...(adopted ? { claudeProxyAdopted: true } : {}), defaultModel: { provider: "claude-code", model: "claude-haiku-4-5", label: "Haiku 4.5" }, composerDefaults: { harness: "claude-code", models: { "claude-code": { id: "claude-haiku-4-5", label: "Haiku 4.5" } }, reasoning: { "claude-code|claude-haiku-4-5": "low", "claude-code": "low" }, options, favorites: [] } });
  const remember = async (adopted, options) => {
    await B(`localStorage.setItem("zuse.web.preferences.v1", ${q(remembered(adopted, options))})`);
    await reload(browser);
    await browser.waitFor(`window.__zuse.state.harnesses.some((h) => h.id === "cliproxyapi" && h.claudeDefault)`);
  };
  const memory = async () => JSON.parse(await B(`JSON.stringify(window.__zuse.view.preferences)`));

  await step("a send before its computer's agent list lands stays on that computer's CLIProxyAPI", async () => {
    await browser.call("Page.addScriptToEvaluateOnNewDocument", { source: `(() => {
      const Real = window.WebSocket;
      const held = [];
      window.__releaseAgents = () => (sessionStorage.removeItem("hold-agents"), held.splice(0).forEach((send) => send()), true);
      window.WebSocket = class extends Real {
        send(data) {
          const frame = typeof data === "string" ? JSON.parse(data) : null;
          if (frame?.method === "ListHarnesses" && sessionStorage.getItem("hold-agents")) return void held.push(() => super.send(data));
          return super.send(data);
        }
      };
    })();` });
    await browser.waitFor(ready);
    await B(`(sessionStorage.setItem("hold-agents", "1"), localStorage.setItem("zuse.web.preferences.v1", ${q(remembered(false))}), true)`);
    await reload(browser);
    await browser.waitFor(`window.__zuse.state.harnesses.length === 0 && !!document.querySelector(".cmp-input")`);
    await B(`(() => { document.querySelector(".cmp-input").focus(); return true })()`);
    await browser.type("before the list");
    await browser.key("Enter", "Enter", 13);
    await browser.waitFor(`!!window.__zuse.view.selectedChatId`);
    const chat = await B(`window.__zuse.view.selectedChatId`);
    await browser.waitFor(`!!window.__zuse.state.chats[${q(chat)}]?.config`);
    const config = JSON.parse(await B(`JSON.stringify(window.__zuse.state.chats[${q(chat)}].config)`));
    expect(config.harness === "claude-code" && config.modelOptions?.zuseClaudeConnection === "proxy", `a send that names no connection ${q(config)}`);
    expect((await launched("before the list")).url === proxyUrl, "the send before the agent list ran through the proxy");
    expect(!(await B(`window.__zuse.view.preferences.claudeProxyAdopted === true`)), "the send went out before the move");
    await B(`window.__releaseAgents()`);
    await browser.waitFor(`window.__zuse.view.preferences.claudeProxyAdopted === true`);
    await B(`[...document.querySelectorAll(".sb-nav-row")].find((e) => e.innerText.includes("New chat")).click()`);
    await browser.waitFor(`!window.__zuse.view.selectedChatId`);
  });

  await step("a browser's Claude Code default moves to CLIProxyAPI once when its computer was in proxy mode", async () => {
    await browser.waitFor(ready);
    const stale = { zuseAgentAccount: "acct-stale" };
    await remember(false, { "claude-code|claude-haiku-4-5": stale });
    await browser.waitFor(`window.__zuse.view.preferences.claudeProxyAdopted === true`);
    const { composerDefaults: moved, defaultModel } = await memory();
    expect(!("zuseAgentAccount" in (moved.options["cliproxyapi|claude-haiku-4-5"] ?? {})), `the move leaves a saved account behind: ${q(moved.options)}`);
    expect(moved.harness === "cliproxyapi" && moved.models.cliproxyapi?.id === "claude-haiku-4-5" && moved.reasoning["cliproxyapi|claude-haiku-4-5"] === "low" && defaultModel.provider === "cliproxyapi", `moved ${q({ moved, defaultModel })}`);
    await browser.waitFor(`!!document.querySelector(".cmp-input")`);
    await browser.eval(`(() => { document.querySelector(".cmp-input").focus(); return true })()`);
    await browser.type("hello upgraded");
    await browser.key("Enter", "Enter", 13);
    await browser.waitFor(`!!window.__zuse.view.selectedChatId`);
    const chat = await B(`window.__zuse.view.selectedChatId`);
    await browser.waitFor(`!!window.__zuse.state.chats[${q(chat)}]?.config`);
    const config = JSON.parse(await B(`JSON.stringify(window.__zuse.state.chats[${q(chat)}].config)`));
    expect(config.harness === "claude-code" && config.model === "claude-haiku-4-5" && config.modelOptions?.zuseClaudeConnection === "proxy", `new chat ${q(config)}`);
    expect((await launched("hello upgraded")).url === proxyUrl, "the new chat ran through the proxy");
    expect(!("zuseAgentAccount" in config.modelOptions), `a CLIProxyAPI chat names no account: ${q(config)}`);
    const seeded = JSON.parse(await B(`localStorage.getItem("zuse.web.preferences.v1")`));
    seeded.composerDefaults.options["cliproxyapi|claude-haiku-4-5"] = stale;
    await B(`(localStorage.setItem("zuse.web.preferences.v1", ${q(q(seeded))}), true)`);
    await reload(browser);
    await B(`[...document.querySelectorAll(".sb-nav-row")].find((e) => e.innerText.includes("New chat")).click()`);
    await browser.waitFor(`!window.__zuse.view.selectedChatId && !!document.querySelector(".cmp-input")`);
    await B(`(() => { document.querySelector(".cmp-input").focus(); return true })()`);
    await browser.type("stale account on CLIProxyAPI");
    await browser.key("Enter", "Enter", 13);
    await browser.waitFor(`!!window.__zuse.view.selectedChatId && window.__zuse.view.selectedChatId !== ${q(chat)}`);
    const staleChat = await B(`window.__zuse.view.selectedChatId`);
    await browser.waitFor(`!!window.__zuse.state.chats[${q(staleChat)}]?.config`);
    const staleConfig = JSON.parse(await B(`JSON.stringify(window.__zuse.state.chats[${q(staleChat)}].config)`));
    expect(staleConfig.modelOptions?.zuseClaudeConnection === "proxy" && !("zuseAgentAccount" in staleConfig.modelOptions), `a stale account option never rides on CLIProxyAPI: ${q(staleConfig)}`);
    expect((await launched("stale account on CLIProxyAPI")).url === proxyUrl, "the CLIProxyAPI chat ran through the proxy, not an account");

    await new Promise((resolve) => {
      proxy.closeAllConnections();
      proxy.close(resolve);
    });
    await reload(browser);
    await browser.waitFor(`window.__zuse.state.harnesses.some((h) => h.id === "cliproxyapi" && h.signedIn === false)`);
    await browser.waitFor(`[...document.querySelectorAll(".sb-nav-row")].some((e) => e.innerText.includes("New chat"))`);
    await B(`[...document.querySelectorAll(".sb-nav-row")].find((e) => e.innerText.includes("New chat")).click()`);
    await browser.waitFor(`!window.__zuse.view.selectedChatId && !!document.querySelector(".cmp-model span[aria-hidden=true]")`);
    expect((await B(markColor)) !== claude, "a new chat stays on CLIProxyAPI while its proxy is down");
    await B(`(() => { document.querySelector(".cmp-input").focus(); return true })()`);
    await browser.type("while down");
    await browser.key("Enter", "Enter", 13);
    await browser.waitFor(`document.body.innerText.includes("CLIProxyAPI isn't answering at ${proxyUrl}. Start it, or pick another model.")`, 20000);
    await trayShows(browser, "CLIProxyAPI isn't answering", START_PROXY);
    const down = await B(`window.__zuse.view.selectedChatId`);
    const kept = JSON.parse(await B(`JSON.stringify(window.__zuse.state.chats[${q(down)}]?.config ?? null)`));
    expect(kept?.harness === "claude-code" && kept.modelOptions?.zuseClaudeConnection === "proxy", `the down proxy's chat ${q(kept)}`);
    expect(!ranRows().some((run) => run.prompt.includes("while down")), "a chat whose proxy is down never launches on the device login");
    await shot("proxy-down", browser);
    await remember(true);
    const once = await memory();
    expect(once.composerDefaults.harness === "claude-code" && once.defaultModel.provider === "claude-code", "the move happens once");
    const recorded = JSON.parse(remembered(false));
    recorded.composerDefaults.connection = "direct";
    await B(`localStorage.setItem("zuse.web.preferences.v1", ${q(q(recorded))})`);
    await reload(browser);
    await browser.waitFor(`window.__zuse.view.preferences.claudeProxyAdopted === true`);
    const stayed = await memory();
    expect(stayed.composerDefaults.harness === "claude-code" && stayed.defaultModel.provider === "claude-code", `a Claude Code pick recorded after the upgrade keeps an older default beside it on Claude Code: ${q(stayed)}`);
    await B(`[...document.querySelectorAll(".sb-nav-row")].find((e) => e.innerText.includes("New chat")).click()`);
    await browser.waitFor(`!window.__zuse.view.selectedChatId && !!document.querySelector(".cmp-input")`);
    await B(`(() => { document.querySelector(".cmp-input").focus(); return true })()`);
    await browser.type("recorded after the upgrade");
    await browser.key("Enter", "Enter", 13);
    await browser.waitFor(`!!window.__zuse.view.selectedChatId`);
    const pickedChat = await B(`window.__zuse.view.selectedChatId`);
    await browser.waitFor(`!!window.__zuse.state.chats[${q(pickedChat)}]?.config`);
    const pickedConfig = JSON.parse(await B(`JSON.stringify(window.__zuse.state.chats[${q(pickedChat)}].config)`));
    expect(pickedConfig.harness === "claude-code" && pickedConfig.modelOptions?.zuseClaudeConnection === "direct", `the recorded pick sends the device login: ${q(pickedConfig)}`);
    expect((await launched("recorded after the upgrade")).url === "account", "the recorded pick runs on the device login");
  });
  expect(browser.errors.length === 0, `page errors: ${browser.errors.join("\n")}`);

  await step("a default on a CLIProxyAPI found on this computer stays on it after the proxy stops, and its picker says so", async () => {
    found = await startEngine({ assets, env: { ...env, HOME: foundHome } });
    finder = await openBrowser(found.url, { width: 1280, height: 820 });
    const F = (expression) => finder.eval(expression);
    await finder.waitFor(ready);
    await finder.waitFor(`window.__zuse.state.harnesses.some((h) => h.id === "cliproxyapi" && h.signedIn !== false)`);
    const place = `document.querySelector("#cliproxyapi-title")?.closest("section")`;
    const action = (label) => `[...${place}.querySelectorAll("button")].find((e) => e.textContent === ${q(label)})`;
    const press = async (label) => {
      await finder.waitFor(`!!${action(label)} && !${action(label)}.disabled`);
      await F(`${action(label)}.click()`);
    };
    const typeKey = async (key) => {
      await finder.waitFor(`!!${place}.querySelector("input[type=password]")`);
      await finder.press(`section:has(#cliproxyapi-title) input[type=password]`);
      await finder.type(key);
    };
    await F(`document.querySelector('button[aria-label="Settings"]').click()`);
    await finder.waitFor(`!!document.querySelector("#settings-tab-providers")`);
    await F(`document.querySelector("#settings-tab-providers").click()`);
    await expandClaude(finder);
    await finder.waitFor(`${place}?.innerText.includes("Found on this computer")`);
    await press("Edit");
    await typeKey("found-key-saved");
    await press("Save");
    await finder.waitFor(`!${place}.querySelector("form") && ${place}.innerText.includes("Access key saved")`);
    await press("Edit");
    await typeKey("found-key-typed");
    await press("Forget");
    await finder.waitFor(`${place}?.innerText.includes("Found on this computer")`);
    expect(await F(`!${place}.querySelector("form") && !document.documentElement.outerHTML.includes("found-key-typed")`), "Forget clears the open form, even when the proxy is found again");
    await press("Edit");
    await finder.waitFor(`${place}.querySelector("input:not([type=password])")?.value === ${q(lostUrl)} && ${place}.querySelector("input[type=password]")?.value === ""`);
    await press("Cancel");
    await F(`localStorage.setItem("zuse.web.preferences.v1", ${q(q({ claudeProxyAdopted: true, defaultModel: { provider: "cliproxyapi", model: "claude-haiku-4-5", label: "Haiku 4.5" }, composerDefaults: { harness: "cliproxyapi", models: { cliproxyapi: { id: "claude-haiku-4-5", label: "Haiku 4.5" } }, reasoning: {}, options: {}, favorites: [] } }))})`);
    await new Promise((resolve) => {
      lost.closeAllConnections();
      lost.close(resolve);
    });
    await reload(finder);
    await finder.waitFor(`window.__zuse.state.harnesses.some((h) => h.id === "cliproxyapi" && h.signedIn === false)`);
    await finder.waitFor(`!!document.querySelector(".cmp-model span[aria-hidden=true]")`);
    expect((await F(markColor)) !== claude, "a new chat stays on the found CLIProxyAPI after it stops");
    await finder.press(".cmp-model");
    const note = `[...document.querySelectorAll(".cmp-models-retry")].find((e) => e.innerText.includes(${q(`CLIProxyAPI isn't answering at ${lostUrl}. Start it, or pick another model.`)}))`;
    await finder.waitFor(`!!${note}`);
    expect(!(await F(`[...document.querySelectorAll(".cmp-models-note")].some((e) => e.textContent === "No models match your search.")`)), "the picker says the proxy isn't answering, not that nothing matches");
    expect(await F(`(() => { const text = ${note}.querySelector(".cmp-models-retry-text").firstChild; const at = text.textContent.indexOf(${q(lostUrl)}); const range = document.createRange(); range.setStart(text, at); range.setEnd(text, at + ${lostUrl.length}); return range.getClientRects().length === 1 })()`), "the address stays whole in the web picker");
    await shot("picker-proxy-down", finder);
    await finder.key("Escape", "Escape", 27);
    await finder.waitFor(`!document.querySelector(".cmp-models")`);
    await F(`(() => { document.querySelector(".cmp-input").focus(); return true })()`);
    await finder.type("found down");
    await finder.key("Enter", "Enter", 13);
    await finder.waitFor(`document.body.innerText.includes(${q(`CLIProxyAPI isn't answering at ${lostUrl}`)})`, 20000);
    await trayShows(finder, "CLIProxyAPI isn't answering", START_PROXY);
    const downChat = await F(`window.__zuse.view.selectedChatId`);
    expect(!ranRows().some((run) => run.prompt.includes("found down")), "a chat whose found proxy stopped never launches on the device login");
    await finder.press(".cmp-model");
    await finder.waitFor(`!!${note}`);
    await F(`[...${note}.querySelectorAll("button")].find((e) => e.textContent === "Settings").click()`);
    const device = await F(`window.__zuse.state.localDeviceId`);
    await finder.waitFor(`window.__zuse.view.route.kind === "settings" && window.__zuse.view.route.device === ${q(device)} && ${place}?.innerText.includes(${q(`Nothing answered at ${lostUrl}`)})`);
    expect(await F(`document.querySelector("#cliproxyapi-title").closest("section").innerText.includes("Found on this computer")`), "the found proxy's place says where it came from");
    expect(await F(`[...document.querySelector("#cliproxyapi-title").closest("section").querySelectorAll("button")].some((e) => e.textContent === "Forget")`), "a found proxy that stopped can be forgotten");
    await F(`[...document.querySelector("#cliproxyapi-title").closest("section").querySelectorAll("button")].find((e) => e.textContent === "Forget").click()`);
    await finder.waitFor(`${place}?.innerText.includes("Not set up") && !window.__zuse.state.harnesses.some((h) => h.id === "cliproxyapi")`);
    await F(`document.querySelector('.sb-row[data-chat-id=${q(downChat)}] .sb-row-open').click()`);
    await finder.waitFor(`window.__zuse.view.route.kind === "chat" && window.__zuse.view.selectedChatId === ${q(downChat)}`);
    await F(`(() => { document.querySelector(".cmp-input").focus(); return true })()`);
    await finder.type("after forget");
    await finder.key("Enter", "Enter", 13);
    await finder.waitFor(`document.body.innerText.includes("No CLIProxyAPI is set up on this computer. Add it in Settings, or pick another model.")`, 20000);
    await trayShows(finder, "CLIProxyAPI isn't set up", "Add it in Settings.");
    expect(!ranRows().some((run) => run.prompt.includes("after forget")), "a chat whose proxy was forgotten never launches on the device login");
    await F(`[...[...document.querySelectorAll(".cmp-pill")].find((e) => e.innerText.includes("CLIProxyAPI isn't set up")).querySelectorAll("button")].find((e) => e.textContent === "Settings").click()`);
    await finder.waitFor(`window.__zuse.view.route.kind === "settings" && ${place}?.innerText.includes("Not set up") && !!${action("Add")}`);
    await shot("settings-not-set-up", finder);
    await press("Add");
    await finder.waitFor(`${place}.querySelector("input:not([type=password])")?.value === "" && ${place}.querySelector("input[type=password]")?.value === ""`);
    const again = createServer((request, response) => {
      response.setHeader("content-type", "application/json");
      response.end(request.url === "/v1/models" ? JSON.stringify({ data: [{ id: "claude-haiku-4-5", display_name: "Claude Haiku 4.5" }] }) : "{}");
    });
    await new Promise((resolve) => again.listen(0, "127.0.0.1", resolve));
    const againUrl = `http://127.0.0.1:${again.address().port}`;
    try {
      await F(`(() => { const i = ${place}.querySelector("input:not([type=password])"); i.focus(); return true })()`);
      await finder.type(againUrl);
      await typeKey("again-key");
      await press("Save");
      await finder.waitFor(`!${place}.querySelector("form") && ${place}.innerText.includes(${q(`Connected · ${againUrl}`)}) && ${place}.innerText.includes("Access key saved")`, 20000);
      await finder.waitFor(`window.__zuse.state.harnesses.some((h) => h.id === "cliproxyapi")`);
      await press("Forget");
      await finder.waitFor(`${place}?.innerText.includes("Not set up")`);
      await press("Add");
      await finder.waitFor(`${place}.querySelector("input:not([type=password])")?.value === "" && ${place}.querySelector("input[type=password]")?.value === ""`);
      expect(!(await F(`document.documentElement.outerHTML.includes("again-key")`)), "a saved key is never shown again");
      await press("Cancel");
    } finally {
      again.closeAllConnections();
      again.close();
    }
  });
  expect(finder.errors.length === 0, `page errors: ${finder.errors.join("\n")}`);
  console.log("PASS CLIProxyAPI new chat, follow-up, commands, Approve for me, move to Claude Code, Zapper, delegated worker, saved accounts beside CLIProxyAPI, refused, limited and paused proxy chats, its place in Settings on this and another computer, an upgraded browser's default with its proxy up and down, and a found proxy that stops, is forgotten and added again from the web client");
} finally {
  await page?.close();
  await engine?.close();
  await browser?.close();
  await upgraded?.close();
  await finder?.close();
  await found?.close();
  proxy.close();
  lost.close();
  if (assets && !process.env.ZUSE_ASSETS) rmSync(assets, { recursive: true, force: true });
  rmSync(scratch, { recursive: true, force: true });
}
