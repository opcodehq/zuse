// Local stand-ins for GitLab, Bitbucket Cloud, Gitea and Azure DevOps: each answers the REST requests the engine
// sends, in the shapes its public API documentation shows, and refuses any other token. GitLab also serves Git, so
// a branch really is published before a merge request opens. Nothing here reaches a real host.
import { execFileSync, spawn } from "node:child_process";
import { createServer } from "node:http";

export const TOKEN = "fixture-access-token";
const day = (days, hours = 0) => new Date(Date.now() - days * 86400e3 - hours * 3600e3).toISOString();
const json = (value, status = 200) => ({ status, body: JSON.stringify(value) });

/** `routes(request)` answers `{ status, body }`, or nothing for 404. */
async function serve(routes, other) {
  const requests = [];
  const server = createServer((req, res) => {
    const url = new URL(req.url, "http://fixture");
    if (other?.(req, res, url)) return;
    let body = "";
    req.on("data", (part) => (body += part));
    req.on("end", () => {
      const auth = req.headers.authorization ?? "";
      const secret = auth.startsWith("Basic ") ? Buffer.from(auth.slice(6), "base64").toString().split(":")[1] : auth.split(" ")[1];
      const request = { method: req.method, path: decodeURIComponent(url.pathname), query: url.searchParams, body: body ? JSON.parse(body) : null };
      requests.push(request);
      const answer = secret !== TOKEN ? json({ message: "401 Unauthorized" }, 401) : routes(request) ?? json({ message: "404 Not Found" }, 404);
      if (process.env.ZUSE_FIXTURE_LOG) console.log(answer.status, req.method, req.url);
      res.writeHead(answer.status, { "content-type": "application/json" }).end(answer.body);
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return { origin: `http://127.0.0.1:${server.address().port}`, requests, close: () => (server.closeAllConnections(), server.close()) };
}

/** Git over HTTP from `root`, through Git's own CGI program. */
function gitBackend(root) {
  const program = `${execFileSync("git", ["--exec-path"]).toString().trim()}/git-http-backend`;
  return (req, res, url) => {
    if (!url.pathname.includes(".git/")) return false;
    const child = spawn(program, {
      env: { PATH: process.env.PATH, GIT_PROJECT_ROOT: root, GIT_HTTP_EXPORT_ALL: "1", REMOTE_USER: "ana", PATH_INFO: decodeURIComponent(url.pathname), QUERY_STRING: url.search.slice(1), REQUEST_METHOD: req.method, CONTENT_TYPE: req.headers["content-type"] ?? "", HTTP_CONTENT_ENCODING: req.headers["content-encoding"] ?? "", GIT_PROTOCOL: req.headers["git-protocol"] ?? "" },
      stdio: ["pipe", "pipe", "ignore"],
    });
    req.pipe(child.stdin);
    const parts = [];
    child.stdout.on("data", (part) => parts.push(part));
    child.on("close", () => {
      const out = Buffer.concat(parts);
      const end = out.indexOf("\r\n\r\n");
      const headers = Object.fromEntries(out.subarray(0, end).toString().split("\r\n").map((line) => line.split(/:\s*/, 2)));
      const status = Number(headers.Status?.slice(0, 3) ?? 200);
      delete headers.Status;
      res.writeHead(status, headers).end(out.subarray(end + 4));
    });
    return true;
  };
}

const DIFF = "@@ -1,4 +1,10 @@\n+const cached = new Map<string, number>();\n+\n export function total(cart: Cart) {\n-  return cart.items.reduce((sum, item) => sum + item.price, 0);\n+  const known = cached.get(cart.id);\n+  if (known !== undefined) return known;\n+  const sum = cart.items.reduce((sum, item) => sum + item.price, 0);\n+  cached.set(cart.id, sum);\n+  return sum;\n }\n";
export const OLD_FILE = "export function total(cart: Cart) {\n  return cart.items.reduce((sum, item) => sum + item.price, 0);\n}\n";
export const NEW_FILE = "const cached = new Map<string, number>();\n\nexport function total(cart: Cart) {\n  const known = cached.get(cart.id);\n  if (known !== undefined) return known;\n  const sum = cart.items.reduce((sum, item) => sum + item.price, 0);\n  cached.set(cart.id, sum);\n  return sum;\n}\n";
const DESCRIPTION = "The cart total was summed again on every render.\n\n- Keep each cart's total until it changes\n- Clear it when an item is added or removed";

/** `heads()` gives the commit of each branch the host has. */
export function gitlab({ repositories, base, head, heads }) {
  const web = () => `${host.origin}/acme/shop/storefront`;
  const user = (username, id) => ({ id, username, name: username });
  const mr = (iid, title, branch, extra = {}) => ({
    id: iid, iid, project_id: 3, target_project_id: 3, source_project_id: 3, title, description: DESCRIPTION, state: "opened", draft: /^Draft:/.test(title), merged_at: null,
    source_branch: branch, target_branch: "main", sha: head, author: user("ana", 1), reviewers: [user("ben", 2)], has_conflicts: false, merge_status: "can_be_merged", detailed_merge_status: "ci_still_running",
    merge_when_pipeline_succeeds: false, diff_refs: { base_sha: base, head_sha: head, start_sha: base }, created_at: day(2), updated_at: day(0, 3), web_url: `${web()}/-/merge_requests/${iid}`,
    head_pipeline: { id: 90, project_id: 3, status: "running", web_url: `${web()}/-/pipelines/90` }, ...extra,
  });
  const requests = [];
  const project = { id: 3, path_with_namespace: "acme/shop/storefront", default_branch: "main", merge_method: "ff", squash_option: "default_on" };
  const note = (id, username, body, at, extra = {}) => ({ id, body, system: false, resolvable: false, author: user(username, 1), created_at: at, ...extra });
  const position = { position_type: "text", base_sha: base, head_sha: head, old_path: "src/cart.ts", new_path: "src/cart.ts", old_line: null, new_line: 5 };
  const discussions = [
    { id: "d1", individual_note: true, notes: [note(1, "ben", "Checkout feels instant on staging now.", day(1))] },
    { id: "d2", individual_note: false, notes: [
      note(2, "ben", "This never expires. A long session keeps every cart it has seen.", day(0, 5), { resolvable: true, resolved: false, position }),
      note(3, "ana", "Good point, I'll drop it when the cart closes.", day(0, 4), { resolvable: true, resolved: false }),
    ] },
  ];
  const routes = ({ method, path, query, body }) => {
    const at = path.replace("/api/v4", "");
    if (at === "/user") return json(user("ana", 1));
    if (path === "/api/graphql") return json({ data: { project: null } });
    if (at === "/projects/acme/shop/storefront") return json(project);
    const branch = /^\/projects\/acme\/shop\/storefront\/repository\/branches\/(.+)$/.exec(at)?.[1];
    if (branch) return heads()[branch] ? json({ name: branch, commit: { id: heads()[branch] } }) : null;
    const pipeline = /^\/projects\/3\/pipelines\/90\/(jobs|bridges)$/.exec(at)?.[1];
    const job = (id, name, stage, status, extra = {}) => ({ id, name, stage, status, allow_failure: false, web_url: `${web()}/-/jobs/${id}`, ...extra });
    if (pipeline === "bridges") return json([]);
    if (pipeline) return json([job(1, "build", "build", "success"), job(2, "unit tests", "test", "success"), job(3, "browser tests", "test", "running"), job(4, "lint", "test", "failed", { allow_failure: true })]);
    const rest = /^\/projects\/acme\/shop\/storefront\/merge_requests(?:\/(\d+)(\/.*)?)?$/.exec(at);
    if (!rest) return null;
    if (!rest[1]) {
      if (method === "POST") {
        const made = mr(43, body.title, body.source_branch, { description: body.description, sha: heads()[body.source_branch], head_pipeline: null, reviewers: [], detailed_merge_status: "draft_status" });
        requests.unshift(made);
        return json(made, 201);
      }
      return json(requests.filter((r) => !query.get("source_branch") || r.source_branch === query.get("source_branch")));
    }
    const found = requests.find((r) => r.iid === Number(rest[1]));
    if (!found) return null;
    const first = found.iid === 42;
    switch (rest[2]) {
      case undefined: return json(found);
      case "/approvals": return json({ approvals_left: first ? 1 : 0, approved_by: [] });
      case "/discussions": return json(first ? discussions : []);
      case "/diffs": return json([{ old_path: "src/cart.ts", new_path: "src/cart.ts", a_mode: "100644", b_mode: "100644", diff: DIFF }]);
      case "/commits": return json([{ id: found.sha, title: "Keep each cart's total", author_name: "Ana", created_at: day(1) }]);
      case "/notes": discussions.push({ id: "d3", individual_note: true, notes: [note(9, "ana", body.body, day(0))] }); return json(note(9, "ana", body.body, day(0)), 201);
      case "/merge": found.state = "merged"; found.merged_at = day(0); return json(found);
    }
    return null;
  };
  let host;
  return serve(routes, gitBackend(repositories)).then((server) => {
    host = server;
    requests.push(mr(42, "Keep each cart's total", "ana/cart-total"));
    return server;
  });
}

export function bitbucket({ base, head }) {
  const person = (nickname) => ({ uuid: `{${nickname}}`, nickname, display_name: nickname });
  const side = (name, hash) => ({ branch: { name }, commit: { hash: hash.slice(0, 12) }, repository: { full_name: "acme/storefront" } });
  const text = (raw) => ({ raw });
  const pr = {
    id: 118, title: "Keep each cart's total", description: DESCRIPTION, state: "OPEN", draft: false, author: person("ana"), source: side("ana/cart-total", head), destination: side("main", base),
    reviewers: [person("ben")], participants: [{ user: person("ben"), role: "REVIEWER", approved: true, state: "approved", participated_on: day(0, 6) }], created_on: day(2), updated_on: day(0, 3),
  };
  const at = "/2.0/repositories/acme/storefront";
  return serve(({ method, path, query }) => {
    if (path === "/2.0/user") return json(person("ana"));
    if (path === at) return json({ full_name: "acme/storefront", mainbranch: { name: "main" } });
    if (path === `${at}/pullrequests`) return json({ values: !query.get("q") || query.get("q").includes("ana/cart-total") ? [pr] : [] });
    if (path.startsWith(`${at}/commit/`)) return json({ hash: [base, head].find((hash) => hash.startsWith(path.split("/").pop())) });
    if (!path.startsWith(`${at}/pullrequests/118`)) return null;
    switch (path.slice(`${at}/pullrequests/118`.length)) {
      case "": return json(pr);
      case "/merge": if (method === "POST") pr.state = "MERGED"; return json(pr);
      case "/comments": return json({ values: [
        { id: 1, content: text("Checkout feels instant on staging now."), user: person("ben"), created_on: day(1) },
        { id: 2, content: text("This never expires. A long session keeps every cart it has seen."), user: person("ben"), created_on: day(0, 5), inline: { path: "src/cart.ts", from: null, to: 5 } },
        { id: 3, content: text("Good point, I'll drop it when the cart closes."), user: person("ana"), created_on: day(0, 4), parent: { id: 2 } },
      ] });
      case "/statuses": return json({ values: [
        { key: "build", name: "Pipeline #31 for ana/cart-total", state: "SUCCESSFUL", url: "https://bitbucket.org/acme/storefront/pipelines/results/31" },
        { key: "size", name: "Bundle size", state: "SUCCESSFUL", url: "https://ci.acme.dev/size/31" },
      ] });
      case "/diffstat": return json({ values: [{ status: "modified", lines_added: 8, lines_removed: 1, old: { path: "src/cart.ts" }, new: { path: "src/cart.ts" } }] });
      case "/conflicts": return json({ values: [] });
      case "/commits": return json({ values: [{ hash: head, message: "Keep each cart's total", date: day(1), author: { user: person("ana") } }] });
      case "/diff": return { status: 200, body: `diff --git a/src/cart.ts b/src/cart.ts\n--- a/src/cart.ts\n+++ b/src/cart.ts\n${DIFF}` };
    }
    return null;
  });
}

/** A Forgejo server's sign-in only: enough for the list of connected hosts. */
export const gitea = () => serve(({ path }) => (path === "/api/v1/user" ? json({ id: 1, login: "ana" }) : path === "/api/v1/version" ? json({ version: "12.0.1+gitea-1.22.0" }) : null));

export function azure({ base, head }) {
  const person = (name, id) => ({ id, displayName: name === "ana" ? "Ana Ruiz" : "Ben Cole", uniqueName: `${name}@acme.dev` });
  const pr = {
    pullRequestId: 205, title: "Keep each cart's total", description: DESCRIPTION, status: "active", isDraft: false, mergeStatus: "succeeded", createdBy: person("ana", "a"), creationDate: day(2),
    sourceRefName: "refs/heads/ana/cart-total", targetRefName: "refs/heads/main", lastMergeSourceCommit: { commitId: head }, lastMergeTargetCommit: { commitId: base },
    reviewers: [{ ...person("ben", "b"), vote: -5, isRequired: true }], repository: { id: "r", name: "web", project: { id: "p", name: "Storefront" } },
  };
  const said = (id, name, content, at) => ({ id, parentCommentId: id - 1, content, commentType: "text", author: person(name, name), publishedDate: at });
  const policy = (status, type, settings) => ({ status, configuration: { isEnabled: true, isBlocking: true, type: { id: type, displayName: "Build" }, settings } });
  const at = "/acme/Storefront/_apis/git/repositories/web";
  return serve(({ path }) => {
    if (path === "/acme/_apis/connectionData") return json({ authenticatedUser: { id: "a", providerDisplayName: "Ana Ruiz", properties: { Account: { $value: "ana@acme.dev" } } } });
    if (path === "/acme/Storefront/_apis/policy/evaluations") return json({ value: [
      policy("approved", "0609b952-1397-4640-95ec-e00a01b2c241", { displayName: "Build and test" }),
      policy("approved", "fa4e907d-c16b-4a4c-9dfa-4916e5d171ab", { allowSquash: true, allowNoFastForward: true }),
    ] });
    if (path === at) return json({ id: "r", name: "web", defaultBranch: "refs/heads/main" });
    if (path === `${at}/pullrequests`) return json({ value: [pr] });
    if (path === `${at}/blobs/${"1".repeat(40)}`) return { status: 200, body: OLD_FILE };
    if (path === `${at}/blobs/${"2".repeat(40)}`) return { status: 200, body: NEW_FILE };
    if (!path.startsWith(`${at}/pullrequests/205`)) return null;
    switch (path.slice(`${at}/pullrequests/205`.length)) {
      case "": return json(pr);
      case "/threads": return json({ value: [
        { id: 1, comments: [said(1, "ben", "Checkout feels instant on staging now.", day(1))] },
        { id: 2, status: "active", threadContext: { filePath: "/src/cart.ts", rightFileStart: { line: 5 }, rightFileEnd: { line: 5 } }, comments: [said(1, "ben", "This never expires. A long session keeps every cart it has seen.", day(0, 5)), said(2, "ana", "Good point, I'll drop it when the cart closes.", day(0, 4))] },
      ] });
      case "/iterations": return json({ value: [{ id: 1, sourceRefCommit: { commitId: head }, commonRefCommit: { commitId: base } }] });
      case "/iterations/1/changes": return json({ changeEntries: [{ changeType: "edit", item: { path: "/src/cart.ts", objectId: "2".repeat(40), originalObjectId: "1".repeat(40) } }] });
      case "/commits": return json({ value: [{ commitId: head, comment: "Keep each cart's total", author: { name: "Ana", date: day(1) } }] });
    }
    return null;
  });
}
