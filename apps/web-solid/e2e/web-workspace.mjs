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
const agents = [{ id: "claude", name: "Claude", defaultModel: "opus", models: [{ id: "opus", label: "Opus 5.5" }, { id: "sonnet", label: "Sonnet 5.5" }] }];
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
const section = 'document.querySelector(".ww-nav [aria-current=page]")?.textContent.trim()';
const clickText = text => page.eval(`[...document.querySelectorAll("button")].find(button => button.textContent.trim() === ${JSON.stringify(text)}).click()`);
const shot = async (name, theme = "dark") => { if (!shots) return; await page.eval(`document.documentElement.dataset.theme = "${theme}"`); await page.screenshot(join(shots, `${name}.png`)); };
const desktop = () => page.call("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
const mobile = () => page.call("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 1, mobile: true });
let page;
try {
  page = await openBrowser(url);
  await page.eval('localStorage.setItem("zuse.computer-workspaces.v1", JSON.stringify([{ id: "primary", label: "Old computer", recipe: { kind: "paired", pairId: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" } }])); sessionStorage.removeItem("zuse.computer-workspaces.v1.pending")');
  await page.goto(url);
  await page.eval('document.documentElement.dataset.theme = "dark"');

  // 1. Sign-in
  await page.waitFor('document.querySelector("#web-signin-title") && !document.querySelector(".web-signin-primary").disabled');
  assert.equal(await page.eval('!!document.querySelector("input[type=url]")'), false, "hosted sign-in never asks for a computer link");
  assert.equal(await page.eval('document.querySelector("#web-signin-title").textContent'), "Sign in to Zuse");
  await shot("01-signin");
  await shot("01-signin-light", "light");
  await page.click(".web-signin-primary");

  // 2. First use: composer, toolbar and checklist
  await page.waitFor('document.querySelector(".ww-nav")');
  assert.equal(await page.eval(section), "Tasks");
  assert.equal(await page.eval('!!document.querySelector(".st-page")'), false, "sign-in opens the workspace, not Settings");
  await page.waitFor('document.querySelector(".ws-setup-count")?.textContent === "1/5"');
  assert.equal(await page.eval('document.querySelectorAll(".ws-setup-steps li").length'), 4, "completed steps leave the list");
  assert.equal(await page.eval('!!document.querySelector(".sb .ws-setup")'), true, "the checklist stays in the sidebar");
  await page.waitFor('[...document.querySelectorAll(".wt-pill")].some(pill => pill.textContent.includes("Connect a repository"))');
  assert.equal(await page.eval('document.querySelector(".wt-send").disabled'), true, "a task cannot start without a repository");
  await page.waitFor('document.querySelector(".ww-env")?.textContent.includes("No environment")');
  await shot("02-first-use");

  // 3. Repositories: GitHub not connected yet; visiting a step never completes it
  await page.click('.ws-setup-steps button[data-current]');
  await page.waitFor(`${section} === "Repositories"`);
  await page.waitFor('[...document.querySelectorAll(".pc-row-title")].some(title => title.textContent === "Connect GitHub")');
  assert.equal(await page.eval('document.querySelector(".ws-setup-count").textContent'), "1/5", "visiting a step does not complete it");
  await shot("03-repositories-empty");

  // Dismissal is saved per account.
  await page.click(".ws-setup-dismiss");
  await page.waitFor('!document.querySelector(".ws-setup")');
  await page.goto(url);
  await page.waitFor('document.querySelector(".ww-nav")');
  await page.waitFor('window.__zuse.state.account?.user?.id === "web-user-a"');
  assert.equal(await page.eval('!!document.querySelector(".ws-setup")'), false, "dismissal survives a reload");

  // Sidebar shortcuts and toolbar sections.
  await clickText("New project");
  await page.waitFor(`${section} === "Repositories"`);
  await clickText("New thread");
  await page.waitFor(`${section} === "Tasks"`);
  await page.click('.ww-nav button[data-section="usage"]');
  await page.waitFor(`${section} === "Usage"`);

  // Another account starts on Tasks with its own checklist and data.
  user = { id: "web-user-b", email: "b@example.test" }; publish();
  await page.waitFor(`${section} === "Tasks"`);
  assert.ok(requests.filter(req => req.method === "CloudWorkspaces").some(req => req.params.expectedAccountId === "web-user-b"), "account changes reload account-bound data");
  await page.waitFor('document.querySelector(".ws-setup-count")?.textContent === "1/5"');

  // 6. Mobile first use: the checklist lives in the drawer, so the toolbar offers it.
  await mobile();
  await page.waitFor('document.querySelector(".ww-setup")');
  assert.ok(await page.eval('document.documentElement.scrollWidth <= innerWidth'));
  await shot("06-mobile-first-use");
  await desktop();

  // 3b. Connected GitHub with a repository, plan chosen.
  Object.assign(fixture, { github: true, repos: true, subscribed: true });
  await page.goto(url);
  await page.waitFor('document.querySelector(".ww-nav")');
  await page.click('.ww-nav button[data-section="projects"]');
  await page.waitFor('document.querySelector(".wr-repo-name")?.textContent === "example/web"');
  await page.waitFor('[...document.querySelectorAll(".pc-row-title")].some(title => title.textContent === "Ready to prepare")');
  await page.waitFor('document.querySelector(".ws-setup-count")?.textContent === "3/5"');
  await shot("03-repositories-connected");

  // 4. Environment: preparing, failed, ready.
  Object.assign(fixture, { image: "building", phase: "prepare" });
  await page.goto(url);
  await page.waitFor('document.querySelector(".ww-nav")');
  await page.click('.ww-nav button[data-section="projects"]');
  await page.waitFor('document.querySelector(".wr-build-step")?.textContent === "Step 2 of 4"');
  await page.waitFor('document.querySelector(".ww-env")?.dataset.tone === "busy"');
  await page.waitFor('document.querySelector(\'.ws-setup-steps button[data-step="environment"][data-state="busy"]\')');
  await shot("04-environment-preparing");
  await page.click('.ww-nav button[data-section="chats"]');
  await page.waitFor('document.querySelector(".wt-hint")?.textContent.includes("Preparing the environment")');
  assert.equal(await page.eval('document.querySelector(".wt-send").disabled'), true, "tasks wait for a prepared environment");
  await shot("04-composer-preparing");

  Object.assign(fixture, { image: "failed", phase: null });
  await page.goto(url);
  await page.waitFor('document.querySelector(".ww-nav")');
  await page.click('.ww-nav button[data-section="projects"]');
  await page.waitFor('[...document.querySelectorAll(".pc-row-title")].some(title => title.textContent.includes("Environment build failed"))');
  await page.waitFor('document.querySelector(".ww-env")?.dataset.tone === "error"');
  await shot("04-environment-failed");

  Object.assign(fixture, { image: "ready" });
  await page.goto(url);
  await page.waitFor('document.querySelector(".ww-nav")');
  await page.click('.ww-nav button[data-section="projects"]');
  await page.waitFor('[...document.querySelectorAll(".pc-row-title")].some(title => title.textContent.includes("Environment ready"))');
  await page.waitFor('document.querySelector(".ws-setup-count")?.textContent === "4/5"');
  await shot("04-environment-ready");

  // The last step focuses the composer, which can now start a task.
  await page.click('.ws-setup-steps button[data-current]');
  await page.waitFor('document.activeElement?.matches(".wt-input")');
  await page.eval('(() => { const input = document.querySelector(".wt-input"); input.value = "Fix the login redirect loop"; input.dispatchEvent(new InputEvent("input", { bubbles: true })); })()');
  await page.waitFor('!document.querySelector(".wt-send").disabled');
  await shot("02-composer-ready");

  // 5. Existing tasks; the checklist leaves once every step is done.
  Object.assign(fixture, { tasks: true });
  await page.goto(url);
  await page.waitFor('document.querySelectorAll(".wt-rows .wt-row").length === 4');
  await page.waitFor('!document.querySelector(".ws-setup")');
  assert.equal(await page.eval('document.querySelector(".wt-row .wt-row-repo").textContent'), "example/web");
  await shot("05-tasks");
  await shot("05-tasks-light", "light");
  await mobile();
  assert.ok(await page.eval('document.documentElement.scrollWidth <= innerWidth'), "tasks fit a narrow viewport");
  await shot("06-mobile-tasks");
  await page.click('.ww-nav button[data-section="projects"]');
  await page.waitFor('document.querySelector(".wr-repo-name")');
  assert.ok(await page.eval('document.documentElement.scrollWidth <= innerWidth'), "repositories fit a narrow viewport");
  await shot("06-mobile-repositories");
  await desktop();

  // 5b. A failed refresh keeps the composer and offers a retry.
  fixture.tasksFail = true;
  await page.click('.ww-nav button[data-section="chats"]');
  await page.click('button[aria-label="Refresh tasks"]');
  await page.waitFor('document.querySelector(".wt-row[role=alert]")?.textContent.includes("temporarily unavailable")');
  await shot("05-tasks-error");
  fixture.tasksFail = false;

  // Signing out returns to sign-in.
  user = null; publish();
  await page.waitFor('document.querySelector("#web-signin-title")');
  assert.equal(await page.eval('!!document.querySelector(".ww-nav")'), false);
  await mobile();
  assert.ok(await page.eval('document.documentElement.scrollWidth <= innerWidth'), "sign-in fits a narrow viewport");
  await shot("06-mobile-signin");
  await page.eval('document.documentElement.dataset.theme = "light"');
  assert.equal(await page.eval('getComputedStyle(document.querySelector(".web-signin")).boxShadow'), "none");
  assert.equal(requests.some(req => ["CloudBillingCheckout", "CloudPrepaidCheckout", "CloudWorkspaceCreate", "CloudProjectConnect", "CloudImageBuild", "CloudGithubInstall"].includes(req.method)), false, "browsing does not provision, purchase or connect");
  assert.deepEqual(page.errors, []);
  console.log("web workspace ok: sign-in, checklist, repositories, environment states, tasks, errors, account changes and mobile layout");
} catch (error) {
  console.error(requests.map(req => req.method), page?.errors, await page?.eval('document.body.innerText'));
  throw error;
} finally {
  await page?.close();
  for (const socket of sockets.clients) socket.terminate();
  sockets.close();
  await server.close();
}
