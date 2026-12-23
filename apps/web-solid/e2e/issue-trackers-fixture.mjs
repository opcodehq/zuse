// A local account and plugin service holding fake Linear and Jira accounts, for engine runs against
// 127.0.0.1. Linear's tools take the arguments a current Linear MCP server declares and refuse others. Jira's
// names are the ones Atlassian lists; it doesn't publish their arguments, so those follow its REST reference.
import { createServer } from "node:http";

export const USER = { id: "user_fixture", email: "sam@example.test", name: "Sam Reyes" };
const personal = `personal:${USER.id}`;
const TRACKERS = {
  linear: {
    id: "linear", name: "Linear", description: "Find and update issues, projects, and documents.", domain: "linear.app",
    tools: {
      ListIssues: { view: "object!", filter: "object", select: "object", limit: "integer", skip: "integer", orderBy: "string", orderDirection: "string", archiveMode: "string" },
      RetrieveEntities: { entities: "array!", selectByType: "object" },
      PostComment: { body: "string!", target: "object!", addToReview: "boolean" },
      UpdateIssue: { issue: "object!", state: "object", title: "string" },
    },
  },
  jira: {
    id: "jira", name: "Jira", description: "Track issues and projects in Jira Cloud.", domain: "atlassian.net",
    tools: {
      getAccessibleAtlassianResources: {},
      searchJiraIssuesUsingJql: { cloudId: "string!", jql: "string!", maxResults: "integer", nextPageToken: "string", fields: "array" },
      getJiraIssue: { cloudId: "string!", issueIdOrKey: "string!", fields: "array" },
      addOrEditJiraIssueComment: { cloudId: "string!", issueIdOrKey: "string!", commentBody: "string!" },
      listJiraIssueTransitions: { cloudId: "string!", issueIdOrKey: "string!" },
      transitionJiraIssue: { cloudId: "string!", issueIdOrKey: "string!", transition: "object!" },
    },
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
const uuid = (issue) => `00000000-0000-4000-8000-${issue.key.split("-")[1].padStart(12, "0")}`;
const LINEAR_FIELDS = {
  identifier: (issue) => issue.key, title: (issue) => issue.title, status: (issue) => issue.status, description: (issue) => issue.description,
  url: (issue) => `https://linear.app/acme/issue/${issue.key}`, updatedAt: () => new Date().toISOString(),
  labels: (issue) => issue.labels.map((name) => ({ id: name, name })),
  attachments: (issue) => (issue.links ?? []).map(([title, url]) => ({ id: url, title, url })),
  relations: () => [],
  comments: (issue) => issue.comments.map((row, id) => ({ id: String(id), body: row.body, author: { id: row.author, name: row.author }, createdAt: row.at })),
};
const linearIssue = (issue, select) => Object.fromEntries([["id", uuid(issue)], ...Object.keys(select).map((name) => { if (!LINEAR_FIELDS[name]) throw new Error(`Unknown field ${name} on Issue`); return [name, LINEAR_FIELDS[name](issue)]; })]);
/** What a server says about arguments its schema doesn't allow. */
function check(schema, given) {
  for (const [name, value] of Object.entries(given)) {
    if (!schema[name]) throw new Error(`Unrecognized key: ${name}`);
    const kind = Array.isArray(value) ? "array" : Number.isInteger(value) ? "integer" : typeof value;
    if (schema[name].replace("!", "") !== kind) throw new Error(`Expected ${schema[name]} for ${name}`);
  }
  for (const [name, kind] of Object.entries(schema)) if (kind.endsWith("!") && !(name in given)) throw new Error(`Missing ${name}`);
}

/** `issues` holds `{ linear: [], jira: [] }`; change it while the engine runs. */
export async function startTrackers(issues) {
  const connected = new Set();
  let attempt = null;
  let signedOut = null;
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
    addOrEditJiraIssueComment: ({ issueIdOrKey, commentBody }) => comment(find("jira", issueIdOrKey), commentBody),
    listJiraIssueTransitions: ({ issueIdOrKey }) => ({ transitions: STATUSES.map((name, at) => ({ id: String(at + 1), name, to: { name } })).filter((row) => row.name !== find("jira", issueIdOrKey).status) }),
    transitionJiraIssue: ({ issueIdOrKey, transition }) => { find("jira", issueIdOrKey).status = STATUSES[Number(transition.id) - 1]; return { ok: true }; },
    ListIssues: ({ filter, select }) => ({
      issues: issues.linear.filter((row) => Object.entries(filter).every(([name, rule]) => {
        if (name === "assignee") return rule.$is === "current" && row.mine;
        if (name === "labels") return rule.$any.some((label) => row.labels.includes(label));
        if (name === "status") return rule.$is.includes(row.status);
        if (name === "statusType") return true;
        throw new Error(`Unknown filter ${name}`);
      })).map((row) => linearIssue(row, select)),
      page: { hasMore: false },
    }),
    RetrieveEntities: ({ entities: [{ id }], selectByType }) => ({ entities: [linearIssue(issues.linear.find((row) => row.key === id || uuid(row) === id) ?? find("linear", id), selectByType.Issue)] }),
    PostComment: ({ target, body }) => comment(issues.linear.find((row) => uuid(row) === target.id), body),
    UpdateIssue: ({ issue, state }) => { issues.linear.find((row) => uuid(row) === issue.id).status = state.name; return { ok: true }; },
  };
  const tools = (request) => {
    if (request.action === "list") return [...connected].map((id) => ({ connectionId: `conn-${id}`, pluginId: id, label: TRACKERS[id].name, owner: "personal" }));
    if (request.action === "search") {
      const id = Object.keys(TRACKERS).find((key) => connected.has(key) && request.query.toLowerCase().includes(key));
      return id ? Object.keys(TRACKERS[id].tools).map((tool) => ({ address: `tools.${id}.user.conn-${id}.${tool}`, description: tool })) : [];
    }
    const [, id] = request.address.split(".");
    const tool = request.address.split(".").at(-1);
    const schema = TRACKERS[id].tools[tool];
    if (request.action === "schema") return { name: tool, inputSchema: { type: "object", properties: Object.fromEntries(Object.entries(schema).map(([name, type]) => [name, { type: type.replace("!", "") }])), required: Object.keys(schema).filter((name) => schema[name].endsWith("!")), additionalProperties: false } };
    if (signedOut === id) return null;
    try { check(schema, request.arguments); return { content: [{ type: "text", text: JSON.stringify(calls[tool](request.arguments)) }] }; } catch (error) { return { isError: true, content: [{ type: "text", text: error.message }] }; }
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
  const server = createServer(async (request, response) => {
    let body = "";
    for await (const chunk of request) body += chunk;
    const path = request.url.split("?")[0];
    const reply = (value, status = 200) => { response.writeHead(status, { "content-type": "application/json" }); response.end(JSON.stringify(value)); };
    if (path === "/user_management/authenticate") return reply(signIn());
    if (path === "/v1/organizations") return reply([]);
    if (path === "/v1/plugins") return reply(plugins(JSON.parse(body)));
    if (path === "/v1/plugins/tools") { const result = tools(JSON.parse(body)); return result ? reply(result) : reply({ error: "plugin_needs_auth" }, 409); }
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
    /** The tracker stops accepting the connection until it is signed in again. */
    signOut(id) { signedOut = id; },
    signIn() { signedOut = null; },
    env: { ZUSE_API_URL: origin, ZUSE_CLOUD_API_URL: origin, ZUSE_LOCAL_DIRECTORY_ORIGIN: origin, ZUSE_ALLOW_LOOPBACK_ACCOUNT_HTTP: "1" },
    close: () => new Promise((resolve) => { server.closeAllConnections(); server.close(resolve); }),
  };
}
