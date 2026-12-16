// Walks sign-up and onboarding in the hosted app like a new person would, checking and photographing each step.
// Run: node e2e/capture-onboarding.mjs [dark|light]   (ZUSE_PREVIEW_OUT sets the folder)
import { createServer } from "vite";
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const theme = process.argv[2] === "light" ? "light" : "dark";
const out = `${process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/web-onboarding", import.meta.url).pathname}/${theme}`;
mkdirSync(out, { recursive: true });
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, logLevel: "error", server: { host: "127.0.0.1", port: 0, hmr: false, watch: null } });
await server.listen();
let page, count = 0;
const title = text => `document.querySelector('.ob-title, .ob-dialog-title')?.textContent === ${JSON.stringify(text)}`;
const button = label => `[...document.querySelectorAll('button')].find(b => b.textContent.trim() === ${JSON.stringify(label)} || b.getAttribute('aria-label') === ${JSON.stringify(label)})`;
const press = async label => { await page.waitFor(`(() => { const b = ${button(label)}; return !!b && !b.disabled; })()`); await page.eval(`${button(label)}.click()`); };
const shot = async name => { await new Promise(r => setTimeout(r, 250)); await page.screenshot(`${out}/${String(++count).padStart(2, "0")}-${name}.png`); };
const type = async (selector, text) => { await page.eval(`(() => { const e = document.querySelector(${JSON.stringify(selector)}); e.focus(); e.select?.(); })()`); await page.type(text); };
try {
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/hosted.html`, { width: 1440, height: 900 });
  await page.waitFor("!!window.hosted", 60000);
  await page.eval(`document.documentElement.dataset.theme = '${theme}'`);

  await page.waitFor(title("Sign in to Zuse"));
  await shot("sign-in");
  await press("Connect to Zuse on your own computer instead");
  await page.waitFor(title("Connect your computer"));
  await shot("your-computer");
  await press("Back");

  // A new person: no workspace yet.
  await page.eval("hosted.account({ signedIn: true })");
  await page.waitFor(title("Name your workspace"));
  assert.equal(await page.eval("document.querySelector('[aria-label=\"Workspace name\"]').value"), "Ada Lovelace");
  await type('[aria-label="Workspace name"]', "Acme");
  await shot("name-workspace");
  await press("Continue");
  await page.waitFor(title("Invite your team"));
  await shot("invite");
  await type('[aria-label="Email addresses"]', "grace@acme.dev, alan@acme.dev,");
  await page.waitFor(button("Send 2 invitations"));
  await shot("invite-people");
  await press("Send 2 invitations");
  await page.waitFor(title("Invitations sent"));
  await shot("invitations-sent");
  await press("Continue");

  await page.waitFor(title("Connect GitHub"));
  await shot("connect-github");
  await press("Continue with GitHub");
  await page.waitFor("!!document.querySelector('.ob-dialog')");
  await shot("github-waiting");
  await page.eval("hosted.change({ githubState: 'choosing' })");
  await page.waitFor("document.querySelector('.ob-dialog')?.textContent.includes('Signed in as ada')");
  await shot("github-choose-account");
  await press("Connect");
  await page.waitFor(title("Choose repositories"));
  await page.waitFor("document.querySelectorAll('.ob-choice').length >= 4");
  await page.eval("document.querySelectorAll('.ob-choice')[0].click(); document.querySelectorAll('.ob-choice')[1].click()");
  await shot("choose-repositories");
  await press("Add 2 repositories");

  await page.waitFor(title("Bring your AI subscriptions"));
  await shot("ai-subscriptions");
  await press("Connect Codex");
  await page.waitFor("document.querySelector('.ob-dialog')?.textContent.includes('QX7F-19KD')");
  await shot("connect-codex");
  await page.eval("hosted.change({ agents: ['codex'], login: { ...hosted.world.login, state: 'connected' } })");
  await page.waitFor("!document.querySelector('.ob-dialog')");
  await press("Connect Claude Code");
  await page.waitFor("!!document.querySelector('.ob-dialog input')");
  await shot("connect-claude");
  await type(".ob-dialog input", "fixture-token");
  await page.eval("[...document.querySelectorAll('.ob-dialog .ob-primary')][0].click()");
  await page.waitFor("!document.querySelector('.ob-dialog') && document.querySelectorAll('.ob-connected').length === 2");
  await shot("subscriptions-connected");
  await press("Continue");

  await page.waitFor(title("Work from anywhere"));
  await shot("work-from-anywhere");
  await press("Continue");
  await page.waitFor(title("Choose a plan for Cloud"));
  await page.waitFor("document.querySelectorAll('.ob-plan').length === 3");
  await shot("choose-plan");
  await page.eval("hosted.change({ checkoutFails: true })");
  await press("Start for $1");
  await page.waitFor("!!document.querySelector('.ob-alert')");
  await shot("checkout-failed");
  await page.eval("hosted.change({ checkoutFails: false })");
  await press("Try again");
  await page.waitFor(title("Finish checkout in your browser"));
  assert.ok(await page.eval("hosted.opened.includes('https://checkout.example.test/session')"), "checkout opens in the tab from the click");
  const keys = await page.eval("hosted.requests.filter(r => r.method === 'CloudBillingCheckout').map(r => r.params.idempotencyKey)");
  assert.equal(new Set(keys).size, 1, "a retried checkout keeps its key");
  await shot("checkout-waiting");
  await page.eval("hosted.change({ subscribed: true })");
  await page.waitFor(title("Cloud is ready"));
  await shot("plan-active");
  await press("Set up your base computer");
  await page.waitFor(title("This is your base computer"));
  await page.waitFor("document.querySelector('.ob-pill')?.textContent === 'Building'");
  assert.equal(await page.eval("hosted.requests.filter(r => r.method === 'CloudMachineSave').length"), 1, "one build is asked for");
  await shot("base-computer-building");
  await page.eval("hosted.change({ image: { state: 'failed', error: 'user_image_setup_failed' } })");
  await page.waitFor("document.querySelector('.ob-pill')?.textContent === 'Failed'");
  await shot("base-computer-failed");
  await press("Try again");
  await page.eval("hosted.change({ image: { state: 'ready' } })");
  await page.waitFor("document.querySelector('.ob-pill')?.textContent === 'Ready'");
  await shot("base-computer-ready");
  await press("Open the setup chat");
  await page.waitFor("!document.querySelector('.ob') && document.querySelector('.cmp-input')?.value.startsWith('Set up my base computer for')");
  await shot("setup-chat-drafted");
  assert.equal(await page.eval("hosted.requests.filter(r => r.method === 'CloudCreate').length"), 0, "the setup chat is drafted, not sent");

  // The tour starts by itself once, on the setup chat.
  const step = text => `document.querySelector('.tour-title')?.textContent === ${JSON.stringify(text)}`;
  for (const [text, name] of [["Your setup chat", "tour-setup-chat"], ["Chats and projects", "tour-chats"], ["Start a new chat", "tour-new-chat"], ["Pick the agent", "tour-agent"], ["Your workspace", "tour-workspace"], ["Settings", "tour-settings"]]) {
    await page.waitFor(step(text));
    await shot(name);
    await press(name === "tour-settings" ? "Done" : "Next");
  }
  await page.waitFor("!document.querySelector('.tour-layer')");

  // Reload: someone who finished never sees setup again.
  await page.eval("hosted.publish()");
  assert.equal(await page.eval("!!document.querySelector('.ob')"), false);

  // "Not now" on the plan ends with a first task.
  const ready = "workspaces: [{ id: 'org_acme', name: 'Acme', role: 'owner' }], github: true, projects: ['acme/storefront', 'acme/api'], agents: ['codex']";
  await page.eval(`hosted.account({ signedIn: true, trial: false, ${ready} })`);
  await page.waitFor(title("Choose repositories"));
  await shot("returning-choose-repositories");
  await press("Continue");
  await page.waitFor(title("Bring your AI subscriptions"));
  await press("Continue");
  await press("Continue");
  await page.waitFor(title("Choose a plan for Cloud"));
  await page.waitFor("document.querySelectorAll('.ob-plan').length === 3");
  await shot("choose-plan-no-trial");
  await press("Not now");
  await page.waitFor(title("Give your agent its first job"));
  await shot("first-task");
  await press("Start task");
  await page.waitFor("document.querySelector('.cmp-input')?.value.startsWith('Give me a tour')");
  await page.waitFor("!!document.querySelector('.tour-title')");
  await press("Skip tour");
  await page.waitFor("!document.querySelector('.tour-layer')");
  await shot("first-task-drafted");

  // An invited teammate joins instead of creating.
  await page.eval("hosted.account({ signedIn: true, subscribed: true, projects: ['acme/storefront'], invitations: [{ id: 'inv', workspaceName: 'Acme', inviterName: 'Grace Hopper', role: 'member', expiresAt: new Date(Date.now() + 3 * 86400000).toISOString() }] })");
  await page.waitFor(title("Join Acme"));
  await shot("join-invitation");
  await press("Join Acme");
  await page.waitFor(title("Bring your AI subscriptions"));
  await shot("joined-connect-subscriptions");
  await press("Skip");
  await page.waitFor("!document.querySelector('.ob') && !!document.querySelector('.app')");
  await page.waitFor("!!document.querySelector('.tour-title')");
  await press("Skip tour");
  await page.waitFor("!document.querySelector('.tour-layer')");
  await shot("joined-app");

  // Already set up elsewhere: straight to the app.
  await page.eval(`hosted.account({ signedIn: true, subscribed: true, ${ready} })`);
  await page.waitFor("!document.querySelector('.ob') && !!document.querySelector('.app')");
  await shot("app");

  await page.call("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await page.eval("hosted.account({ signedIn: true })");
  await page.waitFor(title("Name your workspace"));
  await shot("phone-name-workspace");
  console.log(out);
  if (page.errors.length) console.log("Page errors:\n" + [...new Set(page.errors)].join("\n"));
} catch (error) {
  await page?.screenshot(`${out}/failure.png`).catch(() => {});
  console.error([...new Set(page?.errors ?? [])].join("\n"));
  throw error;
} finally { await page?.close(); await server.close(); }
