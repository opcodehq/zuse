// Reviews a pull request in the built app, with a real engine against the fixture GitHub in
// fixtures/github.mjs: drafts, sending, lost answers, new commits, Viewed, and who can't review.
// Run: ZUSE_SERVER=<debug zuse-cli> node e2e/capture-reviews.mjs   (ZUSE_SHOTS sets the folder)
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { comment, thread } from "./fixtures/github-reviews.mjs";
import { startGithub } from "./fixtures/github.mjs";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";

const root = mkdtempSync(join(tmpdir(), "zuse-reviews-"));
const out = process.env.ZUSE_SHOTS ?? join(root, "shots");
mkdirSync(out, { recursive: true });
const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
let assets, engine, page, github, count = 0;

const js = JSON.stringify;
const shot = async (name) => { await page.call("Input.dispatchMouseEvent", { type: "mouseMoved", x: 2, y: 2 }); await wait(450); await page.screenshot(join(out, `${String(++count).padStart(2, "0")}-${name}.png`)); console.log("shot", name); };
const says = (text, within = "body") => page.waitFor(`document.querySelector(${js(within)})?.innerText.includes(${js(text)})`, 20_000);
const press = async (selector) => { await page.waitFor(`!!document.querySelector(${js(selector)}) && !document.querySelector(${js(selector)}).disabled`); await page.press(selector); };
/** Marks the control whose own text starts with `text`, then clicks it like a person. */
const pressText = async (text, within = "body") => {
  const mark = `(() => { document.querySelector('[data-e2e]')?.removeAttribute('data-e2e'); const e = [...document.querySelectorAll(${js(within)} + ' :is(button, label, [role="tab"], [role="radio"])')].find(e => e.innerText.trim().startsWith(${js(text)}) && !e.disabled); if (!e) return false; e.dataset.e2e = ''; e.scrollIntoView({ block: 'nearest' }); return true; })()`;
  // The page may still draw it anew, so take it only once it has stayed.
  do { await page.waitFor(mark); await wait(150); } while (!(await page.eval(`!!document.querySelector('[data-e2e]')`)));
  await page.press("[data-e2e]");
};
const reload = async () => {
  await page.eval(`window.__old = true`);
  await page.call("Page.reload");
  await page.waitFor(`!window.__old && window.__zuse?.state.workspaceSynced && !!document.querySelector('[data-chat-id="chat-52"] .sb-row-open')`, 30_000);
};
const PANEL = ".ws-review-panel";
const openReview = async () => { if (!(await page.eval(`!!document.querySelector('${PANEL}')`))) await press(".ws-review-open"); await page.waitFor(`!!document.querySelector('${PANEL}')`); };
const closeReview = async () => { if (await page.eval(`!!document.querySelector('${PANEL}')`)) await page.key("Escape", "Escape", 27); await page.waitFor(`!document.querySelector('${PANEL}')`); };
/** Where a line's number is on screen, looking through the diff's shadow roots. */
const lineAt = async (path, line) => {
  const find = `(() => { const host = [...document.querySelectorAll('.pd-scroll diffs-container')].find(e => e.shadowRoot?.textContent.includes(${js(path)})); const cell = [...(host?.shadowRoot.querySelectorAll('[data-column-number]') ?? [])].findLast(e => e.innerText.trim() === ${js(String(line))}); const r = cell?.getBoundingClientRect(); return r?.width ? { x: r.x + r.width / 2, y: r.y + r.height / 2 } : null; })()`;
  await page.waitFor(find);
  return page.eval(find);
};
let held = false;
const mouse = (type, at) => { if (type !== "mouseMoved") held = type === "mousePressed"; return page.call("Input.dispatchMouseEvent", { type, ...at, button: type === "mouseMoved" && !held ? "none" : "left", buttons: held ? 1 : 0, clickCount: type === "mouseMoved" ? 0 : 1 }); };
/** Points at a line, presses its + and pulls it to `to`. */
const commentOn = async (path, from, to = from) => {
  await mouse("mouseMoved", await lineAt(path, from));
  const find = `(() => { for (const e of document.querySelectorAll('.pd-scroll diffs-container')) { const r = e.shadowRoot?.querySelector('[data-utility-button]')?.getBoundingClientRect(); if (r?.width) return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; } return null; })()`;
  await page.waitFor(find);
  const button = await page.eval(find);
  await mouse("mouseMoved", button);
  await mouse("mousePressed", button);
  if (to !== from) await mouse("mouseMoved", await lineAt(path, to));
  await mouse("mouseReleased", to === from ? button : await lineAt(path, to));
  await page.waitFor(`document.activeElement?.matches('[data-draft] textarea')`);
};
const openPanel = async (number) => {
  const id = `chat-${number}`;
  await press(`[data-chat-id="${id}"] .sb-row-open`);
  await page.waitFor(`window.__zuse.view.selectedChatId === ${js(id)}`);
  if (!(await page.eval(`window.__zuse.view.rightPanel === 'pullRequest'`))) {
    await page.eval(`(() => { const value = JSON.parse(sessionStorage.getItem('zuse.web.tab.v1')); sessionStorage.setItem('zuse.web.tab.v1', JSON.stringify({ ...value, rightPanel: 'pullRequest' })); })()`);
    // The app writes its own state on change, so set it as the page unloads.
    await reload();
  }
  await page.waitFor(`!!document.querySelector('.ws-linked-pr-row, .ws-pr-title')`);
  if (await page.eval(`document.querySelector('.ws-pr-title') && !document.querySelector('.ws-panel-header .ws-panel-title')?.innerText.includes('#${number}')`)) await press('[aria-label="All pull requests"]');
  if (await page.eval(`!document.querySelector('.ws-pr-title')`)) await pressText(`#${number}`, ".ws-linked-pr-list");
  await page.waitFor(`document.querySelector('.ws-panel-header .ws-panel-title')?.innerText.includes('#${number}') && !!document.querySelector('.ws-pr-title')`);
};
const openFiles = async (number) => { await openPanel(number); await pressText("Files", ".ws-pr-detail"); await page.waitFor(`[...document.querySelectorAll('.pd-scroll diffs-container')].some(e => e.shadowRoot?.querySelector('[data-column-number]'))`); };
const review = (number) => engine.rpc("WatchPullRequestReview", { url: github.url(number) });
const drafts = `document.querySelectorAll('.pd-scroll [data-draft]').length`;

try {
  assets = buildApp(join(root, "app"));
  github = await startGithub(join(root, "github"));
  const { world } = github;
  const checkout = ["export function checkout(cart: Cart) {", "  const total = sum(cart);", "  if (total === 0) return;", "  return pay(cart, total);", "}", ""];
  const base = { "README.md": "# Storefront\n", "src/checkout.ts": checkout.join("\n"), "src/tax.ts": "export const TAX = 0.2;\n" };
  github.git(github.work, "checkout", "--quiet", "-b", "main");
  mkdirSync(join(github.work, "src"), { recursive: true });
  for (const [path, content] of Object.entries(base)) writeFileSync(join(github.work, path), content);
  github.git(github.work, "add", "--all");
  github.git(github.work, "commit", "--quiet", "-m", "Start");
  github.git(github.work, "push", "--quiet", "-u", "origin", "main");
  const pr = (number, title, head, files, extra = {}) => { github.push(head, "main", title, files); return github.add({ number, title, head, base: "main", body: `${title}.`, ...extra }); };
  const discounts = ["export function checkout(cart: Cart, code?: string) {", "  const total = sum(cart);", "  const discount = codes.get(code) ?? 0;", "  const due = total - total * discount;", "  if (due === 0) return;", "  track(\"checkout\", { total, code });", "  return pay(cart, due);", "}", ""];
  const others = pr(52, "Apply discount codes at checkout", "discount-codes", { "src/checkout.ts": discounts.join("\n"), "src/codes.ts": "export const codes = new Map<string, number>([\n  [\"WELCOME\", 0.1],\n  [\"SUMMER\", 0.25],\n]);\n", "README.md": "# Storefront\n\nDiscount codes live in `src/codes.ts`.\n" }, { author: "sam-rivera", threads: [thread("src/codes.ts", 3, [comment("robin-lee", "Does this one run out in September?"), comment("sam-rivera", "Yes, I'll add an end date.")])], viewed: { "README.md": "VIEWED" } });
  pr(53, "Update tax rates for 2027", "tax-rates", { "src/tax.ts": "export const TAX = 0.21;\n" });
  const locked = pr(54, "Say when the shop is open", "opening-hours", { "README.md": "# Storefront\n\nOpen every day.\n" }, { author: "robin-lee", locked: true });
  world.next = 55;

  engine = await startEngine({ assets, env: github.env });
  page = await openBrowser(engine.url, { width: 1440, height: 900 });
  const theme = (value) => page.call("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value }] });
  await theme("dark");
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  await page.eval(`localStorage.setItem('zuse.web.preferences.v1', JSON.stringify({ rightPanelWidth: 720, rightPanelSized: true }))`);
  const deviceId = await page.eval(`window.__zuse.state.localDeviceId`);
  await engine.rpc("Mutate", { op: "createSpace", spaceId: "store", deviceId, path: github.work, name: "storefront", gitDetected: true });
  for (const row of [...world.prs.values()]) {
    const id = `chat-${row.number}`;
    await engine.rpc("Mutate", { op: "createChat", chatId: id, spaceId: "store", deviceId, cwd: github.checkout(row.head), branch: row.head, config: { harness: "claude-code", model: null, reasoning: null, sandbox: "workspace-write" } });
    await engine.rpc("Mutate", { op: "renameChat", chatId: id, title: row.title });
  }
  await reload();

  // While GitHub is asked who may review, and before anything is written.
  let answer;
  github.reviews.hold = new Promise((resolve) => (answer = resolve));
  await openFiles(52);
  await openReview();
  await says("Checking your access", PANEL);
  await shot("checking-access");
  github.reviews.hold = null;
  answer();
  await says("Nothing written yet", PANEL);
  await shot("nothing-written");
  assert.equal(await page.eval(`document.querySelector('.ws-review-progress').innerText.trim()`), "1 of 3 viewed");
  await closeReview();
  await says("Does this one run out in September?", ".pd-scroll");
  await page.waitFor(`document.querySelector('[aria-label="Mark README.md as viewed"]')?.getAttribute('aria-checked') === 'true'`);
  await mouse("mouseMoved", await lineAt("src/checkout.ts", 6));
  await wait(300);
  await page.screenshot(join(out, "00-point-at-a-line.png"));

  // Two drafts: one line and a range. Nothing is on GitHub until it's sent.
  await commentOn("src/checkout.ts", 6);
  await page.type("Please leave the code out of this event, it can hold someone's name.");
  await shot("writing-a-comment");
  await pressText("Add to review", "[data-draft]");
  await commentOn("src/checkout.ts", 3, 4);
  await page.type("Can you round this to whole cents?");
  await says("Lines 3 to 4", ".pd-scroll");
  await pressText("Add to review", "[data-draft]");
  await shot("two-drafts");
  await theme("light");
  await shot("two-drafts-light");
  await pressText("2 drafts", ".ws-review-bar");
  await openReview();
  await page.eval(`document.querySelector('${PANEL} textarea').focus()`);
  await page.type("Nice and small. Two things before this goes in.");
  await pressText("Request changes", `${PANEL} .ws-review-verdicts`);
  await page.waitFor(`document.querySelectorAll('${PANEL} .ws-review-list button').length === 2`);
  await shot("review-panel-light");
  await theme("dark");
  await shot("review-panel");
  await pressText("Please leave the code out", `${PANEL} .ws-review-list`);
  await page.waitFor(`!document.querySelector('${PANEL}')`);
  await wait(500);
  await shot("jumped-to-a-draft");
  assert.deepEqual(world.writes, [], "drafts stay in Zuse");
  assert.equal(others.reviews?.length ?? 0, 0, "GitHub has no review yet");

  // Everything is still there after the page goes away.
  await wait(600);
  await reload();
  await openFiles(52);
  await page.waitFor(`${drafts} === 2`);
  await openReview();
  assert.equal(await page.eval(`document.querySelector('${PANEL} textarea').value`), "Nice and small. Two things before this goes in.");
  assert.equal(await page.eval(`document.querySelector('${PANEL} input:checked').value`), "comment", "a verdict is chosen anew");

  // New commits: one comment moves with its line, the other lost its line and keeps its text.
  github.push("discount-codes", "main", "Round the discount", { "src/checkout.ts": ["import { codes } from \"./codes\";", "", discounts[0], discounts[1], "  const due = afterDiscount(total, codes.get(code));", ...discounts.slice(4)].join("\n") });
  others.updated = Date.now();
  await closeReview();
  await press('[aria-label="Refresh pull request"]');
  await page.waitFor(`${drafts} === 1`, 30_000);
  await openReview();
  await says("1 comment no longer fits the changes", PANEL);
  await says("Can you round this to whole cents?", PANEL);
  assert.equal((await review(52)).drafts.find((draft) => draft.body.startsWith("Please leave")).place.line, 7, "the comment followed its line");
  await shot("new-commits");

  // A rate limit posts nothing and keeps everything.
  await pressText("Request changes", `${PANEL} .ws-review-verdicts`);
  github.reviews.limited = true;
  await pressText("Submit review", `${PANEL} .ws-review-foot`);
  await page.waitFor(`!!document.querySelector('${PANEL} .ws-banner, ${PANEL} [data-tone="danger"]')`, 30_000);
  await shot("rate-limit");
  assert.equal(others.reviews?.length ?? 0, 0, "nothing reached GitHub");
  github.reviews.limited = false;
  // Zuse asks nothing until the time GitHub gave is over.
  await wait(1100);

  // GitHub takes the review, but its answer is lost. Pressing twice doesn't post twice either.
  github.reviews.loseNext = "after";
  await page.waitFor(`!document.querySelector('${PANEL} .ws-review-foot [data-variant="primary"]').disabled`, 90_000);
  await page.eval(`(() => { const send = document.querySelector('${PANEL} .ws-review-foot [data-variant="primary"]'); send.click(); send.click(); })()`);
  await page.waitFor(`!!document.querySelector('${PANEL} .ws-review-sent')`, 60_000);
  await wait(1000);
  assert.deepEqual(world.writes, ["review #52 REQUEST_CHANGES"]);
  assert.equal(others.reviews.length, 1);
  // The comment without a place stays, and the sheet says both. Its text can still be used.
  await says("1 comment no longer fits the changes", PANEL);
  assert.equal((await review(52)).drafts.length, 1);
  await shot("sent-one-left");
  await pressText("Move to summary", PANEL);
  await page.waitFor(`document.querySelector('${PANEL} textarea').value.includes("Can you round this to whole cents?")`);
  await page.eval(`(() => { const e = document.querySelector('${PANEL} textarea'); e.value = ""; e.dispatchEvent(new InputEvent("input", { bubbles: true })); })()`);
  await page.waitFor(`!!document.querySelector('${PANEL} .ws-review-sent') && !document.querySelector('${PANEL} .ws-review-lost')`);
  await shot("sent");
  await theme("light");
  await shot("sent-light");
  await theme("dark");
  await closeReview();
  await says("Changes requested", ".ws-review-bar");
  await says("Please leave the code out of this event", ".pd-scroll");
  await page.waitFor(`${drafts} === 0`);

  // Answer a thread and post only that, then resolve it and open it again.
  const talk = others.threads[0];
  await page.eval(`(() => { window.__diff = document.querySelector('.pd-scroll'); [...document.querySelectorAll('.ws-diff-thread')].find(e => e.innerText.includes("run out in September")).id = "talk"; })()`);
  await pressText("Reply", "#talk");
  await page.waitFor(`document.activeElement?.matches('[data-draft] textarea')`);
  await page.type("Thanks, that's enough for me.");
  await page.waitFor(`[...document.querySelectorAll('.pd-marks')].some(e => e.innerText.includes("1 draft"))`);
  await shot("reply");
  await pressText("Post now", "[data-draft]");
  for (let i = 0; i < 100 && talk.comments.at(-1).body !== "Thanks, that's enough for me."; i++) await wait(100);
  await page.waitFor(`${drafts} === 0`, 30_000);
  assert.equal(talk.comments.at(-1).body, "Thanks, that's enough for me.");
  assert.deepEqual(world.writes.slice(1), ["review #52 COMMENT"]);
  await says("Thanks, that's enough for me.", "#talk");
  assert.equal(await page.eval(`window.__diff === document.querySelector('.pd-scroll')`), true, "posting keeps the diff on screen");
  await pressText("Resolve", "#talk");
  await says("Resolved", ".pd-scroll");
  for (let i = 0; i < 100 && !talk.resolved; i++) await wait(100);
  assert.equal(talk.resolved, true);
  await shot("resolved");
  await pressText("Reopen", "#talk");
  for (let i = 0; i < 100 && talk.resolved; i++) await wait(100);
  assert.equal(talk.resolved, false);

  // Viewed goes both ways.
  await press('[aria-label="Mark src/codes.ts as viewed"]');
  for (let i = 0; i < 100 && others.viewed["src/codes.ts"] !== "VIEWED"; i++) await wait(100);
  assert.equal(others.viewed["src/codes.ts"], "VIEWED");
  others.viewed["README.md"] = "DISMISSED";
  await press('[aria-label="Refresh pull request"]');
  await says("Changed since viewed", ".pd-scroll");
  await shot("viewed");

  // Your own pull request says what you can't do before you write.
  await openFiles(53);
  await openReview();
  await page.waitFor(`document.querySelector('${PANEL} input[value="approve"]')?.disabled && !!document.querySelector('${PANEL} .ws-review-why')`);
  await shot("your-own");
  await closeReview();

  // A review already started on GitHub can be continued here.
  world.prs.get(53).reviews = [{ id: "R-github", login: "alex", state: "PENDING", body: "", at: "2026-12-20T10:00:00Z" }];
  world.prs.get(53).threads = [thread("src/tax.ts", 1, [comment("alex", "Check this with the new table.", { review: "R-github" })])];
  await press('[aria-label="Refresh pull request"]');
  await openReview();
  await says("You started a review on GitHub with 1 comment", PANEL);
  await shot("started-on-github");
  await pressText("Continue it here", PANEL);
  await closeReview();
  await page.waitFor(`${drafts} === 1`, 30_000);
  for (let i = 0; i < 100 && world.prs.get(53).reviews.length; i++) await wait(100);
  assert.equal(world.prs.get(53).reviews.length, 0, "it is taken off GitHub once Zuse has it");
  await page.waitFor(`![...document.querySelectorAll('.ws-diff-thread')].some(e => e.innerText.includes("Draft on GitHub"))`, 30_000);

  // Where nobody new may comment, there is nothing to write in.
  assert.ok(locked.locked);
  world.prs.get(54).archived = true;
  await openFiles(54);
  await page.waitFor(`!!document.querySelector('.ws-review-cannot') && !document.querySelector('.ws-review-open')`);
  await shot("cannot-review");

  assert.deepEqual(page.errors, []);
  console.log("reviews work; pictures in", out);
} catch (error) {
  await page?.screenshot(join(tmpdir(), "zuse-reviews-failed.png")).catch(() => {});
  console.error(await page?.eval(`document.querySelector('${PANEL}')?.innerText + "\\n--\\n" + document.querySelector('.ws-pr-detail, main')?.innerText.slice(0, 3000)`).catch(() => ""));
  console.error("errors", page?.errors, "writes", github?.world.writes);
  console.error("review", await engine?.rpc("WatchPullRequestReview", { url: github.url(52) }).then(js, (e) => e.message));
  console.error(engine?.log().split("\n").slice(-15).join("\n"));
  throw error;
} finally {
  await page?.close();
  await engine?.close();
  await github?.close();
  rmSync(process.env.ZUSE_SHOTS ? root : join(root, "app"), { recursive: true, force: true });
}
