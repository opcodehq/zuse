// The hosted app as people get it: the built page on its own origin, and a stand-in cloud behind it that answers over
// the real socket after `latency` ms there and back. Cloud computers `wake` ms after the first page asks for one.
import { createReadStream, existsSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { extname, join, normalize } from "node:path";
import { WebSocketServer } from "ws";

const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".png": "image/png", ".ttf": "font/ttf", ".woff2": "font/woff2", ".wasm": "application/wasm", ".wav": "audio/wav", ".json": "application/json" };
const ACCOUNT = "user_ada";
const ORG = "org_acme";
const DAY = 86_400_000;
const later = (ms, run) => setTimeout(run, ms);
const text = (id, role, value, at) => ({ id, role, parts: [{ kind: "text", id: "t", text: value }], createdAt: at, deviceId: "box", status: "complete" });

export async function startHosted(assets, { latency = 230, wake = 3000, chats = 8 } = {}) {
  const now = Date.now();
  const model = (id, label) => ({ id, label, reasoningLevels: ["low", "medium", "high"] });
  const offers = { offers: [{ id: "codex:c1", agent: "codex", name: "Codex", payer: { kind: "connection", connectionId: "c1" }, defaultModel: "gpt-5.5", models: [model("gpt-5.5", "GPT-5.5"), model("gpt-6.1-sol", "GPT-6.1 Sol")] }] };
  const world = { offers, latency, wake, signedIn: true, requests: [], sockets: 0, environments: 0, awake: new Set() };
  const rows = Array.from({ length: chats }, (_, i) => ({
    workspaceId: `ws${i + 1}`, chatId: `chat_c${i + 1}`, initialSessionId: `s${i + 1}`, title: `Chat number ${i + 1}`, projectId: i % 2 ? "p-api" : "p-storefront", branch: `branch-${i + 1}`,
    state: "paused", desiredState: "ready", statusCode: "", revision: 1, agent: "codex", createdAt: now - DAY, updatedAt: now - i * 60_000,
  }));
  const bound = extra => ({ accountId: ACCOUNT, organizationId: ORG, ...extra });
  const project = (id, slug) => ({ projectId: id, providerId: "boxd", repositoryIdentity: `github.com/${slug}`, repositoryUrl: `https://github.com/${slug}`, displayName: slug, defaultBranch: "main", canCreate: true, state: "ready" });
  const config = { harness: "codex", model: "gpt-5.5", reasoning: "high", modelOptions: {}, sandbox: "workspace-write" };
  const chatOf = n => ({ id: `s${n}`, deviceId: "box", title: `Chat number ${n}`, archived: false, cwd: "/home/user/work", createdAt: new Date(now - DAY).toISOString(), config });
  const messages = n => Array.from({ length: 12 }, (_, i) => text(`m${n}-${i}`, i % 2 ? "assistant" : "user", i % 2 ? `Reply ${i} of chat ${n}.\n\nThe total ignored discounts, so the sum was wrong. I fixed it and added a test.` : `Question ${i} of chat ${n}`, now - DAY + i * 1000));

  const account = () => (world.signedIn ? { user: { id: ACCOUNT, name: "Ada Lovelace", email: "ada@acme.dev" }, orgId: ORG } : { user: null });
  const records = [];
  let revision = 1;
  let changed = () => {};
  /** An awake computer runs what was sent to its chat, and the account's feed says so. */
  const run = n => {
    const due = records.filter(row => row.sessionId === `s${n}` && row.state === "accepted");
    if (!world.awake.has(n) || !due.length) return;
    for (const row of due) Object.assign(row, { state: "finished", startedAt: Date.now(), revision: ++revision });
    changed("task-command-queue");
  };
  /** One of the computer's own methods, as the gateway carries it. */
  const computer = (n, method) => {
    switch (method) {
      case "EngineInfo": return { ok: { deviceId: "box", workspaceScope: "local", capabilities: [] } };
      case "LocalDevice": return { ok: { deviceId: "box" } };
      case "WatchChats": return { item: [{ ...chatOf(n), threadId: `chat_c${n}` }, { ...chatOf(n), id: `chat_c${n}`, config: null }] };
      case "WatchSessions": return { item: [{ chatId: `s${n}`, status: "idle" }] };
      case "WatchDevices": return { item: [{ id: "box", name: "Cloud", platform: "linux", lastSeenAt: new Date().toISOString() }] };
      case "WatchSpaces": return { item: [] };
      case "WatchDocMessages": return { item: { reset: messages(n), contextUsage: null } };
      case "WatchQueue": return { item: { items: [], paused: false } };
      case "ListHarnesses": case "ListRepos": return { ok: [] };
      // Told when there is something to tell, and there never is.
      case "WatchCheckoutDiffs": case "WatchPullRequestLinks": case "WatchProjectCreations": return null;
      default: return { err: `${method} is not part of this stand-in` };
    }
  };
  const answer = (method, params, socket, id) => {
    const n = Number(/\d+$/.exec(params?.workspaceId ?? "")?.[0]);
    switch (method) {
      case "EngineInfo": case "LocalDevice": return { ok: { deviceId: "controller", workspaceScope: "local", capabilities: ["cloud-controller-v1"] } };
      case "CloudComputerControl": return { ok: [] };
      case "CloudAccountStatus": socket.accounts.push(id); return { item: account() };
      case "CloudAccountSignIn":
        world.askedToSignIn ||= !params?.code;
        if (!params?.code) return { ok: { url: "https://sign-in.invalid/", expiresAt: Date.now() + 60_000 } };
        world.signedIn = true;
        for (const watcher of socket.accounts) later(world.latency, () => socket.reply({ id: watcher, item: account() }));
        return { ok: account() };
      // The account's change feed: only a subscription that says whose it is gets one.
      case "CloudEvents":
        if (params?.expectedAccountId !== ACCOUNT || params?.expectedOrganizationId !== ORG) return { err: "Which account?" };
        socket.feeds.push(id);
        return { item: bound({ data: { type: "connected" } }) };
      case "CloudWorkspaceList": return { ok: bound({ data: { workspaces: [{ id: ORG, name: "Acme", role: "owner" }], available: true } }) };
      case "CloudWorkspaceInvitationsReceived": return { ok: bound({ data: { invitations: [] } }) };
      case "CloudWorkspaceTeam": return { ok: bound({ data: { role: "owner", members: [{ id: "m1", membershipId: "m1", userId: ACCOUNT, displayName: "Ada Lovelace", email: "ada@acme.dev", role: "owner", status: "active" }], invitations: [], defaults: { newChatSharing: "private", revision: 1 } } }) };
      case "CloudWorkspaces": return { ok: bound({ workspaces: rows }) };
      case "CloudWorkspace": return { ok: bound({ workspace: rows[n - 1] }) };
      case "CloudContext": return { ok: bound({ projects: [project("p-storefront", "acme/storefront"), project("p-api", "acme/api")], agentCatalog: { providers: [] }, providerOffers: {}, computerCapabilities: { defaultProvider: "boxd", providers: [], computerSizes: [] }, ...(params?.workspaceId ? { taskWorkspaceId: params.workspaceId, taskOffers: world.offers } : {}) }) };
      case "CloudHistory": return { ok: bound({ workspace: rows[n - 1], head: { workspaceId: `ws${n}`, sessionId: `s${n}`, chat: chatOf(n), conversations: [chatOf(n)], transcript: { reset: messages(n) }, queue: [], queuePaused: false, runtimeGeneration: 1, cursor: { epoch: "e", version: 1 } } }) };
      case "ReadMessages": return { ok: { records: records.filter(row => row.sessionId === params.sessionId && row.revision > Number(params.since ?? -1)), revision, more: false, settings: { sessionId: params.sessionId, revision: 1, settings: { ...config, plan: false } } } };
      case "SubmitMessage": {
        const { messageId, content } = params.submit;
        const row = { messageId, sessionId: params.sessionId, state: "accepted", attempt: 1, waitingForPerson: false, noticeOpen: false, canRetry: false, acceptedAt: Date.now(), origin: "app", intent: "run", input: content, revision: ++revision };
        records.push(row);
        later(3000, () => run(n));
        return { ok: { receipt: { messageId, state: row.state, attempt: 1, revision: row.revision } } };
      }
      case "CloudEnvironment": {
        world.environments++;
        socket.environments.set(id, n);
        if (world.awake.has(n)) return { item: { state: "ready", message: "" } };
        later(world.wake, () => { world.awake.add(n); later(1000, () => run(n)); socket.reply({ id, item: { state: "ready", message: "" } }); });
        return { item: { state: "reconnecting", message: "" } };
      }
      case "CloudRpc": { const reply = computer(n, params.method); return reply && { item: { id: params.requestId, ...reply } }; }
      case "WatchChats": case "WatchSessions": case "WatchSpaces": case "WatchDevices": return { item: [] };
      case "ListRepos": case "ListHarnesses": return { ok: [] };
      case "AuthStatus": return { ok: {} };
      case "ResolveAvatar": return { ok: null };
      case "WatchCheckoutDiffs": case "WatchPullRequestLinks": case "WatchProjectCreations":
        return { err: "This controller supports cloud conversations only. Choose a cloud project; local files, terminals and local agent commands are unavailable." };
      default: return { err: `${method} is not part of this stand-in` };
    }
  };

  const server = createServer((request, response) => {
    const path = new URL(request.url, "http://x").pathname;
    if (path === "/api/session/check") return void later(world.latency, () => { response.writeHead(200, { "content-type": "application/json" }); response.end(JSON.stringify({ controllerReady: true })); });
    if (path.startsWith("/api/")) { response.writeHead(404); return void response.end(); }
    const file = join(assets, normalize(path === "/" || path === "/app/" ? "/index.html" : path));
    if (!file.startsWith(assets) || !existsSync(file) || !statSync(file).isFile()) { response.writeHead(404); return void response.end(); }
    response.writeHead(200, { "content-type": TYPES[extname(file)] ?? "application/octet-stream", "cache-control": path.startsWith("/assets/") ? "public, max-age=31536000, immutable" : "no-cache" });
    createReadStream(file).pipe(response);
  });
  const sockets = new WebSocketServer({ noServer: true });
  server.on("upgrade", (request, socket, head) => later(world.latency, () => sockets.handleUpgrade(request, socket, head, client => {
    world.sockets++;
    client.environments = new Map();
    client.accounts = [];
    client.feeds = [];
    client.reply = frame => { if (client.readyState === 1) client.send(JSON.stringify(frame)); };
    client.on("message", raw => {
      const frame = JSON.parse(String(raw));
      if (frame.cancel) { client.environments.delete(frame.id); return; }
      world.requests.push({ at: Date.now(), method: frame.method, params: frame.params });
      const reply = answer(frame.method, frame.params, client, frame.id);
      if (reply) later(world.latency, () => client.reply({ id: frame.id, ...reply }));
    });
  })));
  changed = kind => { for (const client of sockets.clients) for (const id of client.feeds) client.reply({ id, item: bound({ data: { type: "events", events: [{ kind }], live: true, revokedWorkspaceIds: [] } }) }); };
  await new Promise(done => server.listen(0, "127.0.0.1", done));
  return {
    origin: `http://127.0.0.1:${server.address().port}`, world, rows,
    /** The network goes away for a moment. */
    drop: () => { for (const client of sockets.clients) client.terminate(); },
    /** Something of this kind changed in the account. */
    changed,
    /** The computers a page keeps awake right now. */
    watched: () => [...sockets.clients].flatMap(client => [...client.environments.values()]),
    close: () => { for (const client of sockets.clients) client.terminate(); return new Promise(done => server.close(done)); },
  };
}
