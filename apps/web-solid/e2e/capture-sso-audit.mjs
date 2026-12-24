// Sets up single sign-on for a workspace, requires it, signs in through it and reads the audit log, photographing each step.
// The hosted web app, its server and the cloud API are the real builds, and every sign-in is made by pressing the app's own
// buttons. The directory (WorkOS) is the local stand-in of scripts/acceptance/team-live, so no identity provider is contacted.
// The app only runs over HTTPS, so its two addresses resolve to this computer and use a certificate made for the run.
// Needs zuse-cloud-api and zuse-cloud-guest built with `local-acceptance`, the engine's `hosted-browser` example built with
// `test-support`, openssl and PostgreSQL.
// Run: node e2e/capture-sso-audit.mjs   (ZUSE_PREVIEW_OUT sets the folder)
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:https";
import { request } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { buildApp, openBrowser, repo } from "./harness.mjs";

const out = process.env.ZUSE_PREVIEW_OUT ?? join(repo, "artifacts/web-sso-audit");
mkdirSync(out, { recursive: true });
const state = mkdtempSync(join(tmpdir(), "zuse-sso-"));
const PORT = 18940, API = `http://127.0.0.1:${PORT}`, DIRECTORY = `http://127.0.0.1:${PORT + 1}`, ORG = "org_team_live";
const APP_PORT = PORT + 5, SIGN_IN_PORT = PORT + 6, APP = "https://app.example.test", SIGN_IN = "https://signin.directory.test";
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const until = async (what, check, timeout = 60_000) => {
  for (const end = Date.now() + timeout; Date.now() < end; await sleep(200)) { const value = await Promise.resolve().then(check).catch(() => null); if (value) return value; }
  throw new Error(`Timed out: ${what}`);
};
const fixture = (path, body) => fetch(`${DIRECTORY}/fixture/${path}`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) }).then(answer => answer.json());

let assets, signInPage;
const processes = [], open = [], logs = {};
/** Starts a server and waits until it says it is ready. */
async function serve(ready, command, args, env = {}) {
  const child = spawn(command, args, { env: { ...process.env, ...env }, stdio: ["ignore", "pipe", "pipe"] });
  processes.push(child);
  logs[ready] = "";
  for (const stream of [child.stdout, child.stderr]) stream.on("data", data => (logs[ready] += data));
  for (const end = Date.now() + 180_000; !logs[ready].includes(ready); await sleep(200)) if (child.exitCode !== null || Date.now() > end) throw new Error(`${command} did not start\n${logs[ready].slice(-4000)}`);
}
const cleanup = async () => {
  for (const { page } of open) await page.close().catch(() => {});
  signInPage?.closeAllConnections();
  signInPage?.close();
  for (const child of processes.reverse()) if (child.exitCode === null) { child.kill("SIGTERM"); await Promise.race([new Promise(resolve => child.once("exit", resolve)), sleep(20_000)]); if (child.exitCode === null) child.kill("SIGKILL"); }
  spawnSync("pg_ctl", ["-D", join(state, "postgres/data"), "-m", "immediate", "stop"]);
  rmSync(state, { recursive: true, force: true });
  if (assets) rmSync(assets, { recursive: true, force: true });
};

/** One person's own browser on the hosted app, signed in through the directory's page. */
async function person(name, { through } = {}) {
  const page = await openBrowser("about:blank", { args: ["--ignore-certificate-errors", `--host-resolver-rules=MAP app.example.test:443 127.0.0.1:${APP_PORT},MAP signin.directory.test:443 127.0.0.1:${SIGN_IN_PORT}`] });
  let started = 0;
  const find = (label, scope = "document") => `[...(${scope} ?? document.createElement('i')).querySelectorAll('button,[role=menuitem],[role=switch],input[role=switch],[role=tab]')].find(b => b.textContent.trim() === ${JSON.stringify(label)} || b.getAttribute('aria-label') === ${JSON.stringify(label)})`;
  const me = {
    name, page, find,
    says: text => page.eval(`document.body.innerText.includes(${JSON.stringify(text)})`),
    has: text => page.waitFor(`document.body.innerText.includes(${JSON.stringify(text)})`, 30_000).catch(() => { throw new Error(`${name}: never saw "${text}"`); }),
    press: async (label, scope) => {
      await page.waitFor(`(() => { const b = ${find(label, scope)}; return !!b && !b.disabled; })()`, 30_000).catch(() => { throw new Error(`${name}: no button "${label}"`); });
      await page.eval(`${find(label, scope)}.click()`);
    },
    security: `document.querySelector('section[aria-label="Security"]')`,
    dialog: "document.querySelector('[role=dialog]')",
    shot: async (file, theme = "light") => {
      await page.eval(`document.documentElement.dataset.theme = ${JSON.stringify(theme)}`);
      await page.eval(`document.querySelector('section[aria-label="Security"]')?.scrollIntoView({ block: "center" })`);
      await page.eval("document.activeElement?.blur()");
      await sleep(500);
      await page.screenshot(join(out, `${file}.png`));
      console.log("captured", file, new Date().toISOString());
    },
    /** Presses a sign-in button of the app, picks this person on the directory's page, and waits to be back. `organization`: what the app must ask for. */
    signIn: async (label, organization = null, extra = "") => {
      // The server allows one sign-in per quarter of a minute.
      await sleep(Math.max(0, started + 16_000 - Date.now()));
      started = Date.now();
      await me.press(label);
      await page.waitFor(`location.origin === ${JSON.stringify(SIGN_IN)} && document.links.length > 0`, 30_000).catch(() => { throw new Error(`${name}: "${label}" did not open the sign-in page`); });
      const asked = new URL(await page.eval("location.href")).searchParams;
      assert.equal(asked.get("organization_id"), organization, label);
      assert.equal(asked.get("redirect_uri"), `${APP}/app/`);
      await page.eval(`(() => { const link = [...document.links].find(a => a.textContent.toLowerCase() === ${JSON.stringify(name)}); link.href += ${JSON.stringify(extra)}; link.click(); })()`);
      await page.waitFor(`location.origin === ${JSON.stringify(APP)} && !location.search && !!window.__zuse?.state.account?.user && window.__zuse.state.connection.kind === "connected"`, 60_000).catch(() => { throw new Error(`${name}: not signed in after "${label}"`); });
      console.log(`${name}: "${label}" signed in${organization ? " through the identity provider" : ""}`, new Date().toISOString());
    },
    /** Back to this tab from the one setup opened in. */
    back: async () => { await page.call("Page.bringToFront"); await page.waitFor("document.visibilityState === 'visible'"); await page.eval("window.dispatchEvent(new Event('focus'))"); },
  };
  open.push(me);
  await page.call("Network.setUserAgentOverride", { userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36" });
  await page.goto(`${APP}/app/`);
  await me.signIn("Sign in or create an account", null, through ? `&organization_id=${through}` : "");
  return me;
}

/** Opens Settings → Workspace on the shared workspace. */
async function settings(me) {
  const { page } = me;
  await me.press("Settings");
  await me.press("Workspace");
  const here = `document.body.innerText.includes("Team Live requires") || document.querySelector('.ws-head h2')?.textContent === "Team Live"`;
  const row = `[...document.querySelectorAll('section[aria-label="Your workspaces"] .pc-row')].find(row => row.textContent.includes("Team Live"))`;
  await page.waitFor(`${here} || !!${row}`, 60_000);
  if (!(await page.eval(here))) await me.press("Switch", row);
  await page.waitFor(here, 60_000).catch(() => { throw new Error(`${me.name}: Team Live did not open`); });
}

try {
  process.env.ZUSE_WEB_BASE = "/app/";
  assets = buildApp();
  const target = process.env.CARGO_TARGET_DIR ?? join(repo, "target");
  const key = join(state, "key.pem"), certificate = join(state, "certificate.pem");
  execFileSync("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=app.example.test", "-addext", "subjectAltName=DNS:app.example.test,DNS:signin.directory.test", "-keyout", key, "-out", certificate], { stdio: "ignore" });
  await serve("Loopback API ready", "python3", [join(repo, "scripts/acceptance/team-live/launch.py"), "--no-build", "--api-only"], { CARGO_TARGET_DIR: target, ZUSE_TEAM_LIVE_STATE: join(state, "stack"), ZUSE_TEAM_LIVE_POSTGRES: join(state, "postgres"), ZUSE_TEAM_LIVE_PORT: String(PORT), ZUSE_TEAM_LIVE_DATABASE: "zuse_team_live_sso" });
  // Nothing here may reach a real service, whatever else is misconfigured.
  const nowhere = Object.fromEntries(["HTTPS_PROXY", "HTTP_PROXY", "https_proxy", "http_proxy"].map(name => [name, "http://127.0.0.1:1"]));
  await serve("Hosted app ready", join(target, "debug/examples/hosted-browser"), [String(APP_PORT), APP, API, DIRECTORY, SIGN_IN, assets, certificate, key], { ...nowhere, NO_PROXY: "127.0.0.1", no_proxy: "127.0.0.1" });
  signInPage = createServer({ key: readFileSync(key), cert: readFileSync(certificate) }, (incoming, answer) => {
    incoming.pipe(request(`${DIRECTORY}${incoming.url}`, { method: incoming.method, headers: incoming.headers }, reply => { answer.writeHead(reply.statusCode, reply.headers); reply.pipe(answer); }).on("error", () => answer.destroy()));
  });
  await new Promise(resolve => signInPage.listen(SIGN_IN_PORT, "127.0.0.1", resolve));

  // An admin, before anything is set up.
  const eli = await person("eli");
  await settings(eli);
  await eli.has("Verify a domain first");
  await eli.shot("01-before-setup");

  await eli.press("Add domain");
  await eli.page.waitFor(`!!${eli.dialog}?.querySelector('input')`);
  await eli.page.eval(`${eli.dialog}.querySelector('input').focus()`);
  await eli.page.type("example.test");
  await eli.press("Add domain", eli.dialog);
  await eli.has("workos-verification=");
  // The record isn't there, and the directory stops looking.
  await fixture("sso/not-found", { domain: "example.test" });
  await eli.back();
  await eli.has("The record wasn't found");
  await eli.shot("02-domain-record-not-found");
  await fixture("sso/publish", { domain: "example.test" });
  await eli.press("Verify");
  await eli.has("Not set up yet");
  await eli.shot("03-provider-not-set-up");

  // The setup pages are the directory's own; the stand-in answers with a link that goes nowhere.
  await eli.press("Configure");
  await eli.page.waitFor(`!${eli.security}?.querySelector('[aria-busy="true"]')`);
  await fixture("sso/connect", { organization: ORG });
  await eli.back();
  await eli.has("Okta (SAML) · Active");
  await eli.shot("04-provider-active");
  await eli.press("Require single sign-on", eli.security);
  await eli.has("To check first that it works");
  await eli.shot("05-require-warning");
  await eli.press("Cancel", eli.dialog);

  // Eli checks it with the button the warning names, then requires it.
  await eli.signIn("Continue with single sign-on", ORG);
  await settings(eli);
  await eli.has("Okta (SAML) · Active");
  await until("the button to go away", () => eli.page.eval(`!${eli.find("Continue with single sign-on")}`));
  await eli.press("Require single sign-on", eli.security);
  await eli.press("Require single sign-on", eli.dialog);
  await eli.has("Owners can always open these settings.");
  await eli.press("Let people on your domains join");
  await eli.has("New people join as");
  await eli.shot("06-required");
  await eli.press("Remove example.test");
  await eli.has("It's the only verified domain");
  await eli.shot("07-remove-domain");
  await eli.press("Cancel", eli.dialog);

  // A developer on the domain has to sign in again.
  const dana = await person("dana");
  await settings(dana);
  await dana.has("Team Live requires single sign-on");
  await dana.shot("08-member-must-sign-in");
  await dana.signIn("Continue with single sign-on", ORG);
  await settings(dana);
  await dana.has("Owners and admins manage who's in this workspace");
  assert.equal(await dana.page.eval(`!!${dana.security}`), false, "a developer never sees Security");

  // Someone new on the domain joins without an invitation: the sign-in page sent them to their identity provider.
  const fay = await person("fay", { through: ORG });
  await settings(fay);
  await fay.has("You're a Member");

  // The owner gets in without it, sees what that costs, and continues with the same button.
  const alice = await person("alice");
  await settings(alice);
  await alice.has("cloud chats stay closed for you");
  await alice.shot("09-owner-without-single-sign-on");
  await alice.signIn("Continue with single sign-on", ORG);
  await settings(alice);
  await alice.has("Owners can always open these settings.");
  assert.equal(await alice.page.eval(`!!${alice.find("Continue with single sign-on")}`), false, "the owner's session counts now");

  await fixture("sso/refused", { email: "mallory@example.test" });
  await fixture("sso/refused", { email: "someone@elsewhere.test" });
  await alice.press("View", alice.security);
  // Sign-ins are copied from the directory every half minute.
  await until("the copied sign-ins", async () => {
    await alice.press("Back to workspace settings"); await alice.press("View", alice.security); await sleep(1500);
    return (await alice.says("mallory@example.test")) && (await alice.says("Chrome on macOS"));
  }, 90_000);
  assert.equal(await alice.page.eval(`[...document.querySelectorAll('.pc-row')].some(row => row.textContent.includes("Eli") && row.textContent.includes("Refused"))`), false, "Eli was never kept out: his password session's connection only ended");
  assert.equal(await alice.says("someone@elsewhere.test"), false, "other addresses are nobody's business here");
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
  const downloads = join(state, "downloads");
  mkdirSync(downloads);
  await alice.page.call("Page.setDownloadBehavior", { behavior: "allow", downloadPath: downloads });
  await alice.press("Export CSV");
  await alice.has("Exported");
  const file = await until("the CSV", () => readdirSync(downloads).find(name => name.endsWith(".csv")));
  const csv = readFileSync(join(downloads, file), "utf8").trim().split("\n");
  assert.match(file, /^team-live-audit-log-\d{4}-\d{2}-\d{2}\.csv$/);
  assert.match(csv[0], /^time,person,email,person_id,action,summary,target/);
  assert.ok(csv.length > 4 && csv.slice(1).every(line => line.includes("user_eli")), csv.join("\n"));
  console.log(`exported ${file}:\n${csv.join("\n")}`);
  await choose("Person", "Chen");
  await alice.has("Nothing matches");
  await alice.shot("11-audit-log-no-match");

  // Turning it off takes one press, and the directory being away says so.
  await alice.press("Back to workspace settings");
  await alice.press("Require single sign-on", alice.security);
  await alice.has("Members on your domains must sign in through your identity provider.");
  await alice.shot("12-turned-off");
  await alice.shot("13-turned-off-dark", "dark");
  await fixture("sso/outage", { on: true });
  await alice.page.call("Page.reload");
  await alice.page.waitFor(`window.__zuse?.state.connection.kind === "connected"`, 60_000);
  await settings(alice);
  await alice.page.waitFor(`!!${alice.find("Try again", alice.security)}`, 60_000);
  await alice.has("Couldn't load this from the sign-in service");
  await alice.shot("14-could-not-load");
  await fixture("sso/outage", { on: false });
  await alice.press("Try again", alice.security);
  await alice.has("Okta (SAML) · Active");
  assert.equal(await alice.page.eval(`!!${alice.find("Try again", alice.security)}`), false);
  for (const { name, page } of open) assert.deepEqual(page.errors.filter(text => !/Failed to load resource/.test(text)), [], name);
} catch (error) {
  for (const [name, log] of Object.entries(logs)) console.error(`--- ${name}\n${log.slice(-20_000)}`);
  const last = open.at(-1);
  await last?.page.screenshot(join(out, "failed.png")).catch(() => {});
  console.error(await last?.page.eval("location.href + '\\n' + document.body.innerText").catch(() => ""));
  throw error;
} finally {
  await cleanup();
}
