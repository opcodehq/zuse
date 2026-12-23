// Automatic pull request review from the settings to a clean pull request, against a real engine and checkout.
// Fixtures stand in for what this can't reach: the reviewer (ZUSE_REVIEW_EXECUTABLE), the agent CLI, and one loopback
// server that plays GitHub, account sign-in and Zuse Cloud's posting endpoint.
// Usage: node e2e/capture-auto-pr-review.mjs   (needs a zuse-cli built with --features local-acceptance;
// ZUSE_ASSETS reuses a build, ZUSE_PREVIEW_OUT picks the folder)
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";

const out = process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/web-auto-pr-review", import.meta.url).pathname;
mkdirSync(out, { recursive: true });
const golden = JSON.parse(readFileSync(new URL("../../../crates/protocol/tests/fixtures/review-plan-v1.json", import.meta.url)));
const scratch = mkdtempSync(join(tmpdir(), "zuse-auto-review-"));
const home = join(scratch, "home");
const branch = "retry-payments";
const url = "https://github.com/acme/storefront/pull/482";
const q = JSON.stringify;
const b64 = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
const jwt = (claims) => `${b64({ alg: "RS256", typ: "JWT" })}.${b64({ exp: Math.floor(Date.now() / 1000) + 86400, ...claims })}.${Buffer.from("fixture").toString("base64url")}`;

mkdirSync(join(home, ".codex"), { recursive: true });
writeFileSync(join(home, ".codex/auth.json"), q({
  tokens: {
    id_token: jwt({ email: "sam@example.test", "https://api.openai.com/auth": { chatgpt_plan_type: "pro", chatgpt_account_id: "fixture" } }),
    access_token: jwt({ sub: "fixture" }), refresh_token: "fixture", account_id: "fixture",
  },
  last_refresh: new Date().toISOString(),
}));

const git = (cwd, ...args) => execFileSync("git", ["-c", "user.name=Sam", "-c", "user.email=sam@example.test", ...args], { cwd, encoding: "utf8" }).trim();
function project(name) {
  const dir = join(scratch, name);
  mkdirSync(join(dir, "src/payments"), { recursive: true });
  writeFileSync(join(dir, "src/payments/retry.ts"), "export async function charge(order: Order) {\n  return provider.charge(order);\n}\n");
  // Different first commits, or the two would count as one project.
  writeFileSync(join(dir, "README.md"), `# ${name}\n`);
  git(dir, "init", "-q", "-b", "main");
  git(dir, "remote", "add", "origin", `https://github.com/acme/${name}.git`);
  git(dir, "add", ".");
  git(dir, "commit", "-qm", "Start");
  return dir;
}
const storefront = project("storefront");
const handbook = project("handbook");
const base = git(storefront, "rev-parse", "HEAD");
git(storefront, "switch", "-qc", branch);

/** What the fixture GitHub knows, and what each review should find. */
const world = { head: null, commits: [], reviews: [], threads: [], updated: new Date().toISOString(), finds: [], release: false, posted: 0, owned: [] };
const actor = (login) => ({ login, avatarUrl: "" });
function pullRequest() {
  const checks = { __typename: "CheckRun", name: "Tests", status: "COMPLETED", conclusion: "SUCCESS", detailsUrl: url, databaseId: 1, startedAt: world.updated, completedAt: world.updated };
  return {
    number: 482, title: "Retry failed payments", body: "Payments that time out are tried again up to three times.", url, state: "OPEN", isDraft: false, reviewDecision: "", mergeable: "MERGEABLE",
    additions: 9, deletions: 1, updatedAt: world.updated, closedAt: null, mergedAt: null, baseRefName: "main", baseRefOid: base, headRefName: branch, headRefOid: world.head,
    viewerDidAuthor: true, viewerLatestReviewRequest: null, author: actor("sam"), headRepository: { nameWithOwner: "acme/storefront" }, autoMergeRequest: null,
    reviewRequests: { nodes: [], pageInfo: { hasNextPage: false } }, files: { nodes: [{ path: "src/payments/retry.ts", additions: 9, deletions: 1 }] }, comments: { totalCount: 0, nodes: [] },
    reviews: { totalCount: world.reviews.length, nodes: world.reviews },
    commits: { nodes: world.commits.map((c) => ({ commit: { oid: c.sha, messageHeadline: c.message, authoredDate: c.at, committedDate: c.at, additions: 4, deletions: 1, authors: { nodes: [{ name: "Sam", user: { login: "sam" } }] } } })) },
    reviewThreads: { totalCount: world.threads.length, pageInfo: { hasNextPage: false, endCursor: null }, nodes: world.threads },
    statusCheckRollup: { commit: { oid: world.head }, state: "SUCCESS", contexts: { totalCount: 1, checkRunCountsByState: [{ state: "SUCCESS", count: 1 }], statusContextCountsByState: [], nodes: [checks] } },
  };
}
function repository(name) {
  const mine = name === "storefront" && world.head;
  return {
    defaultBranchRef: { name: "main" }, assignableUsers: { nodes: [{ login: "sam", name: "Sam", avatarUrl: "" }] }, pullRequest: mine ? pullRequest() : null,
    pullRequests: { pageInfo: { hasNextPage: false }, nodes: mine ? [{ number: 482, title: "Retry failed payments", url, headRefName: branch, baseRefName: "main", isDraft: false, isCrossRepository: false }] : [] },
  };
}
const requests = [];
const server = createServer(async (request, response) => {
  let text = "";
  for await (const chunk of request) text += chunk;
  const path = request.url.split("?")[0];
  requests.push(`${request.method} ${path}`);
  const send = (status, value) => { response.writeHead(status, { "content-type": "application/json" }); response.end(q(value)); };
  const json = () => JSON.parse(text);
  if (path === "/graphql") {
    const { query, variables = {} } = json();
    const data = { viewer: { login: "sam" }, rateLimit: { cost: 1, remaining: 4999, resetAt: new Date(Date.now() + 3600e3).toISOString() } };
    for (const [, alias, index] of query.matchAll(/(pr_(\d+)): repository/g)) data[alias] = repository(variables[`n${index}`]);
    if (variables.name) data.repository = repository(variables.name);
    return send(200, { data });
  }
  if (path === "/repos/acme/storefront/pulls/482") return send(200, { number: 482, state: "open", head: { sha: world.head, ref: branch }, base: { sha: base, ref: "main" } });
  if (path === "/gh/pr-list") return send(200, world.head ? [{ number: 482, title: "Retry failed payments", url, state: "OPEN", baseRefName: "main", headRefName: branch, updatedAt: world.updated, isCrossRepository: false, headRepositoryOwner: { login: "acme" }, isDraft: false, reviewDecision: "" }] : []);
  if (path === "/gh/repo-view") return send(200, { defaultBranchRef: { name: "main" } });
  if (path.endsWith("/check-runs")) return send(200, { total_count: 0, check_runs: [] });
  if (path.endsWith("/status")) return send(200, { state: "success", statuses: [] });
  // The agent's push and the reviewer's view of the pull request.
  if (path === "/fixture/push") {
    const { sha, message } = json();
    Object.assign(world, { head: sha, updated: new Date().toISOString() });
    world.commits.push({ sha, message, at: world.updated });
    world.threads.forEach((thread) => (thread.isOutdated = true));
    return send(200, {});
  }
  if (path === "/fixture/review") return send(200, { head: world.head, findings: world.finds[0] ?? [], release: world.release });
  if (path === "/fixture/reviewed") { world.finds.shift(); return send(200, {}); }
  if (path === "/user_management/authenticate") return send(200, { access_token: jwt({ sub: "user_sam" }), refresh_token: "fixture", user: { id: "user_sam", email: "sam@example.test", first_name: "Sam", last_name: null, email_verified: true } });
  // The chat owns the pull request it opened, as with a real Cloud sign-in.
  if (path === "/v1/cloud/github/pull-requests/claim") {
    if (!world.head) return send(404, { error: "not_found" });
    const { chatKey, source } = json();
    world.owned = [{ chatKey, repository: "acme/storefront", number: 482, url, title: "Retry failed payments", state: "open", draft: false, headRef: branch, claimedBy: source, claimedAt: Date.now() }];
    return send(200, { pullRequest: world.owned[0] });
  }
  if (path === "/v1/cloud/github/pull-requests/owned") return send(200, { pullRequests: world.owned });
  if (path === "/v1/cloud/github/pull-requests/inbox") return send(200, { events: [] });
  if (path === "/v1/cloud/github/reviews") {
    const { review } = json();
    const link = `${url}#pullrequestreview-${++world.posted}`;
    const at = new Date().toISOString();
    world.reviews.push({ id: `R${world.posted}`, url: link, viewerDidAuthor: false, body: review.body, state: "COMMENTED", createdAt: at, submittedAt: at, author: actor("zuse") });
    review.comments.forEach((c, i) => world.threads.push({
      id: `T${world.posted}-${i}`, isResolved: false, isOutdated: false, path: c.path, line: c.line, startLine: c.start_line ?? null, originalLine: c.line, originalStartLine: c.start_line ?? null, diffSide: "RIGHT", startDiffSide: "RIGHT",
      comments: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [{ id: `C${world.posted}-${i}`, url: link, body: c.body, createdAt: at, diffHunk: "", author: actor("zuse"), viewerDidAuthor: false, replyTo: null }] },
    }));
    world.updated = at;
    return send(200, { url: link, check: true, existing: false });
  }
  send(404, { error: "not_found" });
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const origin = `http://127.0.0.1:${server.address().port}`;

/** The reviewer: progress on stderr, then the report and the review to post, in the formats the engine checks. */
async function reviewer() {
  const { writeFileSync } = require("node:fs");
  const args = process.argv.slice(2);
  if (args.includes("--version")) return console.log("zuse-review 0.3.0");
  const at = (flag) => args[args.indexOf(flag) + 1];
  const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const ask = async (path) => (await fetch(process.env.FIXTURE_ORIGIN + path)).json();
  const say = (line) => process.stderr.write(`${line}\n`);
  const { head, findings } = await ask("/fixture/review");
  say("review-stage: fetching");
  await wait(800);
  say("review-stage: reviewing");
  say("review-step: Reading src/payments/retry.ts");
  await wait(1200);
  say("review-step: Reading src/payments/provider.ts");
  await wait(1200);
  if (findings.length) { say("review-stage: verifying"); say(`review-step: Double-checking: ${findings[0].title}`); }
  while (!(await ask("/fixture/review")).release) await wait(200);
  const golden = JSON.parse(process.env.FIXTURE_PLAN);
  const summary = findings.length > 1 ? "A payment that times out can be charged twice, and the last error is lost." : findings.length ? "The last error still doesn't reach the caller." : "Retries reuse one key, and the last error reaches the caller.";
  const candidate = (f) => ({ title: f.title, severity: f.severity, explanation: f.why, location: { path: "src/payments/retry.ts", revision: "head", start_line: f.start, end_line: f.end } });
  writeFileSync(at("--output"), JSON.stringify({ schema_version: 1, mode: "live", status: "complete", summary, quality: { complete: true }, scorecard: { unresolved: 0 }, snapshot: { head }, findings: findings.map((f) => ({ id: f.id, candidate: candidate(f) })) }));
  const body = `${summary}\n\n<!-- zuse-review:${golden.key} -->`;
  const comments = findings.map((f) => ({ path: "src/payments/retry.ts", line: f.end, side: "RIGHT", start_line: f.start, start_side: "RIGHT", body: `### ${f.title}\n\n${f.why}\n\n<!-- zuse-finding:${f.id} -->` }));
  writeFileSync(at("--publish-plan"), JSON.stringify({ ...golden, head, review: { ...golden.review, commit_id: head, body, comments }, check: { title: findings.length ? `${findings.length} issues found` : "No issues found", summary, findings: findings.length } }));
  await ask("/fixture/reviewed");
}

/** The agent: commits, "pushes" to the fixture GitHub and opens the pull request, or fixes what a review found. */
function agent() {
  const { createInterface } = require("node:readline");
  const { execFileSync } = require("node:child_process");
  const { existsSync, writeFileSync } = require("node:fs");
  const args = process.argv.slice(2);
  if (args.includes("--version")) return console.log("2.1.0");
  const emit = (event) => console.log(JSON.stringify(event));
  const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const git = (...rest) => execFileSync("git", ["-c", "user.name=Sam", "-c", "user.email=sam@example.test", ...rest], { encoding: "utf8" }).trim();
  let tools = 0;
  const run = async (command, output, ms = 400) => {
    const id = `tool-${process.pid}-${++tools}`;
    emit({ type: "assistant", message: { role: "assistant", model: "fixture", content: [{ type: "tool_use", id, name: "Bash", input: { command } }] } });
    await wait(ms);
    emit({ type: "user", message: { role: "user", content: [{ type: "tool_result", tool_use_id: id, content: output }] } });
  };
  const commit = async (body, message) => {
    writeFileSync("src/payments/retry.ts", body);
    git("add", ".");
    git("commit", "-qm", message);
    const sha = git("rev-parse", "HEAD");
    await run(`git commit -am ${JSON.stringify(message)}`, `[retry-payments ${sha.slice(0, 7)}] ${message}`);
    await fetch(`${process.env.FIXTURE_ORIGIN}/fixture/push`, { method: "POST", body: JSON.stringify({ sha, message }) });
    await run("git push origin HEAD:refs/heads/retry-payments", "Everything up to date");
  };
  const loop = (key, end) => `export async function charge(order: Order) {\n${key}  for (let attempt = 1; attempt <= 3; attempt++) {\n    try {\n      return await provider.charge(order${key ? ", { key }" : ""});\n    } catch (error) {\n${end}    }\n  }\n}\n`;
  let started = false;
  createInterface({ input: process.stdin }).on("line", async (line) => {
    const message = JSON.parse(line);
    if (message.request?.subtype === "initialize") {
      emit({ type: "control_response", response: { subtype: "success", request_id: message.request_id, response: { commands: [] } } });
      if (message.request_id === "zuse-command-probe") process.exit(0);
      return;
    }
    if (started || message.type !== "user") return;
    started = true;
    const prompt = JSON.stringify(message.message.content);
    emit({ type: "system", subtype: "init", session_id: "fixture", model: "fixture", tools: [] });
    let reply = "Done.";
    if (!existsSync("src/payments")) reply = "Retry failed payments"; // Naming the chat, outside the checkout.
    else if (prompt.includes("Zuse Review found")) {
      await run("cat src/payments/retry.ts", "export async function charge(order: Order) { … }", 500);
      while (!existsSync(process.env.FIXTURE_FIX)) await wait(200);
      const round = Number(/round (\d)/.exec(prompt)[1]);
      const last = ["      if (attempt === 3) throw error;\n", "      lastError = error;\n", "      if (attempt >= 3) return fail(error);\n"][round - 1];
      await commit(loop("  const key = order.id;\n", last), ["Reuse one key for every attempt", "Keep the last error", "Return the last error"][round - 1]);
      reply = !prompt.includes("charged twice") ? "I changed how the last error reaches the caller." : "Both findings were right. Every attempt now uses the order as its key, so a payment can't be taken twice, and the last error reaches the caller.";
    } else if (prompt.includes("Log each failed")) {
      await commit(loop("", "      log.warn(\"Payment failed\", { attempt });\n"), "Log each failed attempt");
      while (!existsSync(process.env.FIXTURE_DONE)) await wait(200);
      reply = "Each failed attempt is now logged, and the pull request has the new commit.";
    } else if (prompt.includes("Retry payments")) {
      await commit(loop("", ""), "Retry failed payments");
      await run("gh pr create --fill", "https://github.com/acme/storefront/pull/482");
      reply = "Payments that time out are now tried up to three times. I opened a pull request with the change.";
    }
    for (const text of reply.match(/[^]{1,24}/g)) emit({ type: "stream_event", event: { type: "content_block_delta", index: 0, delta: { type: "text_delta", text } } });
    emit({ type: "assistant", message: { role: "assistant", model: "fixture", content: [{ type: "text", text: reply }], usage: { input_tokens: 30000, output_tokens: 10 } } });
    emit({ type: "result", subtype: "success", session_id: "fixture", is_error: false, result: reply, usage: { input_tokens: 1, output_tokens: 1 }, modelUsage: { fixture: { contextWindow: 200000 } } });
    process.exit(0);
  });
}
/** `gh`, for the reads the engine still makes through it. First on PATH, so a real sign-in is never used. */
async function gh() {
  const args = process.argv.slice(2);
  if (args[0] === "auth") return console.log(args[1] === "token" ? "fixture" : "Logged in to github.com account sam");
  let body = "";
  if (args.includes("--input")) for await (const chunk of process.stdin) body += chunk;
  const path = args[0] === "api" && args.slice(1).find((arg) => !arg.startsWith("-") && arg !== "GET");
  const response = await fetch(`${process.env.FIXTURE_ORIGIN}/${path || `gh/${args.slice(0, 2).join("-")}`}`, body ? { method: "POST", body } : {});
  process.stdout.write(await response.text());
  process.exitCode = response.ok ? 0 : 1;
}
const fixFile = join(scratch, "fix-now");
const doneFile = join(scratch, "done-now");
// Written into each script: the reviewer runs without the engine's environment.
const fixture = { FIXTURE_ORIGIN: origin, FIXTURE_PLAN: q({ ...golden, repository: "acme/storefront", number: 482 }), FIXTURE_FIX: fixFile, FIXTURE_DONE: doneFile };
const script = (path, body) => { writeFileSync(path, `#!${process.execPath}\nObject.assign(process.env, ${q(fixture)});\n(${body})();\n`); chmodSync(path, 0o700); return path; };
const reviewerPath = script(join(scratch, "zuse-review"), reviewer);
const start = (assets, reviewerExecutable) => startEngine({
  assets,
  env: {
    HOME: home, CODEX_HOME: join(home, ".codex"), GH_TOKEN: "fixture", GIT_TERMINAL_PROMPT: "0", RUST_LOG: process.env.RUST_LOG ?? "error",
    ZUSE_LOCAL_GITHUB_ORIGIN: origin, ZUSE_LOCAL_DIRECTORY_ORIGIN: origin, ZUSE_API_URL: origin, ZUSE_CLOUD_API_URL: origin, ZUSE_ALLOW_LOOPBACK_ACCOUNT_HTTP: "1",
    ZUSE_REVIEW_EXECUTABLE: reviewerExecutable,
  },
  prepare: (profile) => {
    script(join(profile, "../bin/claude"), agent);
    script(join(profile, "../bin/gh"), gh);
    mkdirSync(join(profile, "account"), { recursive: true });
    writeFileSync(join(profile, "account/session.json"), q({ refreshToken: "fixture", user: { id: "user_sam", email: "sam@example.test", name: "Sam" } }), { mode: 0o600 });
  },
});

const built = process.env.ZUSE_ASSETS ? null : buildApp();
const assets = process.env.ZUSE_ASSETS ?? built;
let engine;
let page;
let shots = 0;
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const shot = async (name) => { await sleep(500); await page.screenshot(join(out, `${String(++shots).padStart(2, "0")}-${name}.png`)); console.log("captured", name); };
async function pressText(selector, label) {
  const find = `[...document.querySelectorAll(${q(selector)})].find((e) => e.textContent.trim().startsWith(${q(label)}))`;
  await page.waitFor(`!!(${find})`);
  await sleep(300); // Let an entrance finish, so the click lands.
  await page.eval(`(${find}).scrollIntoView({ block: "nearest" }); (${find}).setAttribute("data-capture", ""); true`);
  await page.press("[data-capture]");
  await page.eval(`document.querySelectorAll("[data-capture]").forEach((e) => e.removeAttribute("data-capture")); true`);
}
const send = async (text) => { await page.eval(`document.querySelector(".cmp-input").focus(); true`); await page.type(text); await page.key("Enter", "Enter", 13); };
const review = `document.querySelector(".pr-review")?.textContent`;
const says = (text, timeout = 60000) => page.waitFor(`(${review})?.includes(${q(text)})`, timeout);
const otherTheme = async (name) => {
  const theme = await page.eval(`document.documentElement.dataset.theme ?? ""`);
  await page.eval(`document.documentElement.dataset.theme = ${q(theme === "light" ? "dark" : "light")}; true`);
  await shot(name);
  await page.eval(`document.documentElement.dataset.theme = ${q(theme)}; true`);
};
async function open(executable) {
  engine = await start(assets, executable);
  const { deviceId } = await engine.rpc("EngineInfo");
  for (const [id, path] of [["handbook", handbook], ["storefront", storefront]]) await engine.rpc("Mutate", { op: "createSpace", spaceId: id, deviceId, path, name: id, gitDetected: true });
  page = await openBrowser(engine.url, { width: 1440, height: 900 });
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.spaces.storefront`);
  await page.waitFor(`!!document.querySelector(".cmp-input") && !!document.querySelector(".cmp-model-label")`);
}
async function settings() {
  await page.key(",", "Comma", 188, 2);
  await pressText(".st-nav .st-tab", "Pull requests");
  await page.waitFor(`document.body.textContent.includes("Zuse Review")`);
}
const toggle = async (label) => { await page.press(`.toggle[aria-label="${label}"], [role=switch][aria-label="${label}"]`); await page.waitFor(`document.querySelector('[role=switch][aria-label="${label}"]').getAttribute("aria-checked") === "true"`); };
async function chooseProject(name) {
  await pressText(".cmp-tray-chip", "No project");
  await page.waitFor(`[...document.querySelectorAll(".cmp-menu-row")].some((e) => e.textContent.trim() === ${q(name)})`);
  await page.eval(`[...document.querySelectorAll(".cmp-menu-row")].find((e) => e.textContent.trim() === ${q(name)}).click(); true`);
  await page.waitFor(`window.__zuse.view.draftProjectPath?.endsWith(${q(`/${name}`)})`);
}
async function openPullRequest() {
  await page.waitFor(`document.body.textContent.includes("I opened a pull request")`, 30000);
  await page.press('[aria-label="Show panel"]');
  await page.waitFor(`!!document.querySelector(".ws-strip-add")`);
  await sleep(700); // The panel slides in.
  await page.press(".ws-strip-add");
  await pressText(".ws-add-menu-row", "Pull requests");
  await pressText(".ws-pr-picker-row", "Retry failed payments");
  await page.waitFor(`!!document.querySelector(".pr-review")`, 30000);
  await page.eval(`document.querySelector(".pr-review").scrollIntoView({ block: "end" }); true`);
}
/** The pane has read the pull request again since the push: its commit and what was posted. */
const caughtUp = () => page.waitFor(`!/new commits since/i.test(${review}) && [...document.querySelectorAll(".ws-pr-section")].some((e) => e.textContent.startsWith("Feedback"))`, 120000);
/** The pull request isn't open yet, for the next engine. */
function startOver(release) {
  Object.assign(world, { head: null, commits: [], reviews: [], threads: [], owned: [], release });
  git(storefront, "reset", "-q", "--hard", base);
}
async function close() { await page?.close(); page = null; await engine?.close(); engine = null; }
const double = { id: "double-charge", severity: "high", start: 2, end: 6, title: "A payment that times out can be charged twice", why: "The provider may have accepted the first attempt. Each retry is a new charge." };
const lost = { id: "lost-error", severity: "medium", start: 5, end: 6, title: "The last error is lost", why: "After three failed attempts the function returns normally." };

try {
  // Off until someone turns it on; a repository can differ.
  await open(reviewerPath);
  await settings();
  await toggle("Review new pull requests");
  await page.waitFor(`document.querySelector('[aria-label="Review with"]')?.textContent.includes("sam@example.test")`);
  await shot("settings-review-new-pull-requests");
  await page.press('[aria-label="Add a repository"]');
  await pressText("[role=option]", "acme/handbook");
  await page.waitFor(`!!document.querySelector('[aria-label="Review pull requests in acme/handbook"]')`);
  await sleep(300);
  await page.press('[aria-label="Review pull requests in acme/handbook"]');
  await page.waitFor(`[...document.querySelectorAll("[role=option]")].some((e) => e.textContent.includes("Reviews: never"))`);
  await shot("settings-choose-for-one-repository");
  await pressText("[role=option]", "Reviews: never");
  await page.waitFor(`document.querySelector('[aria-label="Review pull requests in acme/handbook"]').textContent.includes("Reviews: never")`);
  await pressText("button", "Back to app");

  // The chat opens a pull request: a review starts by itself.
  world.finds = [[double, lost]];
  await chooseProject("storefront");
  await send("Retry payments that time out");
  await openPullRequest();
  await says("started automatically");
  await says("Reading src/payments/provider.ts");
  await shot("review-started-automatically");
  await sleep(16000); // A real review takes minutes; the pane reuses a read younger than 15 seconds.
  world.release = true;
  await says("A payment that times out can be charged twice");
  await says("2 open");
  await page.waitFor(`document.body.textContent.includes("Feedback")`, 30000);
  assert.equal((await engine.rpc("GetAutoReview", { url })).phase, "idle", "findings stay with the person while fixes are off");
  await shot("findings-listed");

  // Fixes on: the next push is reviewed, and what it finds goes to the chat.
  await settings();
  await toggle("Fix what the review finds");
  await shot("settings-fix-what-the-review-finds");
  await pressText("button", "Back to app");
  world.finds = [[double, lost], []];
  await send("Log each failed attempt too");
  await says("Reviews when the chat finishes working.", 120000);
  await shot("waiting-for-the-chat");
  writeFileSync(doneFile, "");
  await says("fixing, round 1 of 3", 120000);
  await page.waitFor(`document.querySelectorAll(".cmp-input").length && document.body.textContent.includes("Zuse Review found 2 findings")`);
  await caughtUp();
  await shot("findings-being-fixed");
  await otherTheme("findings-being-fixed-other-theme");
  world.release = false;
  writeFileSync(fixFile, "");
  await says("started automatically", 120000);
  await shot("the-fix-is-reviewed-again");
  world.release = true;
  await says("All findings fixed in 1 round", 60000);
  await caughtUp();
  await shot("fixed");
  const runs = await engine.rpc("ListCodeReviews");
  assert.equal(runs.length, 3, "one review per commit");
  assert.equal(new Set(runs.map((run) => run.head)).size, 3);
  assert.ok(runs.every((run) => run.automatic && run.reviewUrl));
  assert.deepEqual(page.errors, []);
  await close();

  // Findings that stay open: three rounds, then it stops for a person.
  startOver(true);
  world.finds = [[lost], [lost], [lost], [lost]];
  await open(reviewerPath);
  await engine.rpc("SetReviewSettings", { autoReview: true, fixReviewFindings: true });
  await chooseProject("storefront");
  await send("Retry payments that time out");
  await openPullRequest();
  await says("stopped after 3 rounds of fixes", 300000);
  await caughtUp();
  await shot("stopped-after-three-rounds");
  assert.equal((await engine.rpc("ListCodeReviews")).length, 4);
  assert.deepEqual(page.errors, []);
  await close();

  // No reviewer on this computer: it says so where the setting and the result are.
  startOver(false);
  await open(join(scratch, "missing-reviewer"));
  await settings();
  await shot("settings-reviewer-not-installed-and-off");
  await pressText("button", "Back to app");
  await engine.rpc("SetReviewSettings", { autoReview: true });
  await chooseProject("storefront");
  await send("Retry payments that time out");
  await openPullRequest();
  await says("isn't installed");
  await shot("reviewer-not-installed");
  await settings();
  await shot("settings-reviewer-not-installed");
} catch (error) {
  await page?.screenshot(join(out, "failed.png")).catch(() => {});
  console.error(engine?.log().slice(-2000));
  throw error;
} finally {
  await close();
  server.close();
  rmSync(scratch, { recursive: true, force: true });
  if (built) rmSync(built, { recursive: true, force: true });
}
