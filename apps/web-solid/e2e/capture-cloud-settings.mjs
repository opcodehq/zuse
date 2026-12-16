// Walks the hosted app's cloud settings pages over the stand-in controller, checking what is sent and photographing each.
// Run: node e2e/capture-cloud-settings.mjs [dark|light]   (ZUSE_PREVIEW_OUT sets the folder)
import { createServer } from "vite";
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const theme = process.argv[2] === "light" ? "light" : "dark";
const out = `${process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/web-cloud-settings", import.meta.url).pathname}/${theme}`;
mkdirSync(out, { recursive: true });
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, logLevel: "error", server: { host: "127.0.0.1", port: 0, hmr: false, watch: null } });
await server.listen();
let page, count = 0;
const button = label => `[...document.querySelectorAll('button, [role="menuitem"], [role="tab"]')].find(b => b.textContent.trim() === ${JSON.stringify(label)} || b.getAttribute('aria-label') === ${JSON.stringify(label)} || [...b.children].some(c => c.textContent.trim() === ${JSON.stringify(label)}))`;
const press = async label => {
  await page.waitFor(`(() => { const b = ${button(label)}; return !!b && !b.disabled; })()`);
  // Menus open on pointer events, buttons on click.
  await page.eval(`(() => { const b = ${button(label)}; if (b.getAttribute('aria-haspopup') === 'true' || b.getAttribute('aria-haspopup') === 'menu') { b.focus(); b.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })); } else if (b.getAttribute('role') === 'menuitem') { b.focus(); b.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })); } else b.click(); })()`);
};
const says = text => page.waitFor(`document.body.textContent.includes(${JSON.stringify(text)})`);
const type = async (label, text) => {
  const field = `document.querySelector(':is(input, textarea)[aria-label=${JSON.stringify(label)}]')`;
  await page.waitFor(`!!${field}`);
  await page.eval(`(() => { const e = ${field}; e.focus(); e.select(); })()`);
  await page.type(text);
};
const shot = async (name, top = true) => { if (top) await page.eval("document.querySelector('.st-scroll, .pc-scroll')?.scrollTo(0, 0)"); await new Promise(r => setTimeout(r, 250)); await page.screenshot(`${out}/${String(++count).padStart(2, "0")}-${name}.png`); };
const bottom = async name => { await page.eval("(() => { for (const e of document.querySelectorAll('.st-scroll, .pc-scroll')) e.scrollTo(0, e.scrollHeight); })()"); await shot(name, false); };
const sent = method => page.eval(`JSON.parse(JSON.stringify(hosted.requests.filter(r => r.method === ${JSON.stringify(method)}).map(r => r.params)))`);
const open = section => page.eval(`hosted.route({ kind: 'settings', section: '${section}' })`);

// Runs in the page: a small server for the methods these pages use, with the wire shapes of crates/protocol.
const serve = () => {
  const DAY = 86_400_000, now = Date.now();
  // hosted.account() makes a new person each time, numbered from one.
  const account = `user_ada_${window.people = (window.people ?? 0) + 1}`;
  const ok = data => ({ accountId: account, organizationId: hosted.world.org, data });
  const script = "curl -fsSL https://bun.sh/install | bash\nnpm i -g pnpm\n";
  const draft = `msp_${"a1".repeat(16)}`;
  const db = window.db = {
    fail: null, draft,
    machine: {
      revision: 4, createdAt: now - DAY, canEdit: true, imageState: "failed", imageError: "user_image_setup_failed",
      recipe: { version: 1, setupScript: script, skills: [{ name: "review-pr", content: "---\nname: review-pr\ndescription: Reviews a pull request the way we like it\n---\n" }], instructions: "Use pnpm. Never push to main.", files: [{ path: ".config/acme.toml", content: "x" }], setupTimeoutSeconds: 1800 },
      image: { state: "failed", reason: "recipe", recipeRevision: 4, phase: "cleanup", error: "user_image_setup_failed", startedAt: now - 400_000, updatedAt: now - 60_000, logExcerpt: "+ npm i -g pnpm\nbash: line 2: npm: command not found\nsetup script exited with status 127", repositories: [{ repositoryIdentity: "github.com/acme/infra", state: "skipped", reason: "Repository is empty" }] },
      lastGoodImage: { state: "ready", reason: "recipe", recipeRevision: 3, builtAt: now - 2 * DAY, updatedAt: now - 2 * DAY },
      history: [{ revision: 4, createdAt: now - DAY, byYou: true, summary: "Setup script" }, { revision: 3, createdAt: now - 2 * DAY, byYou: false, restoredFrom: 1, summary: "Setup script, instructions" }, { revision: 2, createdAt: now - 3 * DAY, byYou: true, summary: "Instructions" }],
      personal: { revision: 2, instructions: "Keep replies short.", skills: [{ name: "standup", content: "---\ndescription: Summarises yesterday's work\n---" }], createdAt: now - DAY },
    },
    proposal: { proposalId: draft, chatId: "chat", baseRevision: 4, currentSetupScript: script, setupScript: `curl -fsSL https://deb.nodesource.com/setup_24.x | bash\napt-get install -y nodejs ripgrep\n${script}`, currentRepositories: ["github.com/acme/storefront"], repositories: ["github.com/acme/storefront", "github.com/acme/api"], notes: "npm was missing, so the script now installs Node first. Both repositories build and their tests pass.", state: "proposed", createdAt: now - 30_000 },
    agents: [
      { connectionId: "c1", agent: "claude", method: "setup-token", state: "connected", accountLabel: "ada@acme.dev", ownerScope: "personal", version: 1 },
      { connectionId: "c2", agent: "claude", method: "api-key", state: "error", errorCode: null, accountLabel: "", ownerScope: "personal", version: 1 },
      { connectionId: "c3", agent: "codex", method: "device-code", state: "reconnect-required", errorCode: "auth_account_mismatch", accountLabel: "ada@acme.dev", ownerScope: "personal", version: 1 },
      { connectionId: "c4", agent: "codex", method: "api-key", state: "connected", accountLabel: "Team OpenAI", ownerScope: "workspace", version: 1 },
    ],
    environment: {
      revision: 3, source: "project", createdAt: now - DAY, canEdit: true,
      recipe: { version: 1, scripts: { initialize: "pnpm install", refresh: "pnpm install --frozen-lockfile" }, startup: [{ name: "web", command: "pnpm dev", port: 3000, timeoutSeconds: 60 }], environment: { NODE_ENV: "development", LOG_LEVEL: "debug" }, secretBindings: ["s1"], setupTimeoutSeconds: 900 },
      history: [{ revision: 3, createdAt: now - DAY, source: "project", recipe: { version: 1, scripts: { initialize: "a" }, startup: [{ name: "web", command: "b" }], environment: { A: "1" }, secretBindings: [], setupTimeoutSeconds: 900 } }, { revision: 2, createdAt: now - 2 * DAY, source: "project", recipe: { version: 1, scripts: { initialize: "npm ci" }, startup: [], environment: {}, secretBindings: [], setupTimeoutSeconds: 900 } }],
    },
    computer: { deviceId: "d1", name: "Ada's laptop", platform: "linux", alwaysAllowed: true, connected: true },
    secrets: [{ secretId: "s1", name: "NPM_TOKEN", revision: 2, scope: "shared" }, { secretId: "s2", name: "DATABASE_URL", revision: 1, scope: "shared" }, { secretId: "s3", name: "MY_TOKEN", revision: 1, scope: "personal" }],
  };
  const view = () => ok({ canApply: true, proposal: { ...db.proposal }, machine: { ...db.machine } });
  const conflict = code => { throw new Error(`Cloud couldn't do this right now (${code}). Try again.`); };
  const project = (slug, state, at) => ({ projectId: `p-${slug.replace("/", "-")}`, repositoryIdentity: `github.com/${slug}`, repositoryUrl: `https://github.com/${slug}`, displayName: slug.split("/")[1], defaultBranch: "main", visibility: slug.startsWith("ada") ? "public" : "private", state, createdAt: now - at * DAY, updatedAt: now });
  hosted.change({ extra: {
    CloudProjects: () => ok({ projects: [project("acme/storefront", "ready", 3), project("acme/api", "failed", 2), project("ada/dotfiles", "connected", 1)] }),
    CloudGithubCatalog: () => ok({ configured: true, canManageInstallations: hosted.world.role !== "member", nativeAuthority: true, connectionState: "connected", user: { login: "ada", name: "Ada", email: "ada@acme.dev" }, installations: [{ installationId: 1, accountLogin: "acme", accountType: "Organization", repositorySelection: "selected", suspended: false }, { installationId: 2, accountLogin: "ada", accountType: "User", repositorySelection: "all", suspended: false }], repositories: ["acme/storefront", "acme/api", "acme/mobile", "ada/dotfiles"].map(name => ({ nameWithOwner: name, sshUrl: "", httpsUrl: `https://github.com/${name}`, isPrivate: !name.startsWith("ada"), defaultBranch: "main", updatedAt: "" })) }),
    CloudMachine: () => ok({ ...db.machine, canEdit: hosted.world.role !== "member" }),
    CloudMachineSave: p => {
      if (p.scope === "personal") { db.machine.personal = { ...db.machine.personal, revision: db.machine.personal.revision + 1, instructions: p.recipe.instructions, skills: p.recipe.skills }; return ok({ revision: 0, createdAt: now, imageState: "none", recipe: p.recipe }); }
      if (p.expectedRevision !== db.machine.revision) conflict("machine_revision_changed");
      db.machine = { ...db.machine, revision: db.machine.revision + 1, recipe: p.recipe, imageState: "building", imageError: null, image: { state: "building", reason: "recipe", phase: "setup", startedAt: now, updatedAt: now } };
      return ok({ ...db.machine });
    },
    CloudMachineRebuild: () => ok({ ...db.machine }),
    CloudMachineSetupProposal: view,
    CloudMachineSetupApply: () => { if (db.fail) conflict(db.fail); db.proposal.state = "applied"; db.machine = { ...db.machine, revision: 5, imageState: "building", imageError: null, recipe: { ...db.machine.recipe, setupScript: db.proposal.setupScript }, image: { state: "building", phase: "repositories", reason: "recipe", startedAt: Date.now() - 90_000, updatedAt: Date.now() } }; return view(); },
    CloudMachineSetupDiscard: () => { db.proposal.state = "discarded"; return view(); },
    CloudWorkspaces: () => ({ accountId: account, workspaces: [{ workspaceId: "w1", chatId: "chat", initialSessionId: "s", branch: "main", title: "Set up my base computer", state: "running", desiredState: "running", statusCode: "", revision: 1, createdAt: now, updatedAt: now, machineSetup: true }] }),
    CloudHistory: () => ({ accountId: account, head: { workspaceId: "w1", sessionId: "s", chat: { id: "chat" }, conversations: [], queue: [], queuePaused: false, transcript: { reset: [{ id: "m", role: "assistant", createdAt: now, parts: [{ kind: "uiBlock", id: "u", spec: `root = MachineImageProposal("${draft}")` }] }] } } }),
    CloudAgentConnections: () => ok({ connections: db.agents, supportsDeviceReconnect: true, supportsCredentialReconfiguration: true }),
    CloudAgentDisconnect: p => { db.agents = db.agents.filter(row => row.connectionId !== p.connectionId); return ok({}); },
    CloudAgentConfigure: p => { const row = { connectionId: p.connectionId ?? `n${db.agents.length}`, agent: p.agent, method: p.method, state: "connected", accountLabel: "", ownerScope: p.connectionScope, version: 1 }; db.agents = [...db.agents.filter(other => other.connectionId !== row.connectionId), row]; return ok(row); },
    CloudProjectEnvironment: p => ok({ projectId: p.projectId, ...db.environment, ...(p.projectId === "p-ada-dotfiles" ? { source: "repository" } : {}) }),
    CloudProjectEnvironmentSave: p => { if (p.expectedRevision !== db.environment.revision) throw new Error("Environment settings changed elsewhere. Reload the saved version before saving."); db.environment = { ...db.environment, revision: p.expectedRevision + 1, recipe: p.recipe }; return ok({ projectId: p.projectId, ...db.environment, history: undefined }); },
    CloudProjectSecrets: () => ok({ secrets: db.secrets, canEditShared: hosted.world.role !== "member", personalAvailable: true }),
    CloudProjectSecretSave: p => { const old = db.secrets.find(row => row.name === p.name && row.scope === p.scope); const row = { secretId: old?.secretId ?? `s${db.secrets.length + 1}`, name: p.name, revision: p.expectedRevision + 1, scope: p.scope }; db.secrets = [...db.secrets.filter(other => other !== old), row]; return ok(row); },
    CloudComputerControl: p => { if (p.action === "rename") db.computer.name = p.name; return p.action === "list" ? [{ ...db.computer }] : {}; },
    CloudProjectSecretRevoke: p => { db.secrets = db.secrets.filter(row => row.secretId !== p.secretId); return ok({}); },
  } });
};

try {
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/hosted.html`, { width: 1440, height: 1000 });
  await page.waitFor("!!window.hosted", 60000);
  await page.eval(`document.documentElement.dataset.theme = '${theme}'`);
  const signIn = async role => {
    // The replies must be in place before the account appears, so nothing reads the defaults first.
    await page.eval(`(() => { const account = { signedIn: true, org: 'org_acme', subscribed: true, github: true, role: '${role}', projects: ['acme/storefront', 'acme/api', 'ada/dotfiles'], agents: ['claude'], workspaces: [{ id: 'org_acme', name: 'Acme', role: '${role}' }] }; (${serve})(); hosted.account({ ...account, extra: hosted.world.extra }); })()`);
    await page.waitFor("!document.querySelector('.ob') && !!document.querySelector('.app')");
  };
  await signIn("owner");

  // Base computer.
  await open("machine");
  await says("Machine changes ready");
  await says("npm: command not found");
  await shot("base-computer");
  await bottom("base-computer-more");
  await type("Setup script", "echo mine");
  await page.eval("db.machine = { ...db.machine, revision: 5, recipe: { ...db.machine.recipe, instructions: 'theirs' } }");
  await press("Save");
  await says("Your edits are still here");
  assert.equal(await page.eval("document.querySelector(':is(input, textarea)[aria-label=\"Setup script\"]').value"), "echo mine", "a conflict keeps the typed text");
  await press("Save");
  await says("your setup script runs once your machine image is built.");
  const saves = await sent("CloudMachineSave");
  assert.deepEqual(saves.map(row => row.expectedRevision), [4, 5]);
  assert.deepEqual([saves[1].recipe.setupScript, saves[1].recipe.instructions, saves[1].recipe.files.length], ["echo mine", "theirs", 1], "the other person's change survives");
  await shot("base-computer-building");
  // Both sides change the same field.
  await type("Setup script", "echo again");
  await page.eval("db.machine = { ...db.machine, revision: 7, recipe: { ...db.machine.recipe, setupScript: 'echo theirs' } }");
  await says("Someone saved a new version that also changes the setup script");
  assert.equal(await page.eval(`${button("Save")}.disabled`), true);
  await bottom("base-computer-conflict");
  await press("Keep mine");
  await type("Your instructions", "Plain words.");
  await press("Save");
  await says("Saved. Chats you start from now on get your instructions.");
  const last = (await sent("CloudMachineSave")).slice(-2);
  assert.deepEqual([last[0].expectedRevision, last[0].recipe.setupScript, last[1].scope, last[1].expectedRevision, last[1].recipe.setupScript], [7, "echo again", "personal", 2, ""]);

  // The draft, from the settings page.
  await page.eval("db.fail = 'machine_setup_github_required'");
  await press("Rebuild");
  await says("Connect GitHub in Settings");
  await page.eval("db.fail = null");
  await press("Rebuild");
  await says("Building your machine image");
  await shot("draft-building");

  // AI subscriptions.
  await open("subscriptions");
  await says("Team OpenAI");
  await shot("subscriptions");
  await press("Reconnect");
  await page.waitFor("!!document.querySelector('.ob-dialog')");
  await shot("subscriptions-reconnect");
  assert.equal((await sent("CloudAgentLogin")).length, 0, "a failed key is replaced with a key");
  await page.eval("document.querySelector('.ob-dialog input').focus()");
  await page.type("sk-test");
  await page.eval("document.querySelector('.ob-dialog .ob-primary').click()");
  await page.waitFor("!document.querySelector('.ob-dialog')");
  await press("Add key");
  await page.waitFor("!!document.querySelector('.dialog input[type=password]')");
  await shot("shared-key");
  await page.eval("document.querySelector('.dialog input[type=password]').focus()");
  await page.type("sk-team");
  await press("Verify and add");
  await page.waitFor("!document.querySelector('.dialog')");
  assert.deepEqual((await sent("CloudAgentConfigure")).map(row => [row.agent, row.connectionId, row.connectionScope]), [["claude", "c2", "personal"], ["claude", null, "workspace"]]);
  await press("More for ada@acme.dev");
  await press("Disconnect");
  await says("Disconnect ada@acme.dev?");
  await shot("disconnect");
  await press("Disconnect");
  await page.waitFor("!document.querySelector('.dialog')");
  assert.deepEqual((await sent("CloudAgentDisconnect")).map(row => row.connectionId), ["c1"]);

  // Environments.
  await open("environments");
  await says("NPM_TOKEN");
  await shot("environments");
  await bottom("environments-more");
  await press("Paste .env");
  await type(".env contents", "API_URL=https://api.acme.dev\nbad line\nNPM_TOKEN=npm_secret_value");
  await says("Skipping line 2");
  await shot("environments-paste", false);
  await press("Save 2 variables");
  await page.waitFor("!document.querySelector('.dialog')");
  assert.deepEqual((await sent("CloudProjectSecretSave")).map(row => [row.name, row.expectedRevision, row.scope]), [["API_URL", 0, "shared"], ["NPM_TOKEN", 2, "shared"]]);
  assert.ok(!(await page.eval("document.documentElement.outerHTML")).includes("npm_secret_value"), "a saved secret is nowhere on the page");
  await type("Install", "pnpm install --prefer-offline");
  await press("Save");
  await says("New computers for this repository use this setup.");
  const environment = (await sent("CloudProjectEnvironmentSave")).at(-1);
  assert.deepEqual([environment.expectedRevision, environment.recipe.scripts.initialize, environment.recipe.environment.NODE_ENV, environment.recipe.secretBindings], [3, "pnpm install --prefer-offline", "development", ["s1"]]);
  await press("ada/dotfiles");
  await says("Managed by the repository");
  await shot("environments-managed");

  // Repositories, chats and outputs.
  await open("cloud");
  await says("Setup failed for acme/api");
  await shot("cloud-chats");
  await says("Ada's laptop");
  await press("More for GitHub");
  await press("Disconnect GitHub…");
  await says("Disconnect GitHub?");
  await shot("github-disconnect");
  await press("Disconnect");
  await page.waitFor("!document.querySelector('.dialog')");
  assert.deepEqual((await sent("CloudGithubInstall")).map(row => row.action), ["disconnect"]);
  await press("Chats");
  await shot("cloud-chats-list");
  await press("Repositories");
  await press("Fix with agent");
  await page.waitFor("document.querySelector('.cmp-input')?.value.startsWith('Set up my base computer for acme/api.')");
  await says("What should we build in acme/api?");
  await shot("setup-chat", false);
  for (const refused of ["CloudImage", "CloudImageBuild"]) assert.equal((await sent(refused)).length, 0, `${refused} belongs to the old image page`);

  // Someone who can look but not change.
  await signIn("member");
  for (const section of ["machine", "subscriptions", "environments", "cloud"]) { await open(section); await says("View only"); await shot(`member-${section}`); }

  await page.call("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await signIn("owner");
  for (const [section, text] of [["machine", "Machine changes ready"], ["subscriptions", "Team OpenAI"], ["environments", "NPM_TOKEN"], ["cloud", "Setup failed"]]) { await open(section); await says(text); await shot(`phone-${section}`); }
  if (page.errors.length) console.log("Page errors:\n" + [...new Set(page.errors)].join("\n"));
  await page.close();

  // The setup chat's own page, as its cloud computer serves it: the draft in the transcript and above the composer.
  const target = encodeURIComponent(JSON.stringify({ workspaceId: "ws1", accountId: "user_ada", organizationId: "org_acme" }));
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/cloud-chat.html?computer-frame=task-ws1#cloud=${target}`, { width: 1000, height: 860 });
  await page.waitFor("!!window.chat && !!document.querySelector('.cmp-input')", 60000);
  await page.eval(`document.documentElement.dataset.theme = '${theme}'`);
  await page.eval(`import('/e2e/web-parity/hosted-controller.ts').then(({ world }) => {
    const id = 'msp_' + 'b2'.repeat(16), now = Date.now();
    const script = 'npm i -g pnpm\\n';
    const machine = { revision: 1, createdAt: now, canEdit: true, imageState: 'ready', recipe: { version: 1, setupScript: script, skills: [], instructions: '', files: [], setupTimeoutSeconds: 1800 }, image: { state: 'ready' }, history: [] };
    const view = () => ({ accountId: 'user_ada', organizationId: 'org_acme', data: { canApply: true, machine, proposal: window.draft } });
    window.draft = { proposalId: id, chatId: 'chat1', baseRevision: 1, currentSetupScript: script, setupScript: 'apt-get install -y ripgrep\\n' + script, currentRepositories: ['github.com/acme/api'], repositories: ['github.com/acme/api'], notes: 'Adds ripgrep.', state: 'proposed', createdAt: now };
    world.extra.CloudMachineSetupProposal = view;
    world.extra.CloudMachineSetupApply = () => { window.draft.state = 'applied'; Object.assign(machine, { revision: 2, imageState: 'building', image: { state: 'building', phase: 'setup', startedAt: now - 60000, updatedAt: now } }); return view(); };
    chat.transcript({ reset: [{ id: 'm1', role: 'user', status: 'complete', deviceId: 'box', createdAt: now, parts: [{ kind: 'text', id: 't', text: 'Set up my base computer' }] }, { id: 'm2', role: 'assistant', status: 'complete', deviceId: 'box', createdAt: now, parts: [{ kind: 'text', id: 't', text: 'I tested this script.' }, { kind: 'uiBlock', id: 'u', spec: 'root = MachineImageProposal("' + id + '")' }] }] });
  })`);
  await page.waitFor("!!document.querySelector('.cmp-tray .ms-panel')");
  await says("Machine changes ready");
  await shot("chat-draft", false);
  await press("Rebuild");
  await says("Building your machine image");
  assert.equal((await page.eval("chat.asked('CloudMachineSetupApply')")).length, 1);
  await shot("chat-building", false);
  console.log(out);
  if (page.errors.length) console.log("Page errors:\n" + [...new Set(page.errors)].join("\n"));
} catch (error) {
  await page?.screenshot(`${out}/failure.png`).catch(() => {});
  console.error([...new Set(page?.errors ?? [])].join("\n"));
  throw error;
} finally { await page?.close(); await server.close(); }
