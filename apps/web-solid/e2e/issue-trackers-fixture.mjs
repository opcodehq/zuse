// A local account and plugin service holding fake Linear and Jira accounts, for engine runs against
// 127.0.0.1. Tool names, arguments and payloads follow the trackers' published servers. It records every
// comment and status move, and shows them at /record.
import { createServer } from "node:http";

export const USER = { id: "user_fixture", email: "sam@example.test", name: "Sam Reyes" };
const personal = `personal:${USER.id}`;
const TRACKERS = {
  linear: {
    id: "linear", name: "Linear", description: "Find and update issues, projects, and documents.", domain: "linear.app",
    tools: { list_issues: ["assignee", "label", "state", "team", "updatedAt", "limit", "cursor", "orderBy"], get_issue: ["id"], list_comments: ["issueId"], save_comment: ["issueId", "body"], save_issue: ["id", "state"] },
  },
  jira: {
    id: "jira", name: "Jira", description: "Track issues and projects in Jira Cloud.", domain: "atlassian.net",
    tools: { getAccessibleAtlassianResources: [], searchJiraIssuesUsingJql: ["cloudId", "jql", "maxResults", "nextPageToken", "fields"], getJiraIssue: ["cloudId", "issueIdOrKey", "fields"], addCommentToJiraIssue: ["cloudId", "issueIdOrKey", "commentBody"], getTransitionsForJiraIssue: ["cloudId", "issueIdOrKey"], transitionJiraIssue: ["cloudId", "issueIdOrKey", "transition"] },
  },
};
const STATUSES = ["To Do", "In Progress", "In Review"];
const doc = (text) => ({ type: "doc", version: 1, content: text.split("\n\n").map((part) => ({ type: "paragraph", content: [{ type: "text", text: part }] })) });
const jiraIssue = (issue, whole) => ({
  id: issue.key, key: issue.key, self: `https://api.atlassian.com/ex/jira/site-1/rest/api/3/issue/${issue.key}`,
  fields: {
    summary: issue.title, labels: issue.labels, status: { name: issue.status },
    ...(whole && {
      description: doc(issue.description),
      comment: { comments: issue.comments.map((row, id) => ({ id: String(id), author: { displayName: row.author }, created: row.at, body: doc(row.body) })) },
      issuelinks: (issue.links ?? []).map(([outward, key, summary]) => ({ type: { outward }, outwardIssue: { key, fields: { summary } } })),
    }),
  },
});
const linearIssue = (issue) => ({ id: issue.key, title: issue.title, description: issue.description, status: issue.status, labels: issue.labels, url: `https://linear.app/acme/issue/${issue.key}`, attachments: (issue.links ?? []).map(([title, url]) => ({ title, url })) });

/** `issues` holds `{ linear: [], jira: [] }`; change it while the engine runs. */
export async function startTrackers(issues) {
  const connected = new Set();
  let attempt = null;
  const find = (tracker, key) => { const found = issues[tracker].find((row) => row.key === key); if (!found) throw new Error("Issue does not exist or you do not have permission to see it."); return found; };
  const comment = (issue, body) => { issue.comments.push({ author: USER.name, at: new Date().toISOString(), body }); return { id: String(issue.comments.length) }; };
  const calls = {
    getAccessibleAtlassianResources: () => [{ id: "site-1", url: "https://acme.atlassian.net", name: "acme", scopes: ["read:jira-work", "write:jira-work"] }],
    searchJiraIssuesUsingJql: ({ jql }) => {
      const listed = (field) => jql.match(new RegExp(`${field} in \\(([^)]*)\\)`))?.[1].match(/"([^"]*)"/g)?.map((value) => value.slice(1, -1).toLowerCase());
      const [projects, labels, statuses] = ["project", "labels", "status"].map(listed);
      const rows = issues.jira.filter((row) => (!jql.includes("currentUser()") || row.mine) && (!projects || projects.includes(row.key.split("-")[0].toLowerCase())) && (!labels || row.labels.some((label) => labels.includes(label.toLowerCase()))) && (!statuses || statuses.includes(row.status.toLowerCase())));
      return { isLast: true, issues: rows.map((row) => jiraIssue(row, false)) };
    },
    getJiraIssue: ({ issueIdOrKey }) => jiraIssue(find("jira", issueIdOrKey), true),
    addCommentToJiraIssue: ({ issueIdOrKey, commentBody }) => comment(find("jira", issueIdOrKey), commentBody),
    getTransitionsForJiraIssue: () => ({ transitions: STATUSES.map((name, at) => ({ id: String(at + 1), name, to: { name } })) }),
    transitionJiraIssue: ({ issueIdOrKey, transition }) => { find("jira", issueIdOrKey).status = STATUSES[Number(transition.id) - 1]; return { ok: true }; },
    list_issues: ({ assignee, label, state, team }) => ({ hasNextPage: false, issues: issues.linear.filter((row) => (assignee !== "me" || row.mine) && (!label || row.labels.includes(label)) && (!state || row.status === state) && (!team || row.key.startsWith(`${team}-`))).map(linearIssue) }),
    get_issue: ({ id }) => linearIssue(find("linear", id)),
    list_comments: ({ issueId }) => ({ comments: find("linear", issueId).comments.map((row, id) => ({ id: String(id), body: row.body, author: { name: row.author }, createdAt: row.at })) }),
    save_comment: ({ issueId, body }) => comment(find("linear", issueId), body),
    save_issue: ({ id, state }) => { find("linear", id).status = state; return { id }; },
  };
  const tools = (request) => {
    if (request.action === "list") return [...connected].map((id) => ({ connectionId: `conn-${id}`, pluginId: id, label: TRACKERS[id].name, owner: "personal" }));
    if (request.action === "search") {
      const id = Object.keys(TRACKERS).find((key) => connected.has(key) && request.query.toLowerCase().includes(key));
      return id ? Object.keys(TRACKERS[id].tools).map((tool) => ({ address: `tools.${id}.user.conn-${id}.${tool}`, description: tool })) : [];
    }
    const [, id] = request.address.split(".");
    const tool = request.address.split(".").at(-1);
    if (request.action === "schema") return { name: tool, inputSchema: { type: "object", properties: Object.fromEntries(TRACKERS[id].tools[tool].map((name) => [name, { type: name === "transition" ? "object" : "string" }])) } };
    try { return { content: [{ type: "text", text: JSON.stringify(calls[tool](request.arguments)) }] }; } catch (error) { return { isError: true, content: [{ type: "text", text: error.message }] }; }
  };
  const attemptReply = () => ({ kind: "attempt", id: attempt.id, connectionId: `conn-${attempt.plugin}`, state: attempt.state, authorizationUrl: "https://auth.example.test/authorize", expiresAt: Date.now() + 600_000, pluginId: attempt.plugin });
  const plugins = (request) => {
    if (request.action === "connect") { attempt = { id: request.requestId, plugin: request.pluginId, state: "pending" }; return attemptReply(); }
    if (request.action === "poll") return attemptReply();
    return {
      kind: "snapshot", canManage: true, tenantId: personal, tenants: [{ id: personal, kind: "personal", name: "Personal" }], endpoint: "https://mcp.example.test",
      catalog: Object.values(TRACKERS).map(({ tools: _, ...row }) => ({ ...row, category: "productivity", featured: true })),
      connections: [...connected].map((id) => ({ id: `conn-${id}`, pluginId: id, label: TRACKERS[id].name, owner: "user", state: "connected", createdAt: Date.now(), enabled: true })),
    };
  };
  const part = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const signIn = () => ({ access_token: `${part({ alg: "none" })}.${part({ sub: USER.id, exp: Math.floor(Date.now() / 1000) + 3600 })}.fixture`, refresh_token: "fixture-refresh", user: { id: USER.id, email: USER.email, first_name: "Sam", last_name: "Reyes" } });
  const escape = (text) => text.replace(/[&<]/g, (char) => (char === "&" ? "&amp;" : "&lt;"));
  const record = () => `<!doctype html><title>Fixture tracker record</title><body style="font:14px system-ui;margin:40px;max-width:900px"><h1 style="font-size:20px">Fixture tracker record</h1>${Object.entries(issues).flatMap(([id, rows]) => rows.filter((row) => row.comments.some((entry) => entry.author === USER.name)).map((row) => `<h2 style="font-size:16px;margin-top:32px">${TRACKERS[id].name} · ${row.key} ${escape(row.title)}</h2><p>Status: ${row.status}</p>${row.comments.map((entry) => `<p><b>${entry.author}</b> ${entry.at}<br><span style="white-space:pre-wrap">${escape(entry.body)}</span></p>`).join("")}`)).join("")}`;
  const server = createServer(async (request, response) => {
    let body = "";
    for await (const chunk of request) body += chunk;
    const path = request.url.split("?")[0];
    const reply = (value, status = 200) => { response.writeHead(status, { "content-type": "application/json" }); response.end(JSON.stringify(value)); };
    if (path === "/record") { response.writeHead(200, { "content-type": "text/html; charset=utf-8" }); return response.end(record()); }
    if (path === "/user_management/authenticate") return reply(signIn());
    if (path === "/v1/organizations") return reply([]);
    if (path === "/v1/plugins") return reply(plugins(JSON.parse(body)));
    if (path === "/v1/plugins/tools") return reply(tools(JSON.parse(body)));
    return reply({ error: "not_found" }, 404);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const origin = `http://127.0.0.1:${server.address().port}`;
  return {
    origin,
    issues,
    /** What the person does in the tracker's own sign-in page. */
    finishSignIn() { attempt.state = "connected"; connected.add(attempt.plugin); },
    connect(id) { connected.add(id); },
    env: { ZUSE_API_URL: origin, ZUSE_CLOUD_API_URL: origin, ZUSE_LOCAL_DIRECTORY_ORIGIN: origin, ZUSE_ALLOW_LOOPBACK_ACCOUNT_HTTP: "1" },
    close: () => new Promise((resolve) => { server.closeAllConnections(); server.close(resolve); }),
  };
}
