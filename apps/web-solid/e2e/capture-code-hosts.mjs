// Pull requests on GitLab, Bitbucket and Azure DevOps in the built app and a real engine, against local stand-ins
// for each host (e2e/fixtures/code-hosts.mjs). Run: node e2e/capture-code-hosts.mjs, with ZUSE_SHOTS for the images.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { agentPath, writeComposerAgent } from "./composer-fixture.mjs";
import { azure, bitbucket, gitea, gitlab, NEW_FILE, OLD_FILE, TOKEN } from "./fixtures/code-hosts.mjs";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";

const work = mkdtempSync(join(tmpdir(), "zuse-code-hosts-e2e-"));
const shots = process.env.ZUSE_SHOTS ?? join(work, "shots");
const home = join(work, "home");
const tools = join(work, "tools");
for (const dir of [shots, home, tools]) mkdirSync(dir, { recursive: true });
// A GitHub login that only says who it is, so no real one shows up here.
// It is signed in while this file is there.
const signedIn = join(home, "gh-signed-in");
writeFileSync(join(tools, "gh"), '#!/bin/sh\n[ -f "$HOME/gh-signed-in" ] || exit 1\ncase "$*" in "config get user"*) echo ana ;; "auth status"*) ;; *) exit 1 ;; esac\n');
chmodSync(join(tools, "gh"), 0o755);

const git = (cwd, ...args) => execFileSync("git", ["-c", "user.name=Ana", "-c", "user.email=ana@acme.dev", ...args], { cwd, env: { ...process.env, HOME: home, GIT_CONFIG_NOSYSTEM: "1" }, stdio: ["ignore", "pipe", "ignore"] }).toString().trim();
const source = join(work, "source");
mkdirSync(join(source, "src"), { recursive: true });
git(work, "init", "-q", "-b", "main", source);
writeFileSync(join(source, "src/cart.ts"), OLD_FILE);
git(source, "add", ".");
git(source, "commit", "-qm", "Add the cart");
const base = git(source, "rev-parse", "HEAD");
git(source, "checkout", "-qb", "ana/cart-total");
writeFileSync(join(source, "src/cart.ts"), NEW_FILE);
git(source, "commit", "-qam", "Keep each cart's total");
const head = git(source, "rev-parse", "HEAD");
const repositories = join(work, "repositories");
const bare = join(repositories, "acme/shop/storefront.git");
git(work, "clone", "-q", "--bare", source, bare);
git(bare, "config", "http.receivepack", "true");

/** A checkout of `remote` on `branch`, already tracking it. */
const checkout = (name, remote, branch) => {
  const path = join(work, "projects", name);
  git(work, "clone", "-q", "-b", branch, source, path);
  git(path, "remote", "set-url", "origin", remote);
  git(path, "config", "user.name", "Ana");
  git(path, "config", "user.email", "ana@acme.dev");
  return path;
};

const heads = () => Object.fromEntries(git(bare, "for-each-ref", "--format=%(refname:short) %(objectname)", "refs/heads").split("\n").map((line) => line.split(" ")));
const hosts = { gitlab: await gitlab({ repositories, base, head, heads }), bitbucket: await bitbucket({ base, head }), gitea: await gitea(), azure: await azure({ base, head }) };
const projects = {
  gitlab: checkout("storefront", `${hosts.gitlab.origin}/acme/shop/storefront.git`, "ana/cart-total"),
  fresh: checkout("storefront-stock", `${hosts.gitlab.origin}/acme/shop/storefront.git`, "main"),
  bitbucket: checkout("storefront-bitbucket", "https://bitbucket.org/acme/storefront.git", "ana/cart-total"),
  azure: checkout("storefront-azure", `${hosts.azure.origin}/acme/Storefront/_git/web`, "ana/cart-total"),
};
// Its remote is the real address, which Git must not contact from here.
git(projects.bitbucket, "config", "http.proxy", "http://127.0.0.1:9");
git(projects.fresh, "checkout", "-qb", "ana/show-stock", "--no-track");
writeFileSync(join(projects.fresh, "src/stock.ts"), "export const inStock = (item: Item) => item.stock > 0;\n");
git(projects.fresh, "add", ".");
git(projects.fresh, "commit", "-qm", "Show what is in stock");

const assets = buildApp();
let engine, page;
try {
  engine = await startEngine({
    assets,
    env: { HOME: home, XDG_DATA_HOME: join(home, "data"), PATH: `${tools}:/usr/bin:/bin:${process.env.PATH}`, ZUSE_BITBUCKET_API_URL: `${hosts.bitbucket.origin}/2.0`, GH_TOKEN: "", GITHUB_TOKEN: "" },
  });
  writeComposerAgent(agentPath(engine.root));
  page = await openBrowser(engine.url);
  const q = JSON.stringify;
  const settle = () => new Promise((resolve) => setTimeout(resolve, 700));
  const shot = async (name) => (await settle(), page.screenshot(join(shots, `${name}.png`)));
  const text = (selector, part) => page.waitFor(`document.querySelector(${q(selector)})?.innerText.includes(${q(part)})`, 20000);
  /** Press the visible control inside `scope` whose name or text is `name`. */
  const press = async (name, scope = "body") => {
    const find = `[...document.querySelectorAll(${q(scope)} + " :is(button, a, [role=menuitem], [role=option], [role=tab])")].find((e) => (e.getAttribute("aria-label") === ${q(name)} || e.innerText?.trim() === ${q(name)}) && e.getClientRects().length)`;
    await page.waitFor(`!!${find}`);
    await page.eval(`(() => { document.querySelectorAll("[data-e2e]").forEach((e) => e.removeAttribute("data-e2e")); const e = ${find}; e.setAttribute("data-e2e", ""); e.scrollIntoView({ block: "nearest" }); })()`);
    await page.press("[data-e2e]");
  };
  const fill = async (selector, value) => {
    await page.waitFor(`!!document.querySelector(${q(selector)})`);
    await page.eval(`(() => { const e = document.querySelector(${q(selector)}); e.focus(); e.select(); })()`);
    await page.type(value);
  };

  await page.call("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "dark" }] });
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  const deviceId = await page.eval("window.__zuse.state.localDeviceId");
  const chats = [["gitlab", "Speed up the cart total", "ana/cart-total"], ["fresh", "Show what is in stock", "ana/show-stock"], ["bitbucket", "Cart total on Bitbucket", "ana/cart-total"], ["azure", "Cart total on Azure DevOps", "ana/cart-total"]];
  for (const [id, title, branch] of chats) {
    await engine.rpc("Mutate", { op: "createSpace", spaceId: `space-${id}`, deviceId, path: projects[id], name: projects[id].split("/").pop(), gitDetected: true });
    await engine.rpc("Mutate", { op: "createChat", chatId: id, spaceId: `space-${id}`, branch, config: { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" } });
    await engine.rpc("Mutate", { op: "renameChat", chatId: id, title });
  }

  const settings = async () => {
    await press("Settings", ".sb");
    await press("Pull requests", ".st-nav");
    await text(".st-pane", "Code hosts");
    await page.waitFor(`!document.querySelector(".st-pane")?.innerText.includes("Checking sign-ins")`, 20000);
  };
  await settings();
  assert.equal(await page.eval(`document.querySelectorAll(".st-pane .st-card").length`), 0);
  await shot("01-nothing-connected");

  // GitLab: a bad token explains itself and saves nothing, then a good one connects.
  const dialog = "[role=dialog]";
  await press("Connect", ".st-pane");
  await text(dialog, "Access token");
  await fill("#code-host-address", hosts.gitlab.origin);
  await fill("#code-host-token", "not-the-right-token");
  await press("Connect", dialog);
  await text(dialog, "didn't accept this token");
  await shot("02-gitlab-refuses-the-token");
  assert.equal((await engine.rpc("GetCodeHosts")).connections.filter((c) => c.kind === "gitlab").length, 0);
  await fill("#code-host-token", TOKEN);
  await press("Connect", dialog);
  await text(".st-pane", "GitLab");

  const connect = async (host, fields, name) => {
    await press("Connect", ".st-pane");
    await press("Host", dialog);
    await press(host, "body");
    for (const [selector, value] of fields) await fill(selector, value);
    if (name) await shot(name);
    await press("Connect", dialog);
    await page.waitFor(`!document.querySelector(${q(dialog)})`);
  };
  await connect("Gitea or Forgejo", [["#code-host-address", hosts.gitea.origin], ["#code-host-token", TOKEN]]);
  await connect("Bitbucket", [["#code-host-username", "ana@acme.dev"], ["#code-host-token", TOKEN]], "03-connect-bitbucket");
  await connect("Azure DevOps", [["#code-host-address", `${hosts.azure.origin}/acme`], ["#code-host-token", TOKEN]], "04-connect-azure-devops");
  // Signed in with gh meanwhile, which shows on the next visit.
  writeFileSync(signedIn, "");
  await press("General", ".st-nav");
  await press("Pull requests", ".st-nav");
  await page.waitFor(`document.querySelectorAll(".st-pane .st-row").length === 5`, 90000);
  await text(".st-pane", "Forgejo");
  // GitHub signs out where it signed in.
  assert.equal(await page.eval(`[...document.querySelectorAll(".st-pane button")].filter((e) => e.innerText === "Disconnect").length`), 4);
  await shot("05-every-host-connected");
  assert.ok(!(await page.eval("document.body.innerHTML")).includes(TOKEN));

  await press("Back to app");
  const open = async (id) => {
    await page.press(`[data-chat-id="${id}"] .sb-row-open`);
    await page.waitFor(`window.__zuse.view.selectedChatId === ${q(id)}`);
    // The panel slides between chats, and a press lands where a button was.
    await settle();
    if (await page.eval(`!!document.querySelector('[aria-label="Show panel"]')`)) await press("Show panel");
    await settle();
  };
  const panel = async (name) => {
    if (await page.eval(`!!document.querySelector('[role=tab][aria-label="${name}"]')`)) return press(name);
    await press("Add to panel");
    await press(name, ".ws-add-menu");
  };
  const request = async (id, number) => {
    await open(id);
    await page.press('[aria-label="Add to panel"]');
    await page.waitFor(`!!document.querySelector(".ws-add-menu-row")`);
    await page.eval(`[...document.querySelectorAll(".ws-add-menu-row")].find((e) => e.innerText.includes("Pull requests")).click()`);
    await page.waitFor(`document.querySelector(".ws-pr-picker-row")?.innerText.includes(${q(number)})`, 30000);
    await page.eval(`document.querySelector(".ws-pr-picker-row").click()`);
    await text(".ws-pr-detail", "Keep each cart's total");
  };

  await open("gitlab");
  await page.eval(`document.querySelector(".cmp-root [contenteditable], .cmp-root textarea").focus()`);
  await page.type("The cart total is summed again on every render. Keep it until the cart changes.");
  await page.key("Enter");
  await text("body", "Fixture reply.");
  await request("gitlab", "!42");
  await text(".ws-pr-detail", "browser tests");
  // Allowed to fail, so it neither passed nor blocks.
  assert.match(await page.eval(`[...document.querySelectorAll(".ws-check-row")].find((e) => e.innerText.includes("lint")).innerText`), /Neutral/);
  await shot("06-gitlab-merge-request");
  await press("Activity 3", ".ws-pr-detail");
  await text(".ws-pr-detail", "Posts to GitLab as you.");
  await press("Merge", ".ws-pr");
  await page.waitFor(`!!document.querySelector("[role=menu]")`);
  // The project only fast-forwards, so a merge commit isn't offered.
  assert.deepEqual(await page.eval(`[...document.querySelectorAll("[role=menu] [role=menuitem]")].map((e) => e.innerText.trim())`), ["Squash and merge", "Rebase and merge"]);
  await shot("07-gitlab-merge-menu");
  await page.key("Escape", "Escape", 27);

  // From a branch with a commit to an open merge request.
  await open("fresh");
  await panel("Git");
  await press("Publish", ".ws-git");
  await page.waitFor(`!document.querySelector(".ws-git")?.innerText.includes("Publish")`, 30000);
  assert.ok(heads()["ana/show-stock"]);
  await press("More Git actions", ".ws-git");
  await press("Create merge request…");
  await fill('[aria-label="Merge request title"]', "Show what is in stock");
  await page.eval(`document.querySelector('[aria-label="Merge request description"]').focus()`);
  await page.type("Adds a small check the product page can use.");
  await shot("08-create-a-merge-request");
  await press("Create", ".ws-git");
  await text(".ws-git", "Merge request created.");
  const made = hosts.gitlab.requests.find((r) => r.method === "POST" && r.path.endsWith("/merge_requests"));
  assert.deepEqual([made.body.title, made.body.source_branch, made.body.target_branch], ["Draft: Show what is in stock", "ana/show-stock", "main"]);

  await request("bitbucket", "#118");
  await text(".ws-pr-detail", "Pipeline #31");
  await shot("09-bitbucket-pull-request");
  await request("azure", "!205");
  await text(".ws-pr-detail", "Build and test");
  await text(".ws-pr-detail", "Ben Cole");
  await shot("10-azure-devops-pull-request");
  await page.call("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "light" }] });
  await request("gitlab", "!42");
  await text(".ws-pr-detail", "browser tests");
  await shot("11-gitlab-merge-request-light");

  // Signing out of one leaves the rest.
  await settings();
  await press(`Disconnect ${hosts.gitea.origin.replace("http://", "")}`);
  await page.waitFor(`document.querySelectorAll(".st-pane .st-row").length === 4`);
  await shot("12-after-disconnecting-light");
  if (page.errors.length) throw new Error(`page errors:\n${page.errors.join("\n")}`);
  console.log("code hosts ok", shots);
} catch (error) {
  await page?.screenshot(join(shots, "failed.png")).catch(() => {});
  throw error;
} finally {
  await page?.close();
  await engine?.close();
  for (const host of Object.values(hosts)) host.close();
  rmSync(assets, { recursive: true, force: true });
  if (process.env.ZUSE_SHOTS) rmSync(work, { recursive: true, force: true });
}
