// Browser-only controller fixture: no local engine, identity provider, or paid compute.
// Walks the hosted setup flow end to end, then the workspace. ZUSE_WEB_SCREENSHOTS=<dir> saves each screen.
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { createServer } from "vite";
import { WebSocketServer } from "ws";
import { openBrowser } from "./harness.mjs";

const shots = process.env.ZUSE_WEB_SCREENSHOTS;
if (shots) mkdirSync(shots, { recursive: true });
const sockets = new WebSocketServer({ noServer: true });
const accounts = new Map();
const requests = [];
let user = null;
let heldCreate = null;
let sessionChecks = 0;
// What the account has set up so far. Approvals happen "in another tab": the test flips them.
const fixture = { holdCreate: false, localDevice: false, subscribed: false, github: false, githubApproved: false, repos: false, agents: false, agentApproved: false, image: "not-built", phase: null, tasks: false, tasksFail: false };
const now = Date.now();
const project = { projectId: "project-a", repositoryIdentity: "github.com/example/web", repositoryUrl: "https://github.com/example/web.git", displayName: "example/web", defaultBranch: "main", visibility: "private", state: "ready", createdAt: now, updatedAt: now };
const contextProject = () => ({ projectId: "project-a", providerId: "fixture", displayName: "example/web", defaultBranch: "main", prepared: ["ready", "outdated"].includes(fixture.image) });
const catalogAgents = [{ id: "claude-code", name: "Claude Code", defaultModel: "opus", models: [{ id: "opus", label: "Opus 5.5" }, { id: "sonnet", label: "Sonnet 5.5" }] }];
const repositories = [
  { nameWithOwner: "example/web", httpsUrl: "https://github.com/example/web.git", sshUrl: "", isPrivate: true, defaultBranch: "main", updatedAt: "" },
  { nameWithOwner: "example/api", httpsUrl: "https://github.com/example/api.git", sshUrl: "", isPrivate: false, defaultBranch: "trunk", updatedAt: "" },
  { nameWithOwner: "example/docs", httpsUrl: "https://github.com/example/docs.git", sshUrl: "", isPrivate: false, defaultBranch: "main", updatedAt: "" },
  { nameWithOwner: "example/mobile", httpsUrl: "https://github.com/example/mobile.git", sshUrl: "", isPrivate: true, defaultBranch: "main", updatedAt: "" },
  { nameWithOwner: "octo/dotfiles", httpsUrl: "https://github.com/octo/dotfiles.git", sshUrl: "", isPrivate: false, defaultBranch: "main", updatedAt: "" },
];
const github = () => fixture.github
  ? { configured: true, user: { login: "octo", name: "Octo", email: "octo@example.test" }, installations: [{ installationId: 1, accountLogin: "example", accountType: "Organization", repositorySelection: "all", suspended: false }], repositories }
  : { configured: true, user: null, installations: [], repositories: [] };
const build = state => ({ buildId: "b-1", state, mode: "update", active: state === "ready", progressPhase: fixture.phase, errorCode: null, logText: "", runtimeVersion: "2026.12.1", configurationDigest: "sha256:fixture", repositories: [], createdAt: now - 120000, updatedAt: now });
const image = () => ({ state: fixture.image, progressPhase: fixture.phase, errorCode: null, repositories: fixture.repos ? [project] : [], builds: fixture.image === "not-built" ? [] : [build(fixture.image)], builtAt: fixture.image === "ready" ? now - 60000 : null, updatedAt: now });
const created = { workspaceId: "ws-new", chatId: "c-new", initialSessionId: "s-new", branch: "zuse/fix-a-real-bug", state: "starting", desiredState: "running", statusCode: "starting", revision: 1, title: "Fix a real bug", projectId: "project-a" };
const workspaces = () => [
  ...(fixture.tasks ? [
    { workspaceId: "ws-1", chatId: "c-1", initialSessionId: "s-1", branch: "zuse/fix-login-redirect", state: "running", desiredState: "running", statusCode: "ready", revision: 1, title: "Fix the login redirect loop", projectId: "project-a" },
    { workspaceId: "ws-3", chatId: "c-3", initialSessionId: "s-3", branch: "zuse/flaky-tests", state: "paused", desiredState: "paused", statusCode: "paused", revision: 1, title: "Investigate flaky checkout tests", projectId: "project-a" },
    { workspaceId: "ws-4", chatId: "c-4", initialSessionId: "s-4", branch: "zuse/upgrade-deps", state: "failed", desiredState: "running", statusCode: "failed", revision: 1, title: "Upgrade the build toolchain", projectId: "project-a" },
  ] : []),
  ...(requests.some(req => req.method === "CloudCreate") ? [{ workspaceId: "ws-new", chatId: "c-new", initialSessionId: "s-new", branch: "zuse/machine-setup", state: "starting", desiredState: "running", statusCode: "starting", revision: 1, title: "Set up the machine", projectId: "project-a", machineSetup: true }] : []),
];
const agentConnections = () => fixture.agents ? [{ connectionId: "conn-codex", agent: "codex", method: "device-code", state: "connected", accountLabel: "a@example.test", version: 1 }] : [];
const agentLogin = state => ({ operationId: "agent-op", connectionId: "conn-codex", agent: "codex", state, verificationUrl: "https://auth.example.test/device", verificationCode: "WXYZ-4821", expiresAt: now + 600000 });
const accountValue = () => ({ user, orgId: null });
const publish = () => { for (const [socket, id] of accounts) socket.send(JSON.stringify({ id, item: accountValue() })); };
sockets.on("connection", socket => {
  socket.on("close", () => accounts.delete(socket));
  socket.on("message", raw => {
    const frame = JSON.parse(String(raw));
    if (frame.cancel) return;
    requests.push(frame);
    const send = value => socket.send(JSON.stringify({ id: frame.id, ok: value }));
    const fail = message => socket.send(JSON.stringify({ id: frame.id, err: message }));
    const bound = data => ({ accountId: user?.id, organizationId: null, data });
    const p = frame.params ?? {};
    if (frame.method === "CloudAccountStatus") {
      accounts.set(socket, frame.id);
      socket.send(JSON.stringify({ id: frame.id, item: accountValue() }));
    } else if (frame.method === "CloudAccountSignIn") {
      user = { id: "web-user-a", email: "a@example.test" };
      send({}); publish();
    } else if (frame.method === "CloudAccountSignOut") { user = null; send({}); publish(); }
    else if (["WatchChats", "WatchSessions", "WatchSpaces", "WatchDevices", "ListRepos", "ListHarnesses", "WatchZappers", "WatchZots"].includes(frame.method)) send([]);
    else if (frame.method === "CloudContext") send({ accountId: user?.id, projects: fixture.repos ? [contextProject()] : [], agentCatalog: { providers: catalogAgents } });
    else if (frame.method === "CloudWorkspaces") fixture.tasksFail ? fail("Cloud tasks are temporarily unavailable.") : send({ accountId: user?.id, workspaces: workspaces() });
    else if (frame.method === "CloudBillingEntitlements") send(bound({
      // A $1 trial is a Cloud subscription; the server reports it as active Cloud.
      entitlements: fixture.subscribed ? [{ offerId: "cloud-starter-v1", status: "active" }] : [],
      catalog: {
        plans: [
          { offerId: "cloud-starter-v1", planId: "cloud", name: "Cloud", priceMicros: 20000000, includedMachineMinutes: 33600, maxVcpus: 4, maxMemoryMib: 16384, payAsYouGo: true, available: true },
          { offerId: "cloud-pro-v1", planId: "cloud-max", name: "Cloud Max", priceMicros: 50000000, includedMachineMinutes: 84000, maxVcpus: 8, maxMemoryMib: 32768, payAsYouGo: true, available: true },
        ],
        trialAvailable: !fixture.subscribed, trialDays: 7, trialPriceMicros: 1000000, trialMachineMinutes: 8400,
      },
    }));
    else if (frame.method === "CloudBillingCheckout") send(bound({ checkoutUrl: "https://pay.example.test/checkout" }));
    else if (frame.method === "CloudBillingSummary") fixture.subscribed ? send(bound({ currency: "usd", status: "active", periodStart: now - 864000000, periodEnd: now + 1728000000, basePriceMicros: 40000000, includedProviderCostMicros: 35000000, providerCostMicros: 0, storageCostMicros: 0, includedUsedMicros: 0, includedRemainingMicros: 35000000, overageProviderCostMicros: 0, overageChargeMicros: 0, overageCapMicros: 50000000, markupBasisPoints: 500, currentInvoiceEstimateMicros: 40000000, usageProvisional: true })) : fail("An active cloud billing period is required.");
    else if (frame.method === "CloudBillingUsage") send(bound({ items: [], nextCursor: null }));
    else if (frame.method === "CloudGithubCatalog") send(bound(github()));
    else if (frame.method === "CloudGithubInstall") {
      if (!p.action) send(bound({ url: "https://github.example.test/login", operationId: "gh-op", expiresAt: now + 600000 }));
      else if (p.action === "status" && fixture.githubApproved) { fixture.github = true; send(bound({ operationId: "gh-op", state: "complete" })); }
      else if (p.action === "status") send(bound({ operationId: "gh-op", state: "authorizing", expiresAt: now + 600000 }));
      else send(bound({}));
    } else if (frame.method === "CloudProjects") send(bound({ projects: fixture.repos ? [project] : [] }));
    else if (frame.method === "CloudProjectConnect") { fixture.repos = true; send(bound(project)); }
    else if (frame.method === "CloudImage") send(bound(image()));
    else if (frame.method === "CloudImageBuild") { Object.assign(fixture, { image: "building", phase: "prepare" }); send(bound(image())); }
    else if (frame.method === "CloudAgentConnections") send(bound({ connections: agentConnections() }));
    else if (frame.method === "CloudAgentLogin") send(bound(agentLogin("authorizing")));
    else if (frame.method === "CloudAgentLoginStatus") { if (fixture.agentApproved) fixture.agents = true; send(bound(agentLogin(fixture.agentApproved ? "connected" : "authorizing"))); }
    else if (frame.method === "CloudCreate") {
      Object.assign(created, p.purpose === "machine-setup" ? { title: "Set up the machine", machineSetup: true } : { workspaceId: "ws-next", chatId: "c-next", title: "Fix the login redirect loop", machineSetup: false });
      const reply = () => send({ accountId: user?.id, workspace: { ...created } });
      if (fixture.holdCreate) heldCreate = reply; else reply();
    } else if (frame.method === "LocalDevice" && fixture.localDevice) send({ deviceId: "dev-local" });
    else if (frame.method === "CloudComputerControl") send([]);
    else if (frame.method.startsWith("Watch") || frame.method.startsWith("List")) send([]);
    else send(bound({}));
  });
});
const server = await createServer({
  define: { "import.meta.env.VITE_ZUSE_HOSTED": JSON.stringify("1") },
  server: { host: "127.0.0.1", port: 0 },
  plugins: [{ name: "hosted-controller-fixture", configureServer(vite) {
    vite.middlewares.use((req, res, next) => {
      if (req.url !== "/api/session/check") return next();
      sessionChecks++;
      res.writeHead(200, { "content-type": "application/json" });
      res.end('{"controllerReady":true}');
    });
    vite.httpServer.on("upgrade", (req, socket, head) => {
      if (req.url === "/api/rpc") sockets.handleUpgrade(req, socket, head, ws => sockets.emit("connection", ws));
    });
  } }],
});
await server.listen();
const url = `http://127.0.0.1:${server.httpServer.address().port}`;
const title = 'document.querySelector(".ob-title")?.textContent';
const clickText = text => page.eval(`[...document.querySelectorAll("button")].find(button => button.textContent.trim() === ${JSON.stringify(text)}).click()`);
const hasText = text => `[...document.querySelectorAll("button")].some(button => button.textContent.trim() === ${JSON.stringify(text)})`;
const shot = async (name, theme = "dark") => { if (!shots) return; await page.eval(`document.documentElement.dataset.theme = "${theme}"`); await new Promise(resolve => setTimeout(resolve, 500)); await page.screenshot(join(shots, `${name}.png`)); };
const desktop = () => page.call("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
const mobile = () => page.call("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 1, mobile: true });
const fits = async label => assert.ok(await page.eval("document.documentElement.scrollWidth <= innerWidth"), `${label} fits a narrow viewport`);
let page;
let computer;
try {
  page = await openBrowser(url);
  // Checkout and sign-in pages open in new tabs; record them instead.
  await page.call("Page.addScriptToEvaluateOnNewDocument", { source: "window.open = (target) => { (window.__opened ||= []).push(String(target)); return null; };" });
  await page.eval('localStorage.setItem("zuse.computer-workspaces.v1", JSON.stringify([{ id: "primary", label: "Old computer", recipe: { kind: "paired", pairId: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" } }])); sessionStorage.removeItem("zuse.computer-workspaces.v1.pending")');
  await page.goto(url);

  // First question: the cloud, or Zuse on your own computer.
  await page.waitFor(`${title} === "How do you want to use Zuse?"`);
  await shot("00-choose");
  await page.eval('[...document.querySelectorAll(".ob-option")].find(row => row.textContent.includes("Your computer")).click()');
  await page.click(".ob-primary");
  await page.waitFor(`${title} === "Connect your computer"`);
  await page.eval('(() => { const input = document.querySelector(".ob-input"); input.value = "not a link"; input.dispatchEvent(new InputEvent("input", { bubbles: true })); })()');
  await page.click(".ob-primary");
  await page.waitFor('document.querySelector(".ob-error")');
  assert.equal(await page.eval('localStorage.getItem("zuse.web.mode.v1")'), null, "a link that fails to connect doesn't switch this browser to a computer");
  await page.eval('(() => { const input = document.querySelector(".ob-input"); input.value = ""; input.dispatchEvent(new InputEvent("input", { bubbles: true })); })()');
  await shot("00-computer");
  await clickText("Back");
  await page.waitFor(`${title} === "How do you want to use Zuse?"`);
  await page.eval('[...document.querySelectorAll(".ob-option")].find(row => row.textContent.includes("Zuse Cloud")).click()');
  await page.click(".ob-primary");

  // Sign in
  await page.waitFor(`${title} === "Sign in to Zuse" && !document.querySelector(".ob-primary").disabled`);
  assert.equal(await page.eval('!!document.querySelector("input[type=url]")'), false, "hosted sign-in never asks for a computer link");
  await shot("01-signin");
  await shot("01-signin-light", "light");
  await page.click(".ob-primary");

  // Plan: checkout finishes in another tab and the flow notices by itself.
  await page.waitFor(`${title} === "Choose a cloud plan"`);
  assert.equal(await page.eval('!!document.querySelector(".ww-nav, .cmp-root")'), false, "setup takes the whole window");
  await page.waitFor('document.querySelector(".ob-primary")?.textContent.trim() === "Start for $1"');
  assert.ok(await page.eval('document.querySelector(".ob-choice[aria-checked=true]").textContent.includes("$1 for the first week")'), "Cloud leads with the $1 trial");
  await shot("02-plan");
  await page.click(".ob-primary");
  await page.waitFor('window.__opened?.length');
  assert.equal(requests.find(req => req.method === "CloudBillingCheckout")?.params.offerId, "cloud-starter-trial-v1", "starting Cloud checks out the trial");
  await page.waitFor('window.__opened?.some(target => target.startsWith("https://pay.example.test"))');
  await page.waitFor('document.querySelector(".ob-wait")');
  assert.equal(await page.eval(title), "Choose a cloud plan", "opening checkout does not complete the step");
  fixture.subscribed = true;
  await page.waitFor(`${title} === "Connect GitHub"`, 20000);

  // GitHub: approval in the GitHub tab completes the connection.
  await shot("03-github");
  await page.click(".ob-primary");
  await page.waitFor('document.querySelector(".ob-dialog")?.textContent.includes("Waiting for you to approve")');
  await shot("03-github-dialog");
  fixture.githubApproved = true;
  await page.waitFor(`${title} === "Choose repositories"`, 20000);

  // Repositories: pick two, add them.
  await page.waitFor('document.querySelectorAll(".ob-scroll .ob-choice").length === 5');
  await page.eval('[...document.querySelectorAll(".ob-scroll .ob-choice")].slice(0, 2).forEach(row => row.click())');
  await page.waitFor('document.querySelector(".ob-primary").textContent.includes("Add 2 repositories")');
  await shot("04-repositories");
  await mobile();
  await fits("repositories");
  await shot("09-mobile-repositories");
  await desktop();
  await page.click(".ob-primary");

  // Agents: Codex signs in with a device code.
  await page.waitFor(`${title} === "Connect your agents"`, 20000);
  assert.equal(await page.eval('document.querySelector(".ob-primary").disabled'), true, "an agent is needed to continue");
  await shot("05-agents");
  await page.eval('[...document.querySelectorAll(".ob-row")].find(row => row.textContent.includes("Codex")).querySelector("button").click()');
  await page.waitFor('document.querySelector(".ob-dialog")?.textContent.includes("WXYZ-4821")');
  await shot("05-agent-dialog");
  fixture.agentApproved = true;
  await page.waitFor('!document.querySelector(".ob-dialog") && [...document.querySelectorAll(".ob-row")].some(row => row.textContent.includes("Connected · a@example.test"))', 20000);
  await page.click(".ob-primary");

  // Configure with an agent: a setup chat on the first repository builds the machine.
  await page.waitFor(`${title} === "Configure your machine"`);
  await clickText("Add bun and pnpm");
  await page.waitFor('document.querySelector(".ob-textarea").value === "Add bun and pnpm"');
  await shot("06-configure");
  await page.waitFor('!document.querySelector(".ob-primary").disabled');
  await page.click(".ob-primary");

  // Setup ends in the regular app, opened on the setup chat.
  await page.waitFor('window.__zuse.view.route.kind === "cloudTask" && document.querySelector(".ct-frame")', 20000);
  const setup = requests.find(req => req.method === "CloudCreate");
  assert.equal(setup?.params.purpose, "machine-setup", "configure starts a machine-setup chat");
  assert.equal(setup?.params.firstMessage, "Add bun and pnpm");
  assert.ok(await page.eval('document.querySelector(".ct-frame").src.includes("computer-frame=task-ws-new") && document.querySelector(".ct-frame").src.includes("#cloud=")'), "the chat opens in its workspace's regular chat view");
  assert.equal(await page.eval('JSON.parse(sessionStorage.getItem("zuse.web.tab.v1:computer:task-ws-new")).selectedChatId'), "c-new", "the frame opens on the chat");
  await page.waitFor('[...document.querySelectorAll(".sb-row[data-selected=true] .sb-row-title")].some(row => row.textContent === "Set up the machine")');
  assert.ok(await page.eval('[...document.querySelectorAll(".sb-head-label")].some(label => label.textContent === "example/web")'), "cloud chats sit under their repository's project heading");
  assert.ok(await page.eval('[...document.querySelectorAll(".sb-nav-row")].some(row => row.textContent.trim() === "New thread")'), "the regular sidebar");
  await new Promise(resolve => setTimeout(resolve, 2000));
  await shot("07-setup-chat");

  // A new thread is the regular composer with Cloud as its computer.
  await clickText("New thread");
  await page.waitFor('document.querySelector(".cmp-heading")?.textContent === "What should we build in example/web?"');
  assert.ok(await page.eval('[...document.querySelectorAll(".cmp-context-row .cmp-tray-chip")].some(chip => chip.textContent.trim() === "Cloud")'), "Cloud is the computer");
  await page.waitFor('[...document.querySelectorAll(".cmp-pill-title")].some(title => title.textContent.includes("Build the machine image"))');
  await shot("08-new-thread-building");
  fixture.image = "ready";
  await page.goto(url);
  await page.waitFor('document.querySelector(".cmp-heading")');
  await page.waitFor('![...document.querySelectorAll(".cmp-pill-title")].some(title => title.textContent.includes("machine image"))');
  await page.eval('(() => { const input = document.querySelector(".cmp-input"); input.value = "Fix the login redirect loop"; input.dispatchEvent(new InputEvent("input", { bubbles: true })); })()');
  await page.waitFor('document.querySelector(".cmp-send").getAttribute("aria-disabled") === "false"');
  await shot("08-new-thread");
  fixture.holdCreate = true;
  await page.click(".cmp-send");
  await page.waitFor('[...document.querySelectorAll(".sb-row-open")].some(row => row.getAttribute("aria-label") === "Fix the login redirect loop, starting, cloud")');
  assert.equal(await page.eval('window.__zuse.view.route.kind'), "chat", "a chat still being created waits on the composer");
  await shot("08-pending-row");
  fixture.holdCreate = false;
  heldCreate();
  await page.waitFor('window.__zuse.view.route.kind === "cloudTask"', 20000);
  assert.equal(requests.filter(req => req.method === "CloudCreate").at(-1)?.params.firstMessage, "Fix the login redirect loop");
  assert.equal(requests.filter(req => req.method === "CloudCreate").at(-1)?.params.purpose, undefined, "a regular chat has no setup purpose");

  // Setup is saved per account, and existing chats list in the sidebar.
  Object.assign(fixture, { tasks: true });
  await page.goto(url);
  await page.waitFor('document.querySelector(".cmp-heading")');
  assert.equal(await page.eval('!!document.querySelector(".ob")'), false, "finished setup stays finished");
  await page.waitFor('document.querySelectorAll(\'.sb-row-open[aria-label$=", cloud"]\').length >= 4');
  await shot("10-tasks");
  await shot("10-tasks-light", "light");
  await page.click('button[aria-label="Search threads"]');
  await page.waitFor('document.querySelector(".sb-search input")');
  await page.eval('(() => { const input = document.querySelector(".sb-search input"); input.value = "flaky"; input.dispatchEvent(new InputEvent("input", { bubbles: true })); })()');
  await page.waitFor('[...document.querySelectorAll(".sb-row-title")].map(row => row.textContent).join("|") === "Investigate flaky checkout tests"');
  await shot("10-search");
  await page.eval('(() => { const input = document.querySelector(".sb-search input"); input.value = "is:active login"; input.dispatchEvent(new InputEvent("input", { bubbles: true })); })()');
  await page.waitFor('[...document.querySelectorAll(".sb-row-title")].some(row => row.textContent === "Fix the login redirect loop")');
  await page.click('button[aria-label="Search threads"]');
  await page.eval(`localStorage.setItem("zuse.web.preferences.v1", JSON.stringify({ ...JSON.parse(localStorage.getItem("zuse.web.preferences.v1") ?? "{}"), "sidebar.layout": "activity" }))`);
  await page.goto(url);
  await page.waitFor('document.querySelector(".sb-head[data-shelf=working]")');
  // Running, paused and failed chats are active; the starting ones sit on the Working shelf.
  await page.waitFor('document.querySelectorAll(\'.sb-row-open[aria-label$=", cloud"]\').length >= 3');
  assert.match(await page.eval('document.querySelector(".sb-head[data-shelf=working]").textContent'), /Working\s*1/, "the starting setup chat counts on the Working shelf");
  assert.ok(await page.eval('[...document.querySelectorAll(".sb-row-open")].some(row => row.getAttribute("aria-label") === "Upgrade the build toolchain, failed, cloud")'), "a failed cloud chat is active in Activity");
  await shot("10-activity");
  await page.eval(`localStorage.setItem("zuse.web.preferences.v1", JSON.stringify({ ...JSON.parse(localStorage.getItem("zuse.web.preferences.v1") ?? "{}"), "sidebar.layout": "standard" }))`);
  await page.goto(url);
  await page.waitFor('document.querySelector(".cmp-heading")');
  await mobile();
  await page.waitFor('document.querySelector(\'button[aria-label="Show sidebar"]\')');
  await page.click('button[aria-label="Show sidebar"]');
  await page.waitFor('document.querySelector(\'.sb-row-open[aria-label$=", cloud"]\')?.getBoundingClientRect().width > 0');
  await fits("tasks");
  await shot("09-mobile-tasks");
  await desktop();

  // A different account gets its own setup; skipping every step lands in the workspace.
  Object.assign(fixture, { subscribed: false, github: false, githubApproved: false, repos: false, agents: false, agentApproved: false, image: "not-built", tasks: false });
  requests.length = 0;
  user = { id: "web-user-b", email: "b@example.test" }; publish();
  await page.waitFor(`${title} === "Choose a cloud plan"`, 20000);
  await clickText("Skip");
  await page.waitFor(`${title} === "Connect GitHub"`);
  await clickText("Back");
  await page.waitFor(`${title} === "Choose a cloud plan"`);
  for (const step of ["Choose a cloud plan", "Connect GitHub", "Choose repositories", "Connect your agents"]) {
    await page.waitFor(`${title} === ${JSON.stringify(step)}`);
    await clickText("Skip");
  }
  await page.waitFor(`${title} === "Add a repository first"`);
  await clickText("Choose repositories");
  await page.waitFor(`${title} === "Choose repositories"`);
  await clickText("Skip");
  await page.waitFor(`${title} === "Connect your agents"`);
  await clickText("Skip");
  await page.waitFor(`${title} === "Add a repository first"`);
  await clickText("Skip");
  await page.waitFor('document.querySelector(".cmp-heading")');
  assert.equal(await page.eval('!!document.querySelector(".ob")'), false, "skipping every step opens the workspace");
  await page.waitFor('[...document.querySelectorAll(".cmp-pill-title")].some(title => title.textContent.includes("Choose a cloud plan"))');

  // Signing out returns to sign-in.
  user = null; publish();
  await page.waitFor(`${title} === "Sign in to Zuse"`);
  await mobile();
  await fits("sign-in");
  await shot("09-mobile-signin");
  await page.eval('document.documentElement.dataset.theme = "light"');
  assert.equal(await page.eval('getComputedStyle(document.querySelector(".ob-primary")).boxShadow'), "none");
  await desktop();

  assert.deepEqual(page.errors, [], "the cloud walkthrough logs no errors");

  // A browser that chose its own computer reaches it on the next visit instead of the cloud.
  // The fixture has no computer behind the link, so that attempt's connection errors are expected.
  const checksBefore = sessionChecks;
  await page.eval(`(() => {
    const wire = btoa(JSON.stringify({ v: 1, id: "b".repeat(32) })).replace(/\\+/g, "-").replace(/\\//g, "_").replace(/=+$/, "");
    localStorage.setItem("zuse.paired-computers.v1", JSON.stringify([location.origin + "/#pair=" + wire]));
    localStorage.setItem("zuse.web.mode.v1", "computer");
  })()`);
  await page.goto(url);
  await page.waitFor('window.__zuse?.state.connection.kind !== "connecting" && !document.querySelector(".ob")');
  assert.equal(sessionChecks, checksBefore, "the computer path never asks the cloud controller for a session");
  await page.eval('localStorage.removeItem("zuse.web.mode.v1"); localStorage.removeItem("zuse.paired-computers.v1"); sessionStorage.clear()');
  await page.goto(url);
  await page.waitFor(`${title} === "How do you want to use Zuse?"`);
  page.errors.length = 0;
  await page.waitFor(`${title} === "How do you want to use Zuse?"`);
  assert.deepEqual(page.errors, []);
  // On a computer, Cloud is a computer choice beside it and cloud chats share the regular sidebar.
  computer = await createServer({
    server: { host: "127.0.0.1", port: 0 },
    plugins: [{ name: "computer-fixture", configureServer(vite) {
      vite.middlewares.use((req, res, next) => {
        if (req.url !== "/api/session/check") return next();
        res.writeHead(200, { "content-type": "application/json" });
        res.end("{}");
      });
      vite.httpServer.on("upgrade", (req, socket, head) => {
        if (req.url === "/api/rpc") sockets.handleUpgrade(req, socket, head, ws => sockets.emit("connection", ws));
      });
    } }],
  });
  await computer.listen();
  Object.assign(fixture, { localDevice: true, subscribed: true, github: true, repos: true, agents: true, image: "ready", tasks: true });
  user = { id: "web-user-c", email: "c@example.test" };
  const creates = requests.filter(req => req.method === "CloudCreate").length;
  await page.goto(`http://127.0.0.1:${computer.httpServer.address().port}`);
  await page.waitFor('document.querySelector(".cmp-root") && window.__zuse.state.localDeviceId === "dev-local"', 20000);
  assert.equal(await page.eval('!!document.querySelector(".ob")'), false, "a computer has no hosted onboarding");
  await page.waitFor('document.querySelectorAll(\'.sb-row-open[aria-label$=", cloud"]\').length >= 3', 20000);
  await page.waitFor('document.querySelector(\'.cmp-tray-chip[aria-label="Computer"]\')?.textContent.includes("This computer")');
  await page.click('.cmp-tray-chip[aria-label="Computer"]');
  await page.waitFor('[...document.querySelectorAll(".cmp-menu-row")].some(row => row.textContent.trim() === "Cloud")');
  await page.eval('[...document.querySelectorAll(".cmp-menu-row")].find(row => row.textContent.trim() === "Cloud").click()');
  await page.waitFor('document.querySelector(".cmp-heading")?.textContent === "What should we build in example/web?" && document.querySelector(\'.cmp-tray-chip[aria-label="Computer"]\')?.textContent.includes("Cloud")');
  await page.eval('(() => { const input = document.querySelector(".cmp-input"); input.value = "Tidy the README"; input.dispatchEvent(new InputEvent("input", { bubbles: true })); })()');
  await page.waitFor('document.querySelector(".cmp-send").getAttribute("aria-disabled") === "false"');
  await shot("11-computer-cloud");
  await page.click(".cmp-send");
  await page.waitFor('window.__zuse.view.route.kind === "cloudTask"', 20000);
  assert.equal(requests.filter(req => req.method === "CloudCreate").length, creates + 1);
  assert.equal(requests.filter(req => req.method === "CloudCreate").at(-1).params.firstMessage, "Tidy the README", "a computer's composer starts cloud chats too");
  assert.deepEqual(page.errors, [], "the computer scenario logs no errors");

  console.log("web workspace ok: cloud or computer, sign-in, plan, GitHub, repositories, agents, configure with an agent, regular sidebar and composer on Cloud, pending rows, search, Activity, Cloud on a computer, per-account setup and mobile layout");
} catch (error) {
  console.error(requests.map(req => req.method), page?.errors, await page?.eval('document.body.innerText'));
  throw error;
} finally {
  await page?.close();
  await computer?.close();
  for (const socket of sockets.clients) socket.terminate();
  sockets.close();
  await server.close();
}
