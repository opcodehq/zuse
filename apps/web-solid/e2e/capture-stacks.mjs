// Walks stacks and the merge queue in the built app: a real engine rebases, pushes and merges in a
// real Git repository, against the fixture GitHub in fixtures/github.mjs.
// Run: ZUSE_SERVER=<debug zuse-cli> node e2e/capture-stacks.mjs   (ZUSE_SHOTS sets the folder)
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import { REPOSITORY, startGithub } from "./fixtures/github.mjs";

const root = mkdtempSync(join(tmpdir(), "zuse-stacks-"));
const out = process.env.ZUSE_SHOTS ?? join(root, "shots");
mkdirSync(out, { recursive: true });
const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
let assets, engine, page, github, count = 0;

const fail = async (error) => {
  await page?.screenshot(join(tmpdir(), "zuse-stacks-failed.png")).catch(() => {});
  console.error(await page?.eval("document.querySelector('.ws-surface, .ws-pr, main')?.innerText").catch(() => ""));
  console.error("writes", github?.world.writes);
  console.error("queue", JSON.stringify(await engine?.rpc("WatchPullRequestFlows").catch(() => null)));
  console.error("stack", await engine?.rpc("GetPullRequestStack", { url: github.url(42) }).then(JSON.stringify, (e) => e.message));
  console.error(engine?.log().split("\n").slice(-15).join("\n"));
  throw error;
};
const flows = () => engine.rpc("WatchPullRequestFlows");
const shot = async (name) => { await page.call("Input.dispatchMouseEvent", { type: "mouseMoved", x: 2, y: 2 }); await wait(450); await page.screenshot(join(out, `${String(++count).padStart(2, "0")}-${name}.png`)); console.log("shot", name); };
const says = (text, timeout = 20_000) => page.waitFor(`document.body.innerText.includes(${JSON.stringify(text)})`, timeout);
const stackSays = (text, timeout = 30_000) => page.waitFor(`document.querySelector('[aria-label="Stack"]')?.innerText.includes(${JSON.stringify(text)})`, timeout);
const press = async (selector) => { await page.waitFor(`!!document.querySelector(${JSON.stringify(selector)}) && !document.querySelector(${JSON.stringify(selector)}).disabled`); await page.press(selector); };
/** Marks the element whose own text starts with `text`, then clicks it like a person. */
const pressText = async (text, within = "body") => {
  const mark = `(() => { document.querySelector('[data-e2e]')?.removeAttribute('data-e2e'); const e = [...document.querySelectorAll(${JSON.stringify(within)} + ' :is(button, [role="menuitem"])')].find(e => e.innerText.trim().startsWith(${JSON.stringify(text)}) && !e.disabled); if (!e) return false; e.dataset.e2e = ''; e.scrollIntoView({ block: 'nearest' }); return true; })()`;
  await page.waitFor(mark);
  await wait(150);
  await page.press("[data-e2e]");
};
const openChat = async (id) => { await press(`[data-chat-id="${id}"] .sb-row-open`); await page.waitFor(`window.__zuse.view.selectedChatId === ${JSON.stringify(id)}`); };
const openPanel = async (chat, number) => {
  await openChat(chat);
  if (!(await page.eval(`window.__zuse.view.rightPanel === 'pullRequest'`))) {
    await page.eval(`(() => { const value = JSON.parse(sessionStorage.getItem('zuse.web.tab.v1')); sessionStorage.setItem('zuse.web.tab.v1', JSON.stringify({ ...value, rightPanel: 'pullRequest' })); })()`);
    // The app writes its own state on change, so set it as the page unloads.
    await page.call("Page.reload");
    await page.waitFor(`window.__zuse?.state.workspaceSynced`);
  }
  await page.waitFor(`!!document.querySelector('.ws-linked-pr-row, .ws-pr-title')`);
  if (await page.eval(`document.querySelector('.ws-pr-title') && !document.querySelector('.ws-panel-header .ws-panel-title')?.innerText.includes('#${number}')`)) await press('[aria-label="All pull requests"]');
  if (await page.eval(`!document.querySelector('.ws-pr-title')`)) await pressText(`#${number}`, ".ws-linked-pr-list");
  await page.waitFor(`document.querySelector('.ws-panel-header .ws-panel-title')?.innerText.includes('#${number}') && !!document.querySelector('.ws-pr-title')`);
};
const openBoard = () => page.eval(`[...document.querySelectorAll('button')].find(e => e.innerText.trim() === 'Pull requests').click()`);
const queue = (number, method = "squash") => engine.rpc("AddToMergeQueue", { url: github.url(number), method });
const entry = async (number, state, timeout = 90_000) => {
  for (const end = Date.now() + timeout; Date.now() < end; await wait(250)) if ((await flows()).queue.some((row) => row.number === number && row.state === state)) return;
  throw new Error(`#${number} never became ${state}`);
};

try {
  assets = buildApp(join(root, "app"));
  github = await startGithub(join(root, "github"));
  const { world } = github;
  const base = { "README.md": "# Storefront\n", "src/checkout.ts": "export function checkout(cart: Cart) {\n  return pay(cart);\n}\n", "src/search.ts": "export const search = (query: string) => index.find(query);\n", "src/tax.ts": "export const TAX = 0.2;\n", "package.json": '{ "name": "storefront" }\n' };
  github.git(github.work, "checkout", "--quiet", "-b", "main");
  mkdirSync(join(github.work, "src"), { recursive: true });
  for (const [path, content] of Object.entries(base)) (await import("node:fs")).writeFileSync(join(github.work, path), content);
  github.git(github.work, "add", "--all");
  github.git(github.work, "commit", "--quiet", "-m", "Start");
  github.git(github.work, "push", "--quiet", "-u", "origin", "main");
  const pr = (number, title, head, from, files, extra = {}) => { github.push(head, from, title, files); return github.add({ number, title, head, base: from, body: `${title}.`, ...extra }); };
  pr(36, "Correct the store address", "store-address", "main", { "README.md": "# Storefront\n\nOpen every day.\n" });
  pr(37, "Document local setup", "setup-docs", "main", { "docs/setup.md": "# Setup\n\nRun `bun install`.\n" }, { checkMs: 600_000 });
  pr(38, "Round prices to the customer's currency", "currency-rounding", "main", { "src/currency.ts": "export const round = (cents: number, step: number) => Math.round(cents / step) * step;\n" });
  pr(39, "Update tax rates for 2027", "tax-rates", "main", { "src/tax.ts": "export const TAX = 0.21;\n" }, { review: "REVIEW_REQUIRED" });
  pr(40, "Upgrade the build tools", "build-tools", "main", { "package.json": '{ "name": "storefront", "type": "module" }\n' }, { fails: true });
  pr(41, "Add cart totals", "cart-totals", "main", { "src/totals.ts": "export const total = (cart: Cart) => cart.lines.reduce((sum, line) => sum + line.price, 0);\n" });
  pr(42, "Show the total at checkout", "checkout-total", "cart-totals", { "src/checkout.ts": 'import { total } from "./totals";\n\nexport function checkout(cart: Cart) {\n  show(total(cart));\n  return pay(cart);\n}\n' });
  pr(43, "Apply discount codes to the total", "discount-codes", "checkout-total", { "src/discounts.ts": "export const discount = (code: string) => codes.get(code) ?? 0;\n" });
  pr(44, "Cache the product list", "product-cache", "main", { "src/cache.ts": "export const cache = new Map();\n" });
  pr(45, "Refresh the cache every hour", "cache-refresh", "product-cache", { "src/refresh.ts": "setInterval(() => cache.clear(), 3_600_000);\n" }, { fails: true });
  pr(47, "Rank search results by popularity", "search-ranking", "main", { "src/search.ts": "export const search = (query: string) => rank(index.find(query));\n" });
  pr(48, "Search by product code", "search-codes", "search-ranking", { "src/search.ts": "export const search = (query: string) => rank(index.find(query) ?? codes.find(query));\n" });
  world.next = 49;

  engine = await startEngine({ assets, env: github.env, agent: { reply: "I rebased the branch, kept both changes to `src/search.ts` and pushed it." } });
  page = await openBrowser(engine.url, { width: 1440, height: 900 });
  const theme = (value) => page.call("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value }] });
  await theme("dark");
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  await page.eval(`localStorage.setItem('zuse.web.preferences.v1', JSON.stringify({ rightPanelWidth: 560, rightPanelSized: true }))`);
  const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "store", deviceId, path: github.work, name: "storefront", gitDetected: true });
  for (const number of [48, 47, 45, 38, 43, 42, 41]) {
    const row = world.prs.get(number), id = `chat-${number}`;
    await engine.rpc("Mutate", { op: "createChat", chatId: id, spaceId: "store", deviceId, cwd: github.checkout(row.head), branch: row.head, config: { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" } });
    await engine.rpc("Mutate", { op: "renameChat", chatId: id, title: row.title });
  }
  await page.call("Page.reload");
  await page.waitFor(`window.__zuse?.state.workspaceSynced && !!document.querySelector('[data-chat-id="chat-42"]')`);

  // A stack of three, seen from the middle.
  await openPanel("chat-42", 42);
  await stackSays("Apply discount codes to the total");
  await stackSays("Add cart totals");
  await shot("stack-of-three");
  await theme("light");
  await shot("stack-of-three-light");
  await theme("dark");

  // The middle one can't be queued alone.
  await press(".ws-pr-merge button");
  await page.waitFor(`document.querySelector('.menu')?.innerText.includes("Squash and merge")`);
  assert.ok(await page.eval(`!document.querySelector('.menu').innerText.includes("Merge when ready")`));
  await page.key("Escape", "Escape", 27);

  // The bottom changes, so the ones above need a restack.
  github.push("cart-totals", "main", "Count quantities in the total", { "src/totals.ts": "export const total = (cart: Cart) => cart.lines.reduce((sum, line) => sum + line.price * line.quantity, 0);\n" });
  await press('[aria-label="Refresh pull request"]');
  await stackSays("Needs restack");
  await shot("needs-restack");
  github.slowPushes(true);
  await pressText("Restack", '[aria-label="Stack"]');
  await stackSays("Rebasing");
  await shot("restack-running");
  assert.ok(await page.eval(`document.querySelector('[aria-label="Stack"]').innerText.includes("Rebasing")`), "the restack was still running in the shot");
  github.slowPushes(false);
  await page.waitFor(`!/Rebasing|Waiting|Needs restack/.test(document.querySelector('[aria-label="Stack"]').innerText)`, 60_000);
  for (const [above, below] of [[42, 41], [43, 42]]) github.git(github.work, "--git-dir", join(root, "github/remote.git"), "merge-base", "--is-ancestor", github.head(world.prs.get(below)), github.head(world.prs.get(above)));
  assert.equal(github.git(github.checkout("discount-codes"), "rev-parse", "HEAD"), github.head(world.prs.get(43)), "the chat's checkout follows its branch");

  // Merge all of it, bottom first.
  for (const number of [42, 43]) world.prs.get(number).checkMs = 20_000;
  await pressText("Merge stack", '[aria-label="Stack"]');
  await page.waitFor(`!!document.querySelector('.menu')`);
  await shot("merge-stack-menu");
  await pressText("Squash and merge", ".menu");
  await stackSays("Stop merging");
  await stackSays("Merged", 90_000);
  await stackSays("Waiting on checks", 60_000);
  await shot("merging-the-stack");
  await entry(43, "merged", 180_000);
  assert.deepEqual(world.writes.filter((write) => write.startsWith("merge")), ["merge #41", "merge #42", "merge #43"]);
  await stackSays("Merged");

  // One that fails stops its stack, and says so there.
  await engine.rpc("MergePullRequestStack", { url: github.url(45), method: "squash" });
  await openPanel("chat-45", 45);
  await stackSays("Stopped at #45: Check test failed.", 90_000);
  await shot("stopped");

  // Start one on top.
  await openPanel("chat-38", 38);
  await press('[aria-label="Pull request actions"]');
  await page.waitFor(`!!document.querySelector('.menu')`);
  await shot("actions-menu");
  await pressText("Start a pull request on top", ".menu");
  await page.waitFor(`document.activeElement?.closest('.ws-stack-start')`);
  await page.type("Show rounded prices in the cart");
  await shot("start-on-top");
  await pressText("Start", ".dialog-footer");
  await page.waitFor(`window.__zuse.view.selectedChatId !== 'chat-38'`, 60_000);
  await stackSays("Round prices to the customer's currency", 60_000);
  await shot("started-on-top");
  assert.equal(world.prs.get(49).base, "currency-rounding");

  // Add to the merge queue from the merge menu.
  await openPanel("chat-38", 38);
  world.prs.get(38).checkMs = 1;
  await stackSays("Show rounded prices in the cart");
  await press(".ws-pr-merge button");
  await page.waitFor(`document.querySelector('.menu')?.innerText.includes("Merge when ready")`);
  await shot("merge-when-ready");
  await page.key("Escape", "Escape", 27);
  await queue(36);
  await entry(36, "merged");
  await queue(39);
  await queue(40);
  await queue(37);
  await press(".ws-pr-merge button");
  await pressText("Merge when ready", ".menu");
  await entry(40, "removed");
  await entry(39, "waitingForReview");
  await entry(37, "waitingForChecks");
  await says("3rd in queue");
  await openBoard();
  await page.waitFor(`document.querySelectorAll('.pr-queue-row').length === 3`);
  await says("Check test failed");
  await shot("merge-queue");
  await theme("light");
  await shot("merge-queue-light");
  await theme("dark");

  // Why it left, on the pull request itself.
  await pressText("Upgrade the build tools", ".pr-board");
  await page.waitFor(`document.querySelector('.ws-pr-props')?.innerText.includes('Check test failed')`);
  await shot("removed-with-reason");

  // A stacked one opened from the board shows its stack there too.
  await openChat("chat-42");
  await openBoard();
  await pressText("Show rounded prices in the cart", ".pr-board");
  await page.waitFor(`document.querySelector('.pr-detail [aria-label="Stack"]')?.innerText.includes("Round prices to the customer's currency")`);
  await shot("board-stack");

  // A restack that conflicts goes to that pull request's chat.
  github.push("search-ranking", "main", "Rank exact matches first", { "src/search.ts": "export const search = (query: string) => rank(index.find(query), { exactFirst: true });\n" });
  await openPanel("chat-47", 47);
  await stackSays("Needs restack");
  await pressText("Restack", '[aria-label="Stack"]');
  await stackSays("Conflict");
  await page.waitFor(`!/Restack/.test(document.querySelector('[aria-label="Stack"] .ws-pr-section-head').innerText)`);
  await shot("conflict-handed-over");

  // A repository with GitHub's own queue uses that one.
  world.githubQueue = true;
  await press('[aria-label="Refresh pull request"]');
  await wait(1500);
  await press(".ws-pr-merge button");
  await pressText("Add to GitHub's merge queue", ".menu");
  await page.waitFor(`/Waiting on checks/.test(document.querySelector('.ws-pr-props')?.innerText) && document.querySelector('.ws-pr-props').innerText.includes("GitHub's merge queue")`, 60_000);
  await shot("github-merge-queue");
  for (const number of [39, 37, 38]) await engine.rpc("RemoveFromMergeQueue", { url: github.url(number) });
  await openBoard();
  await page.waitFor(`document.querySelector('.pr-group')?.innerText.includes("GitHub's merge queue")`);
  await shot("github-merge-queue-list");

  // Merged outside the queue, the one above it is alone and still needs its restack.
  world.githubQueue = false;
  await openPanel("chat-38", 38);
  await press('[aria-label="Refresh pull request"]');
  await page.waitFor(`document.querySelector('.ws-pr-props')?.innerText.includes('Ready to merge')`);
  await press(".ws-pr-merge button");
  await pressText("Squash and merge", ".menu");
  await page.waitFor(`document.querySelector('.ws-pr-props')?.innerText.includes('Merged')`);
  await openBoard();
  await pressText("Show rounded prices in the cart", ".pr-board");
  await stackSays("Needs restack");
  await shot("last-of-its-stack");
  await pressText("Restack", '[aria-label="Stack"]');
  await page.waitFor(`!document.querySelector('[aria-label="Stack"]')`, 60_000);

  // GitHub refuses the new pull request: the dialog stays, with what became of the branch.
  await openPanel("chat-48", 48);
  await press('[aria-label="Pull request actions"]');
  await pressText("Start a pull request on top", ".menu");
  await page.waitFor(`document.activeElement?.closest('.ws-stack-start')`);
  await page.type("Suggest related products");
  world.refuse = "Validation Failed";
  await pressText("Start", ".dialog-footer");
  await page.waitFor(`document.querySelector('.dialog [role="alert"]')?.innerText.includes("Validation Failed. Its branch is pushed and has its own chat")`, 60_000);
  assert.ok(await page.eval(`!document.querySelector('.dialog input')`));
  await shot("start-failed");

  // The pane at its narrowest: titles give way before the status does.
  await page.eval(`localStorage.setItem('zuse.web.preferences.v1', JSON.stringify({ rightPanelWidth: 340, rightPanelSized: true }))`);
  await page.call("Page.reload");
  await page.waitFor(`window.__zuse?.state.workspaceSynced`);
  await openPanel("chat-48", 48);
  await stackSays("Search by product code");
  await shot("narrow-pane");

  assert.deepEqual(page.errors, []);
  console.log("stacks ok", { out, repository: REPOSITORY });
} catch (error) {
  await fail(error);
} finally {
  await page?.close();
  await engine?.close();
  await github?.close();
  rmSync(process.env.ZUSE_SHOTS ? root : join(root, "app"), { recursive: true, force: true });
}
