// A GitHub for end-to-end checks: pull requests over a real bare repository, answered over HTTP to
// the engine (ZUSE_GITHUB_API_URL, development builds only) and to a stand-in `gh` on PATH.
// Nothing here reaches the network.
import { execFileSync } from "node:child_process";
import { createServer } from "node:http";
import { chmodSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createReviews } from "./github-reviews.mjs";

export const REPOSITORY = "acme/storefront";
const LOGIN = "alex";

export async function startGithub(root) {
  const bare = join(root, "remote.git");
  const work = join(root, "storefront");
  const gitconfig = join(root, "gitconfig");
  const ssh = join(root, "ssh");
  const slow = join(root, "slow-pushes");
  mkdirSync(root, { recursive: true });
  writeFileSync(gitconfig, `[user]\n\tname = Alex\n\temail = alex@example.invalid\n[init]\n\tdefaultBranch = main\n[core]\n\tsshCommand = ${ssh}\n`);
  // The remote keeps its GitHub address, which the engine reads; "ssh" serves the bare repository.
  writeFileSync(ssh, `#!/bin/sh\ncase "$*" in\n  *git-upload-pack*) exec git-upload-pack "${bare}" ;;\n  *git-receive-pack*) [ -e "${slow}" ] && sleep 3; exec git-receive-pack "${bare}" ;;\nesac\nexit 1\n`);
  chmodSync(ssh, 0o700);
  const env = { ...process.env, GIT_CONFIG_GLOBAL: gitconfig, GIT_CONFIG_SYSTEM: "/dev/null", GIT_SSH_COMMAND: ssh };
  const git = (cwd, ...args) => execFileSync("git", args, { cwd, env, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
  const tryGit = (cwd, ...args) => { try { return git(cwd, ...args); } catch { return null; } };
  git(root, "init", "--quiet", "--bare", bare);
  git(root, "clone", "--quiet", `git@github.com:${REPOSITORY}.git`, work);

  const world = { prs: new Map(), stacks: [], githubQueue: false, /** Branches need the latest base to merge. */ strict: false, /** Answer the next pull request with this error. */ refuse: null, inQueue: new Map(), writes: [], next: 44 };
  /** When each commit was first seen, so its checks take time to finish. */
  const seen = new Map();
  let branches = new Map();
  /** Branches as they are now, and the refs GitHub keeps for each pull request. */
  const refresh = () => {
    branches = new Map(git(bare, "for-each-ref", "--format=%(refname:lstrip=2) %(objectname)", "refs/heads").split("\n").filter(Boolean).map((line) => line.split(" ")));
    execFileSync("git", ["update-ref", "--stdin"], { cwd: bare, env, input: [...world.prs.values()].map((pr) => `update refs/pull/${pr.number}/head ${head(pr)}\n`).join("") });
  };
  const head = (pr) => pr.kept ?? branches.get(pr.head);
  const stackOf = (number) => world.stacks.findIndex((stack) => stack.includes(number));

  const checkState = (pr) => {
    const sha = head(pr);
    if (!seen.has(sha)) seen.set(sha, Date.now());
    if (Date.now() - seen.get(sha) < (pr.checkMs ?? 0)) return "PENDING";
    return pr.fails ? "FAILURE" : "SUCCESS";
  };
  const rollup = (pr) => {
    const state = checkState(pr);
    const run = (name, conclusion) => ({ name, status: conclusion ? "COMPLETED" : "IN_PROGRESS", conclusion, detailsUrl: "", databaseId: 1, startedAt: null, completedAt: null });
    const nodes = [run("lint", "SUCCESS"), run("test", state === "PENDING" ? null : state)];
    const counts = state === "SUCCESS" ? [{ state: "SUCCESS", count: 2 }] : [{ state: "SUCCESS", count: 1 }, { state: state === "PENDING" ? "IN_PROGRESS" : state, count: 1 }];
    return { commit: { oid: head(pr) }, state, contexts: { totalCount: 2, checkRunCountsByState: counts, statusContextCountsByState: [], nodes } };
  };
  const mergedTree = (base, tip) => tryGit(bare, "merge-tree", "--write-tree", base, tip)?.split("\n")[0] ?? null;
  const mergeable = (pr) => (pr.state !== "OPEN" ? "UNKNOWN" : mergedTree(`refs/heads/${pr.base}`, head(pr)) ? "MERGEABLE" : "CONFLICTING");
  const url = (number) => `https://github.com/${REPOSITORY}/pull/${number}`;
  const person = { login: LOGIN, avatarUrl: null };
  const baseSha = (pr) => pr.baseSha ?? git(bare, "rev-parse", `refs/heads/${pr.base}`);
  const files = (pr) => {
    const from = tryGit(bare, "merge-base", baseSha(pr), head(pr)) ?? baseSha(pr);
    return (tryGit(bare, "diff", "--numstat", from, head(pr)) ?? "").split("\n").filter(Boolean).map((line) => { const [additions, deletions, path] = line.split("\t"); return { path, additions: +additions || 0, deletions: +deletions || 0 }; });
  };
  const diff = (pr) => git(bare, "diff", tryGit(bare, "merge-base", baseSha(pr), head(pr)), head(pr));
  const reviews = createReviews({ login: LOGIN, prs: world.prs, diff, files, head, url, writes: world.writes });
  const node = (pr) => {
    const changed = files(pr), listed = reviews.listed(pr);
    return {
      number: pr.number, title: pr.title, body: pr.body ?? "", url: url(pr.number), state: pr.state, isDraft: !!pr.draft, reviewDecision: pr.review ?? null, mergeable: mergeable(pr),
      additions: changed.reduce((n, f) => n + f.additions, 0), deletions: changed.reduce((n, f) => n + f.deletions, 0), createdAt: "2026-12-01T09:00:00Z", updatedAt: new Date(pr.updated).toISOString(), closedAt: null, mergedAt: null,
      baseRefName: pr.base, baseRefOid: baseSha(pr), headRefName: pr.head, headRefOid: head(pr), viewerDidAuthor: !pr.author, viewerLatestReviewRequest: null, author: pr.author ? { login: pr.author, avatarUrl: null } : person,
      headRepository: { nameWithOwner: REPOSITORY }, repository: { nameWithOwner: REPOSITORY }, autoMergeRequest: null, reviewRequests: { nodes: [], pageInfo: { hasNextPage: false } }, files: { nodes: changed },
      comments: { totalCount: 0, nodes: [] }, reviews: { totalCount: listed.length, nodes: listed }, reviewThreads: { totalCount: pr.threads?.length ?? 0, nodes: [], pageInfo: { hasNextPage: false } }, commits: { nodes: [] }, statusCheckRollup: rollup(pr),
      isCrossRepository: false, headRepositoryOwner: { login: "acme" },
      id: `PR_${pr.number}`, isMergeQueueEnabled: world.githubQueue, mergeQueueEntry: world.inQueue.get(pr.number) ?? null,
    };
  };
  const behind = (pr) => pr.state === "OPEN" && git(bare, "rev-list", "--count", `${head(pr)}..refs/heads/${pr.base}`) !== "0";
  const rest = (pr) => ({
    number: pr.number, title: pr.title, html_url: url(pr.number), state: pr.state === "OPEN" ? "open" : "closed", merged_at: pr.state === "MERGED" ? "2026-12-01T00:00:00Z" : null, draft: !!pr.draft,
    base: { ref: pr.base, repo: { full_name: REPOSITORY, default_branch: "main" } }, head: { ref: pr.head, sha: head(pr), repo: { full_name: REPOSITORY } }, stack: stackOf(pr.number) >= 0 ? { number: stackOf(pr.number) + 1 } : null,
    mergeable_state: world.strict && behind(pr) ? "behind" : "clean",
  });
  const open = () => [...world.prs.values()].filter((pr) => pr.state === "OPEN").sort((a, b) => b.updated - a.updated);

  const graphql = (query, variables) => {
    if (query.includes("dequeuePullRequest")) { world.inQueue.delete(+variables.id.slice(3)); return { dequeuePullRequest: { clientMutationId: null } }; }
    const repository = { nameWithOwner: REPOSITORY, viewerDefaultMergeMethod: "SQUASH", defaultBranchRef: { name: "main" }, assignableUsers: { nodes: [] } };
    if (query.includes("search(query")) {
      const rows = /review-requested/.test(variables.search) ? [] : open();
      return { repository, search: { issueCount: rows.length, pageInfo: { hasNextPage: false, endCursor: null }, nodes: rows.map(node) } };
    }
    if (variables.o0) return Object.fromEntries(Object.keys(variables).filter((key) => /^p\d+$/.test(key)).map((key) => { const pr = world.prs.get(+variables[key]); return [`pr_${key.slice(1)}`, { pullRequest: pr ? node(pr) : null }]; }));
    if (query.includes("pullRequests(")) repository.pullRequests = { pageInfo: { hasNextPage: false }, nodes: open().map(node) };
    if (variables.number) { const pr = world.prs.get(+variables.number); repository.pullRequest = pr ? node(pr) : null; }
    return { viewer: { login: LOGIN }, repository };
  };

  const api = (method, path, body) => {
    const parsed = new URL(path, "http://github");
    const parts = decodeURIComponent(parsed.pathname).replace(/^\//, "").replace(`repos/${REPOSITORY}`, "repo").split("/");
    const missing = { status: 404, body: { message: "Not Found" } };
    if (parts[0] !== "repo") return missing;
    if (parts.length === 1) return { status: 200, body: { full_name: REPOSITORY, default_branch: "main" } };
    const [, kind, id, ...tail] = parts;
    if (kind === "branches") { const sha = tryGit(bare, "rev-parse", `refs/heads/${[id, ...tail].join("/")}`); return sha ? { status: 200, body: { commit: { sha } } } : missing; }
    if (kind === "compare") {
      const [from, to] = [id, ...tail].join("/").split("...");
      const base = tryGit(bare, "rev-parse", from), tip = tryGit(bare, "rev-parse", to);
      if (!base || !tip) return missing;
      const [behind, ahead] = git(bare, "rev-list", "--left-right", "--count", `${base}...${tip}`).split("\t").map(Number);
      return { status: 200, body: { behind_by: behind, ahead_by: ahead, base_commit: { sha: base } }, diff: () => git(bare, "diff", `${base}...${tip}`) };
    }
    if (kind === "pulls" && id) {
      const pr = world.prs.get(+id);
      if (!pr) return missing;
      if (method === "PUT" && tail[0] === "update-branch") {
        const tip = head(pr);
        if (body.expected_head_sha !== tip) return { status: 422, body: { message: "expected head sha didn’t match current head ref." } };
        const tree = mergedTree(`refs/heads/${pr.base}`, tip);
        if (!tree) return { status: 422, body: { message: "merge conflict between base and head" } };
        world.writes.push(`update-branch #${id}`);
        pr.updated = Date.now();
        git(bare, "update-ref", `refs/heads/${pr.head}`, commit(tree, `Merge ${pr.base}`, tip, baseSha(pr)));
        return { status: 202, body: { message: "Updating pull request branch." } };
      }
      if (method === "PATCH") { world.writes.push(`base #${id} ${body.base}`); pr.base = body.base; pr.updated = Date.now(); }
      return { status: 200, body: rest(pr), diff: () => diff(pr) };
    }
    if (kind === "pulls" && method === "POST" && world.refuse) return { status: 422, body: { message: world.refuse } };
    if (kind === "pulls" && method === "POST") {
      const pr = add({ number: world.next++, title: body.title, head: body.head, base: body.base, draft: body.draft });
      refresh();
      return { status: 201, body: rest(pr) };
    }
    if (kind === "pulls") {
      const want = parsed.searchParams;
      return { status: 200, body: [...world.prs.values()].filter((pr) => (want.get("state") !== "closed" || pr.state !== "OPEN") && (!want.get("head") || `acme:${pr.head}` === want.get("head")) && (!want.get("base") || pr.base === want.get("base"))).map(rest) };
    }
    if (kind === "stacks") {
      if (method === "POST" && !id) { world.stacks.push(body.pull_requests); return { status: 201, body: { number: world.stacks.length } }; }
      if (method === "POST") { world.stacks[+id - 1].push(...body.pull_requests); return { status: 200, body: {} }; }
      if (id) return { status: 200, body: { number: +id, pull_requests: (world.stacks[+id - 1] ?? []).map((number) => ({ number })) } };
    }
    return missing;
  };

  const flag = (args, name) => { const at = args.indexOf(name); return at < 0 ? undefined : args[at + 1]; };
  const commit = (tree, message, ...parents) => execFileSync("git", ["commit-tree", tree, ...parents.flatMap((parent) => ["-p", parent]), "-m", message], { cwd: bare, env, encoding: "utf8" }).trim();
  /** One `gh` command: `[ok, output]`. */
  const gh = (args, stdin) => {
    const [group, action] = args;
    if (group === "auth") return [true, action === "token" ? "fixture" : ""];
    if (group === "repo") return [true, JSON.stringify({ defaultBranchRef: { name: "main" } })];
    if (group === "api") {
      const fields = {};
      let method = "GET", path;
      for (let i = 1; i < args.length; i++) {
        if (args[i] === "--method" || args[i] === "-X") method = args[++i];
        else if (args[i] === "-f" || args[i] === "-F") { const [key, ...value] = args[++i].split("="); fields[key] = value.join("="); }
        else if (args[i] === "-H" || args[i] === "--input") i++;
        else if (!args[i].startsWith("-")) path ??= args[i];
      }
      if (path === "graphql") {
        const asked = stdin ? JSON.parse(stdin) : { query: fields.query, variables: fields };
        const reply = reviews.graphql(asked.query, asked.variables);
        return [!reply?.errors, JSON.stringify(reply ?? { data: graphql(asked.query, asked.variables) })];
      }
      const reply = api(method, path, stdin ? JSON.parse(stdin) : fields);
      if (args.some((arg) => arg.includes("github.diff"))) return [true, reply.diff?.() ?? ""];
      return reply.status < 300 ? [true, JSON.stringify(reply.body)] : [false, JSON.stringify(reply.body), `gh: ${reply.body.message} (HTTP ${reply.status})`];
    }
    if (action === "list") return [true, JSON.stringify([...world.prs.values()].filter((pr) => pr.head === flag(args, "--head")).map(node))];
    const pr = world.prs.get(+(args[2]?.split("/").pop() ?? 0));
    if (!pr) return [false, "", "no pull requests found"];
    pr.updated = Date.now();
    world.writes.push(`${action} #${pr.number}`);
    const base = `refs/heads/${pr.base}`;
    if (action === "ready") { pr.draft = args.includes("--undo"); return [true, ""]; }
    if (action === "merge") {
      if (world.githubQueue) { world.inQueue.set(pr.number, { state: "AWAITING_CHECKS", position: world.inQueue.size + 1 }); return [true, ""]; }
      if (flag(args, "--match-head-commit") !== head(pr)) return [false, "", "Head branch was modified. Review and try the merge again."];
      const tree = mergedTree(base, head(pr));
      if (world.strict && behind(pr)) return [false, "", "Pull request is not mergeable"];
      if (!tree || checkState(pr) !== "SUCCESS") return [false, "", "Pull request is not mergeable"];
      const tip = head(pr), onto = git(bare, "rev-parse", base);
      git(bare, "update-ref", base, commit(tree, `${pr.title} (#${pr.number})`, onto));
      Object.assign(pr, { kept: tip, baseSha: onto, state: "MERGED" });
      // GitHub deletes the merged branch and moves what was based on it.
      for (const above of open()) if (above.base === pr.head) above.base = pr.base;
      git(bare, "update-ref", "-d", `refs/heads/${pr.head}`);
      return [true, ""];
    }
    if (action === "close") { pr.kept = head(pr); pr.state = "CLOSED"; return [true, ""]; }
    return [false, "", `unexpected gh ${args.join(" ")}`];
  };

  const checkout = (branch) => git(work, "worktree", "list", "--porcelain").split("\n\n").find((entry) => entry.split("\n").includes(`branch refs/heads/${branch}`))?.split("\n")[0].slice("worktree ".length);

  function add(pr) {
    const row = { state: "OPEN", updated: Date.now(), ...pr };
    world.prs.set(row.number, row);
    return row;
  }

  const server = createServer(async (request, response) => {
    let text = "";
    for await (const chunk of request) text += chunk;
    try {
      refresh();
      const path = request.url.replace(/^\//, "");
      let status = 200, body;
      if (path === "gh") { const { args, stdin } = JSON.parse(text); const [ok, out, error] = gh(args, stdin); body = JSON.stringify({ ok, out, error }); }
      else if (path === "graphql") {
        const { query, variables } = JSON.parse(text);
        if (reviews.about(query)) {
          await reviews.state.hold;
          if (reviews.state.limited) { response.writeHead(403, { "content-type": "application/json", "retry-after": "1" }).end(JSON.stringify({ message: "API rate limit exceeded" })); return; }
        }
        const reply = reviews.graphql(query, variables);
        if (reply?.lost) { response.destroy(); return; }
        response.setHeader("x-oauth-scopes", "repo");
        body = JSON.stringify(reply ?? { data: graphql(query, variables) });
      }
      else {
        const reply = api(request.method, path, text ? JSON.parse(text) : undefined);
        status = reply.status;
        body = request.headers.accept?.includes("diff") && reply.diff ? reply.diff() : JSON.stringify(reply.body);
      }
      response.writeHead(status, { "content-type": "application/json" }).end(body);
    } catch (error) {
      console.error("fixture GitHub:", request.method, request.url, text.slice(0, 300), error.message);
      response.writeHead(500, { "content-type": "application/json" }).end(JSON.stringify({ message: error.message }));
    }
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const base = `http://127.0.0.1:${server.address().port}`;

  const bin = join(root, "gh-bin");
  mkdirSync(bin);
  writeFileSync(join(bin, "gh"), `#!${process.execPath}
let stdin = "";
if (process.argv.includes("--input") || process.argv.includes("--body-file")) for await (const chunk of process.stdin) stdin += chunk;
const reply = await (await fetch("${base}/gh", { method: "POST", body: JSON.stringify({ args: process.argv.slice(2), stdin }) })).json();
process.stdout.write(reply.out ?? "");
process.stderr.write(reply.error ?? "");
process.exitCode = reply.ok ? 0 : 1;
`);
  chmodSync(join(bin, "gh"), 0o700);
  writeFileSync(join(bin, "package.json"), '{"type":"module"}');

  return {
    world, work, add, git, url, checkout,
    /** How requests about reviews go: see `state` in github-reviews.mjs. */
    reviews: reviews.state,
    slowPushes: (on) => (on ? writeFileSync(slow, "") : rmSync(slow, { force: true })),
    head: (pr) => { refresh(); return head(pr); },
    /** For the engine: this GitHub instead of the real one, and no way out for anything else. */
    env: { PATH: `${bin}:${process.env.PATH}`, GH_TOKEN: "fixture", GITHUB_TOKEN: "fixture", ZUSE_GITHUB_API_URL: base, GIT_CONFIG_GLOBAL: gitconfig, GIT_CONFIG_SYSTEM: "/dev/null", GIT_SSH_COMMAND: ssh, HTTPS_PROXY: "http://127.0.0.1:9", https_proxy: "http://127.0.0.1:9", NO_PROXY: "127.0.0.1,localhost", no_proxy: "127.0.0.1,localhost" },
    /** Commit `files` on `branch`, made from `from`, and push it. */
    push(branch, from, message, files) {
      if (tryGit(work, "rev-parse", "--verify", `refs/heads/${branch}`) === null) git(work, "branch", branch, from);
      const dir = checkout(branch) ?? this.worktree(branch);
      for (const [path, content] of Object.entries(files)) { mkdirSync(join(dir, path, ".."), { recursive: true }); writeFileSync(join(dir, path), content); }
      git(dir, "add", "--all");
      git(dir, "commit", "--quiet", "-m", message);
      git(dir, "push", "--quiet", "-u", "origin", branch);
    },
    /** A checkout of `branch` for a chat to work in. */
    worktree(branch) {
      const dir = join(root, "worktrees", branch);
      git(work, "worktree", "add", "--quiet", dir, branch);
      return dir;
    },
    close: () => new Promise((resolve) => { server.closeAllConnections(); server.close(resolve); }),
  };
}
