// Sets up single sign-on for a workspace, requires it, and reads the audit log, photographing each step.
// The web app, the engines and the cloud API are the real builds. The directory (WorkOS) is the local
// stand-in of scripts/acceptance/team-live, so no identity provider is contacted.
// The Workspace page is part of the hosted layout, which a local engine doesn't offer, so the session
// check's answer is changed to say this is the hosted app. Its sign-in needs the hosted server, so the
// script starts that one request on the engine itself.
// Needs zuse-cloud-api, zuse-cli and zuse-cloud-guest built with `local-acceptance`, and PostgreSQL.
// Run: node e2e/capture-sso-audit.mjs   (ZUSE_PREVIEW_OUT sets the folder)
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { buildApp, openBrowser, repo, startEngine } from "./harness.mjs";

const out = process.env.ZUSE_PREVIEW_OUT ?? join(repo, "artifacts/web-sso-audit");
mkdirSync(out, { recursive: true });
const state = mkdtempSync(join(tmpdir(), "zuse-sso-"));
const PORT = 18940, API = `http://127.0.0.1:${PORT}`, DIRECTORY = `http://127.0.0.1:${PORT + 1}`, ORG = "org_team_live";
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const until = async (what, check, timeout = 60_000) => {
  for (const end = Date.now() + timeout; Date.now() < end; await sleep(200)) { const value = await Promise.resolve().then(check).catch(() => null); if (value) return value; }
  throw new Error(`Timed out: ${what}`);
};
const fixture = (path, body) => fetch(`${DIRECTORY}/fixture/${path}`, body && { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) }).then(answer => answer.json());

let stack, assets;
const open = [];
const cleanup = async () => {
  for (const { page, engine } of open) { await page?.close().catch(() => {}); await engine.close().catch(() => {}); }
  if (stack && stack.exitCode === null) { stack.kill("SIGTERM"); await Promise.race([new Promise(resolve => stack.once("exit", resolve)), sleep(20_000)]); }
  spawnSync("pg_ctl", ["-D", join(state, "postgres/data"), "-m", "immediate", "stop"]);
  rmSync(state, { recursive: true, force: true });
  if (assets) rmSync(assets, { recursive: true, force: true });
};

/** One person's own computer: a real engine signed in as them, and the web app open on it. */
async function person(name, { browser = true } = {}) {
  const session = await fixture(`sign-in/${name}`);
  const engine = await startEngine({
    assets,
    env: {
      ZUSE_API_URL: API, ZUSE_CLOUD_API_URL: API, ZUSE_LOCAL_DIRECTORY_ORIGIN: DIRECTORY, ZUSE_WORKOS_CLIENT_ID: "client_team_live",
      ZUSE_ALLOW_LOOPBACK_ACCOUNT_HTTP: "1", DO_NOT_TRACK: "1",
      // Nothing here may reach a real service, whatever else is misconfigured.
      NO_PROXY: "127.0.0.1", no_proxy: "127.0.0.1", HTTPS_PROXY: "http://127.0.0.1:1", HTTP_PROXY: "http://127.0.0.1:1", https_proxy: "http://127.0.0.1:1", http_proxy: "http://127.0.0.1:1",
    },
    prepare: profile => {
      mkdirSync(join(profile, "account"), { recursive: true });
      writeFileSync(join(profile, "account/session.json"), JSON.stringify({ refreshToken: session.refresh_token, user: { id: session.user.id, email: session.user.email, name: session.user.first_name } }));
    },
  });
  const me = { name, engine };
  open.push(me);
  if (!browser) return me;
  // A page is bound to the workspace it connected in, so the shared one is opened first.
  await until("the workspace", async () => {
    const account = await engine.rpc("CloudAccountStatus");
    if (account.orgId === ORG) return true;
    await engine.rpc("SelectOrg", { organizationId: ORG });
  });
  const page = (me.page = await openBrowser("about:blank"));
  page.on("Fetch.requestPaused", ({ requestId }) => void page.call("Fetch.fulfillRequest", { requestId, responseCode: 200, responseHeaders: [{ name: "content-type", value: "application/json" }], body: Buffer.from(JSON.stringify({ controllerReady: true })).toString("base64") }));
  await page.call("Fetch.enable", { patterns: [{ urlPattern: "*/api/session/check" }] });
  await page.goto(engine.url);
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced`, 60_000);
  Object.assign(me, {
    has: text => page.waitFor(`document.body.innerText.includes(${JSON.stringify(text)})`, 30_000),
    press: async (label, scope = "document") => {
      const find = `[...(${scope}).querySelectorAll('button,[role=menuitem],[role=switch],input[role=switch],[role=tab]')].find(b => b.textContent.trim() === ${JSON.stringify(label)} || b.getAttribute('aria-label') === ${JSON.stringify(label)})`;
      await page.waitFor(`(() => { const b = ${find}; return !!b && !b.disabled; })()`, 30_000).catch(() => { throw new Error(`${name}: no button "${label}"`); });
      await page.eval(`${find}.click()`);
    },
    security: `document.querySelector('section[aria-label="Security"]')`,
    shot: async (file, theme = "light") => {
      await page.eval(`document.documentElement.dataset.theme = ${JSON.stringify(theme)}`);
      await page.eval(`document.querySelector('section[aria-label="Security"]')?.scrollIntoView({ block: "center" })`);
      await sleep(400);
      await page.screenshot(join(out, `${file}.png`));
      console.log("captured", file);
    },
    /** Sign in again through the workspace's identity provider: the person signs in, and the engine hears back. */
    signInThroughProvider: async () => {
      const { url } = await engine.rpc("CloudAccountSignIn", { browser: true, organizationId: ORG });
      assert.equal(new URL(url).searchParams.get("organization_id"), ORG);
      const answer = await fetch(`${url}&account=${name}`, { headers: { "User-Agent": "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_5) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36" } });
      assert.equal(answer.status, 200, await answer.text());
      await page.waitFor("!window.__zuse.state.account?.login", 30_000);
    },
    /** Back to this tab from the one setup opened in. */
    back: async () => { await page.call("Page.bringToFront"); await page.waitFor("document.visibilityState === 'visible'"); await page.eval("window.dispatchEvent(new Event('focus'))"); },
  });
  return me;
}

/** Opens Settings → Workspace on the shared workspace. */
async function settings(me) {
  const { page } = me;
  await me.press("Settings");
  await me.press("Workspace");
  await page.waitFor(`document.querySelector('.ws-head h2') || document.body.innerText.includes("requires single sign-on")`, 60_000);
  if (!(await page.eval(`document.body.innerText.includes("Team Live requires") || document.querySelector('.ws-head h2')?.textContent === "Team Live"`))) {
    const row = `[...document.querySelectorAll('section[aria-label="Your workspaces"] .pc-row')].find(row => row.textContent.includes("Team Live"))`;
    await page.waitFor(row);
    await me.press("Switch", row);
  }
  await page.waitFor(`document.body.innerText.includes("Team Live requires") || document.querySelector('.ws-head h2')?.textContent === "Team Live"`, 60_000);
}

try {
  assets = buildApp();
  const target = process.env.CARGO_TARGET_DIR ?? join(repo, "target");
  stack = spawn("python3", [join(repo, "scripts/acceptance/team-live/launch.py"), "--no-build", "--api-only"], {
    env: { ...process.env, CARGO_TARGET_DIR: target, ZUSE_TEAM_LIVE_STATE: join(state, "stack"), ZUSE_TEAM_LIVE_POSTGRES: join(state, "postgres"), ZUSE_TEAM_LIVE_PORT: String(PORT), ZUSE_TEAM_LIVE_DATABASE: "zuse_team_live_sso" },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let log = "";
  for (const stream of [stack.stdout, stack.stderr]) stream.on("data", data => (log += data));
  await until("the cloud API", () => { if (stack.exitCode !== null) throw (log = `stack exited\n${log}`); return log.includes("Loopback API ready"); }, 180_000).catch(error => { throw new Error(`${error.message}\n${log.slice(-4000)}`); });

  // An admin, before anything is set up.
  const eli = await person("eli");
  await settings(eli);
  await eli.has("Verify a domain first");
  await eli.shot("01-security-before-setup");

  await eli.press("Add domain");
  await eli.page.waitFor("!!document.querySelector('[role=dialog] input')");
  await eli.page.eval("document.querySelector('[role=dialog] input').focus()");
  await eli.page.type("example.test");
  await eli.shot("02-add-domain");
  await eli.press("Add domain", "document.querySelector('[role=dialog]')");
  await eli.has("workos-verification=");
  await eli.shot("03-domain-waiting-for-dns");
  await fixture("sso/publish", { domain: "example.test" });
  await eli.press("Verify");
  await eli.has("Not set up yet");
  await eli.shot("04-domain-verified");

  // The setup pages are the directory's own; the stand-in answers with a link that goes nowhere.
  await eli.press("Configure");
  await eli.page.waitFor(`!document.querySelector('section[aria-label="Security"] [aria-busy="true"]')`);
  await fixture("sso/connect", { organization: ORG });
  await eli.back();
  await eli.has("Okta (SAML) · Active");
  await eli.shot("05-identity-provider-active");

  // Eli tries it first, then requires it.
  await eli.press("Require single sign-on");
  await eli.has("Require single sign-on?");
  await eli.shot("06-require-sso-warning");
  await eli.signInThroughProvider();
  await eli.back();
  await eli.page.waitFor(`!document.body.innerText.includes("You're not signed in with single sign-on yourself")`, 30_000);
  // The new session reopens the page, so the switch is pressed again.
  if (!(await eli.page.eval("!!document.querySelector('[role=dialog]')"))) await eli.press("Require single sign-on", eli.security);
  await eli.page.waitFor("!!document.querySelector('[role=dialog]')");
  await eli.press("Require single sign-on", "document.querySelector('[role=dialog]')");
  await eli.has("Owners can always open these settings.");
  await eli.press("Let people on your domains join");
  await eli.page.waitFor(`!!document.querySelector('[aria-label^="Role for people who join"]')`);
  await eli.shot("07-sso-required");

  // A developer on the domain has to sign in again.
  const dana = await person("dana");
  await settings(dana);
  await dana.has("Team Live requires single sign-on");
  await dana.shot("08-member-must-sign-in");
  await dana.signInThroughProvider();
  await dana.page.waitFor(`document.querySelector('.ws-head h2')?.textContent === "Team Live"`, 60_000);
  await dana.has("Owners and admins manage who's in this workspace");
  assert.equal(await dana.page.eval(`!!${dana.security}`), false, "a developer never sees Security");
  await dana.shot("09-non-admin-page");

  // Someone new on the domain joins without an invitation.
  const fay = await person("fay", { browser: false });
  const signIn = await fay.engine.rpc("CloudAccountSignIn", { browser: true, organizationId: ORG });
  await fetch(`${signIn.url}&account=fay`);
  await until("Fay joining", async () => {
    const list = await fay.engine.rpc("CloudWorkspaceList", { includePersonal: true, expectedAccountId: "user_fay", expectedOrganizationId: null });
    return list.data.workspaces.find(row => row.id === ORG && row.role === "member");
  });

  // The owner gets in without it, which is recorded.
  const alice = await person("alice");
  await settings(alice);
  await alice.has("Members on your domains sign in through your identity provider");
  await fixture("sso/refused", { email: "mallory@example.test" });
  await alice.press("View", alice.security);
  // Sign-ins are copied from the directory every half minute.
  await until("the copied sign-ins", async () => {
    await alice.press("Back to workspace settings"); await alice.press("View", alice.security); await sleep(1500);
    return alice.page.eval(`document.body.innerText.includes("mallory@example.test") && document.body.innerText.includes("macOS")`);
  }, 90_000);
  await alice.shot("10-audit-log");

  const choose = async (label, choice) => {
    await alice.page.press(`[aria-label^="${label}:"]`);
    // Menu items answer to the keyboard, not to a bare click event.
    const item = `[...document.querySelectorAll('[role=menuitem]')].find(row => row.textContent.trim() === ${JSON.stringify(choice)})`;
    await alice.page.waitFor(`!!${item}`);
    await alice.page.eval(`(() => { const row = ${item}; row.focus(); row.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true })); })()`);
    await alice.page.waitFor(`document.querySelector('[aria-label^="${label}:"]').textContent.includes(${JSON.stringify(choice)})`);
    await alice.page.waitFor(`!document.querySelector('.pc-card[aria-busy="true"]')`);
    await sleep(300);
  };
  await choose("Activity", "Single sign-on");
  await choose("Person", "Eli");
  await alice.has("Eli");
  await alice.shot("11-audit-log-filtered");
  const downloads = join(state, "downloads");
  mkdirSync(downloads);
  await alice.page.call("Page.setDownloadBehavior", { behavior: "allow", downloadPath: downloads });
  await alice.press("Export CSV");
  await alice.has("Exported");
  await alice.shot("12-audit-log-exported");
  const file = await until("the CSV", () => readdirSync(downloads).find(name => name.endsWith(".csv")));
  const csv = readFileSync(join(downloads, file), "utf8").trim().split("\n");
  assert.match(file, /^team-live-audit-log-\d{4}-\d{2}-\d{2}\.csv$/);
  assert.match(csv[0], /^time,person,email,person_id,action,summary,target/);
  assert.ok(csv.length > 4 && csv.slice(1).every(line => line.includes("user_eli")), csv.join("\n"));
  console.log(`exported ${file}:\n${csv.join("\n")}`);

  await alice.press("Back to workspace settings");
  await alice.has("Owners can always open these settings.");
  await alice.shot("13-security-dark", "dark");
  for (const { name, page } of open) assert.deepEqual((page?.errors ?? []).filter(text => !/Failed to load resource/.test(text)), [], name);
} catch (error) {
  const last = open.at(-1);
  await last?.page?.screenshot(join(out, "failed.png")).catch(() => {});
  console.error(await last?.page?.eval("document.body.innerText").catch(() => ""));
  throw error;
} finally {
  await cleanup();
}
