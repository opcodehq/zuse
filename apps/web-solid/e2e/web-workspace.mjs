// Browser-only controller fixture: no local engine, identity provider, or paid compute.
// ZUSE_WEB_SCREENSHOTS=<dir> saves every screen state it walks through.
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
// What the account has set up so far; each test step changes it and reloads.
const fixture = { github: false, repos: false, image: "not-built", phase: null, subscribed: false, tasks: false, tasksFail: false };
const now = Date.now();
const project = { projectId: "project-a", repositoryIdentity: "github.com/example/web", repositoryUrl: "https://github.com/example/web.git", displayName: "example/web", defaultBranch: "main", visibility: "private", state: "ready", createdAt: now, updatedAt: now };
const contextProject = () => ({ projectId: "project-a", providerId: "fixture", displayName: "example/web", defaultBranch: "main", prepared: ["ready", "outdated"].includes(fixture.image) });
const agents = [{ id: "claude-code", name: "Claude Code", defaultModel: "opus", models: [{ id: "opus", label: "Opus 5.5" }, { id: "sonnet", label: "Sonnet 5.5" }] }];
const github = () => fixture.github
  ? { configured: true, user: { login: "octo", name: "Octo", email: "octo@example.test" }, installations: [{ installationId: 1, accountLogin: "example", accountType: "Organization", repositorySelection: "all", suspended: false }], repositories: [{ nameWithOwner: "example/web", httpsUrl: "https://github.com/example/web.git", sshUrl: "", isPrivate: true, defaultBranch: "main", updatedAt: "" }, { nameWithOwner: "example/api", httpsUrl: "https://github.com/example/api.git", sshUrl: "", isPrivate: false, defaultBranch: "trunk", updatedAt: "" }] }
  : { configured: true, user: null, installations: [], repositories: [] };
const build = state => ({ buildId: "b-1", state, mode: "update", active: state === "ready", progressPhase: fixture.phase, errorCode: state === "failed" ? "build-timeout" : null, logText: "cloning repositories\ninstalling agents", runtimeVersion: "2026.12.1", configurationDigest: "sha256:fixture", repositories: [], createdAt: now - 120000, updatedAt: now });
const image = () => ({ state: fixture.image, progressPhase: fixture.phase, errorCode: fixture.image === "failed" ? "build-timeout" : null, repositories: fixture.repos ? [project] : [], builds: fixture.image === "not-built" ? [] : [build(fixture.image)], builtAt: fixture.image === "ready" ? now - 2 * 86400000 : null, updatedAt: now });
const workspaces = () => fixture.tasks ? [
  { workspaceId: "ws-1", chatId: "c-1", initialSessionId: "s-1", branch: "zuse/fix-login-redirect", state: "running", desiredState: "running", statusCode: "ready", revision: 1, title: "Fix the login redirect loop", projectId: "project-a" },
  { workspaceId: "ws-2", chatId: "c-2", initialSessionId: "s-2", branch: "zuse/add-rate-limits", state: "starting", desiredState: "running", statusCode: "starting", revision: 1, title: "Add rate limits to the public API", projectId: "project-a" },
  { workspaceId: "ws-3", chatId: "c-3", initialSessionId: "s-3", branch: "zuse/flaky-tests", state: "paused", desiredState: "paused", statusCode: "paused", revision: 1, title: "Investigate flaky checkout tests", projectId: "project-a" },
  { workspaceId: "ws-4", chatId: "c-4", initialSessionId: "s-4", branch: "zuse/upgrade-deps", state: "failed", desiredState: "running", statusCode: "failed", revision: 1, title: "Upgrade the build toolchain", projectId: "project-a" },
] : [];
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
    if (frame.method === "CloudAccountStatus") {
      accounts.set(socket, frame.id);
      socket.send(JSON.stringify({ id: frame.id, item: accountValue() }));
    } else if (frame.method === "CloudAccountSignIn") {
      user = { id: "web-user-a", email: "a@example.test" };
      send({}); publish();
    } else if (["WatchChats", "WatchSessions", "WatchSpaces", "WatchDevices", "ListRepos", "ListHarnesses", "WatchZappers", "WatchZots"].includes(frame.method)) send([]);
    else if (frame.method === "CloudContext") send({ accountId: user?.id, projects: fixture.repos ? [contextProject()] : [], agentCatalog: { providers: agents } });
    else if (frame.method === "CloudWorkspaces") fixture.tasksFail ? fail("Cloud tasks are temporarily unavailable.") : send({ accountId: user?.id, workspaces: workspaces() });
    else if (frame.method === "CloudBillingEntitlements") send(bound({ entitlements: fixture.subscribed ? [{ offerId: "cloud-starter-v1", status: "active" }] : [] }));
    else if (frame.method === "CloudImage") send(bound(image()));
    else if (frame.method === "CloudProjects") send(bound({ projects: fixture.repos ? [project] : [] }));
    else if (frame.method === "CloudGithubCatalog") send(bound(github()));
    else if (frame.method === "CloudComputerControl") send([]);
    else if (frame.method === "CloudBillingSummary") fixture.subscribed ? send(bound({ currency: "usd", status: "active", periodStart: now - 864000000, periodEnd: now + 1728000000, basePriceMicros: 40000000, includedProviderCostMicros: 35000000, providerCostMicros: 4200000, storageCostMicros: 0, includedUsedMicros: 4200000, includedRemainingMicros: 30800000, overageProviderCostMicros: 0, overageChargeMicros: 0, overageCapMicros: 50000000, markupBasisPoints: 500, currentInvoiceEstimateMicros: 40000000, usageProvisional: true })) : fail("An active cloud billing period is required.");
    else if (frame.method === "CloudBillingUsage") send(bound({ items: [], nextCursor: null }));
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
const count = 'document.querySelector(".sb-setup-count")?.textContent';
const pill = text => `[...document.querySelectorAll(".cmp-pill-title")].some(title => title.textContent.includes(${JSON.stringify(text)}))`;
const clickText = text => page.eval(`[...document.querySelectorAll("button")].find(button => button.textContent.trim() === ${JSON.stringify(text)}).click()`);
const shot = async (name, theme = "dark") => { if (!shots) return; await page.eval(`document.documentElement.dataset.theme = "${theme}"`); await new Promise(resolve => setTimeout(resolve, 500)); await page.screenshot(join(shots, `${name}.png`)); };
const desktop = () => page.call("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
const mobile = () => page.call("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 1, mobile: true });
const reload = async () => { await page.goto(url); await page.waitFor('document.querySelector(".cmp-heading")'); };
let page;
try {
  page = await openBrowser(url);
  await page.eval('localStorage.setItem("zuse.computer-workspaces.v1", JSON.stringify([{ id: "primary", label: "Old computer", recipe: { kind: "paired", pairId: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" } }])); sessionStorage.removeItem("zuse.computer-workspaces.v1.pending")');
  await page.goto(url);
  await page.eval('document.documentElement.dataset.theme = "dark"');

  // 1. Sign-in
  await page.waitFor('document.querySelector("#web-signin-title") && !document.querySelector(".web-signin-primary").disabled');
  assert.equal(await page.eval('!!document.querySelector("input[type=url]")'), false, "hosted sign-in never asks for a computer link");
  await shot("01-signin");
  await page.click(".web-signin-primary");

  // 2. First use: the desktop landing and composer, setup in the sidebar
  await page.waitFor('document.querySelector(".cmp-heading")?.textContent === "What should we build today?"');
  assert.equal(await page.eval('!!document.querySelector(".cmp-card .cmp-input")'), true, "the desktop composer card");
  await page.waitFor(`${count} === "1 of 5"`);
  assert.equal(await page.eval('document.querySelectorAll(".sb-setup-steps li").length'), 4, "completed steps leave the list");
  await page.waitFor(pill("Choose a cloud plan"));
  assert.equal(await page.eval('document.querySelector(".cmp-send").getAttribute("aria-disabled")'), "true", "a task cannot start before setup");
  await page.waitFor('document.querySelector(".sb-cloud-note")?.textContent === "No tasks yet"');
  await shot("02-first-use");

  // Setup steps open Settings → Cloud workspaces; visiting never completes a step.
  await page.click(".sb-setup-steps .sb-nav-row[data-current]");
  await page.waitFor('window.__zuse.view.route.kind === "settings" && document.querySelector(".pc-page")');
  assert.equal(await page.eval(count), "1 of 5", "visiting a step does not complete it");
  await shot("03-settings-plan");

  // Dismissal is saved per account.
  await page.click('.sb-setup button[aria-label="Dismiss setup"]');
  await page.waitFor('!document.querySelector(".sb-setup")');
  await reload();
  await page.waitFor('window.__zuse.state.account?.user?.id === "web-user-a"');
  assert.equal(await page.eval('!!document.querySelector(".sb-setup")'), false, "dismissal survives a reload");
  await clickText("Cloud workspaces");
  await page.waitFor('window.__zuse.view.route.kind === "settings"');
  await clickText("New task");
  await page.waitFor('document.querySelector(".cmp-heading")');

  // Another account gets its own checklist and data.
  user = { id: "web-user-b", email: "b@example.test" }; publish();
  await page.waitFor(`${count} === "1 of 5"`);
  assert.ok(requests.filter(req => req.method === "CloudWorkspaces").some(req => req.params.expectedAccountId === "web-user-b"), "account changes reload account-bound data");

  await mobile();
  assert.ok(await page.eval('document.documentElement.scrollWidth <= innerWidth'));
  await shot("06-mobile-first-use");
  await desktop();

  // 3. GitHub connected, a repository added and a plan chosen: the environment is next.
  Object.assign(fixture, { github: true, repos: true, subscribed: true });
  await reload();
  await page.waitFor(`${count} === "3 of 5"`);
  await page.waitFor(pill("Prepare the environment"));
  await page.click(".sb-setup-steps .sb-nav-row[data-current]");
  await page.waitFor('[...document.querySelectorAll(".pc-row-title")].some(title => title.textContent === "example/web")');
  await shot("03-settings-setup");

  // 4. Environment preparing, failed, ready.
  Object.assign(fixture, { image: "building", phase: "prepare" });
  await reload();
  await page.waitFor(pill("Preparing the environment"));
  await page.waitFor('document.querySelector(\'.sb-setup-steps [data-step="environment"][data-state="busy"]\')');
  await shot("04-environment-preparing");
  // The build finishes while the page stays open: the composer unlocks without a reload.
  Object.assign(fixture, { image: "ready", phase: null });
  await page.waitFor(`!${pill("Preparing the environment")} && !${pill("Prepare the environment")}`, 20000);
  await page.eval('(() => { const input = document.querySelector(".cmp-input"); input.value = "Check"; input.dispatchEvent(new InputEvent("input", { bubbles: true })); })()');
  await page.waitFor('document.querySelector(".cmp-send").getAttribute("aria-disabled") === "false"');

  Object.assign(fixture, { image: "failed", phase: null });
  await reload();
  await page.waitFor(pill("Environment build failed"));
  await page.waitFor('document.querySelector(\'.sb-setup-steps [data-step="environment"][data-state="error"]\')');
  await shot("04-environment-failed");

  Object.assign(fixture, { image: "ready" });
  await reload();
  await page.waitFor(`${count} === "4 of 5"`);
  await page.waitFor('document.querySelector(".cmp-heading")?.textContent === "What should we build in example/web?"');
  await page.click(".sb-setup-steps .sb-nav-row[data-current]");
  await page.waitFor('document.activeElement?.matches(".cmp-input")');
  await page.eval('(() => { const input = document.querySelector(".cmp-input"); input.value = "Fix the login redirect loop"; input.dispatchEvent(new InputEvent("input", { bubbles: true })); })()');
  await page.waitFor('document.querySelector(".cmp-send").getAttribute("aria-disabled") === "false"');
  await shot("04-ready-to-start");

  // 5. Existing tasks live in the sidebar; the checklist leaves once every step is done.
  Object.assign(fixture, { tasks: true });
  await reload();
  await page.waitFor('document.querySelectorAll(".sb-cloud-list .sb-row").length === 4');
  await page.waitFor('!document.querySelector(".sb-setup")');
  await shot("05-tasks");
  await shot("05-tasks-light", "light");
  await mobile();
  await page.waitFor('document.querySelector(\'button[aria-label="Show sidebar"]\')');
  await page.click('button[aria-label="Show sidebar"]');
  await page.waitFor('document.querySelector(".sb-cloud-list .sb-row")?.getBoundingClientRect().width > 0');
  assert.ok(await page.eval('document.documentElement.scrollWidth <= innerWidth'), "tasks fit a narrow viewport");
  await shot("06-mobile-tasks");
  await desktop();

  fixture.tasksFail = true;
  await reload();
  await page.waitFor('document.querySelector(".sb-cloud-note[role=alert]")?.textContent.includes("temporarily unavailable")');
  await shot("05-tasks-error");
  fixture.tasksFail = false;

  // Signing out returns to sign-in.
  user = null; publish();
  await page.waitFor('document.querySelector("#web-signin-title")');
  await mobile();
  assert.ok(await page.eval('document.documentElement.scrollWidth <= innerWidth'), "sign-in fits a narrow viewport");
  await shot("06-mobile-signin");
  await page.eval('document.documentElement.dataset.theme = "light"');
  assert.equal(await page.eval('getComputedStyle(document.querySelector(".web-signin")).boxShadow'), "none");
  assert.equal(requests.some(req => ["CloudBillingCheckout", "CloudPrepaidCheckout", "CloudWorkspaceCreate", "CloudProjectConnect", "CloudImageBuild", "CloudGithubInstall"].includes(req.method)), false, "browsing does not provision, purchase or connect");
  assert.deepEqual(page.errors, []);
  console.log("web workspace ok: sign-in, desktop composer, sidebar tasks and setup, Settings, environment states, errors, account changes and mobile layout");
} catch (error) {
  console.error(requests.map(req => req.method), page?.errors, await page?.eval('document.body.innerText'));
  throw error;
} finally {
  await page?.close();
  for (const socket of sockets.clients) socket.terminate();
  sockets.close();
  await server.close();
}
