// A cloud chat over stand-in replies: the hosted page that starts and shows it, and (with #cloud=) the chat's own
// page as its computer serves it. `window.chat` changes what the stand-in answers and lists what was asked.
import { setHostedBrowser } from "@/core/auth";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { setState, state } from "@/core/store";
import { setView } from "@/core/view";
import { App } from "@/shell/App";
import "@/shell/shell.css";
import "@/shell/theme";
import "@/ui/primitives.css";
import "@/ui/tokens.css";
import { render } from "@solidjs/web";
import { flush } from "solid-js";
import { MESSAGES } from "@/features/connection/cloud";
import { publishAccount, reply, requests, world } from "./hosted-controller";

type Row = Record<string, unknown>;
const frame = location.hash.startsWith("#cloud=");
const levels = ["low", "medium", "high", "persistent"];
const tier = { id: "service_tier", label: "Speed", defaultChoice: "standard", choices: [{ id: "standard", label: "Standard" }, { id: "fast", label: "Fast" }] };
const codex = [{ id: "gpt-5.5", label: "GPT-5.5", reasoningLevels: levels, options: [tier] }, { id: "gpt-5.5-mini", label: "GPT-5.5 Mini", reasoningLevels: ["low", "medium"] }];
/** `?chatgpt`: two ChatGPT accounts whose models run on Zuse, next to the credit models. */
const chatgpt = new URLSearchParams(location.search).has("chatgpt");
const native = [{ id: "chatgpt/gpt-6-luna", label: "GPT-6 Luna", reasoningLevels: levels }];
const offers = chatgpt ? [
  { id: "codex:a", agent: "codex", name: "Codex", payer: { kind: "connection", connectionId: "connection_a", owner: "personal", label: "Work" }, models: native, defaultModel: "chatgpt/gpt-6-luna" },
  { id: "codex:b", agent: "codex", name: "Codex", payer: { kind: "connection", connectionId: "connection_b", owner: "personal", label: "Home" }, models: native, defaultModel: "chatgpt/gpt-6-luna" },
  { id: "zuse:credits", agent: "zuse", name: "Zuse", payer: { kind: "credits" }, models: [{ id: "managed/glm-5", label: "GLM 5", reasoningLevels: ["low", "high"] }], defaultModel: null },
] : [
  { id: "codex:c1", agent: "codex", name: "Codex", payer: { kind: "connection", connectionId: "c1", owner: "personal", label: "ada@acme.dev" }, models: codex, defaultModel: "gpt-5.5" },
  { id: "codex:c2", agent: "codex", name: "Codex", payer: { kind: "connection", connectionId: "c2", owner: "workspace", label: "Acme" }, models: codex, defaultModel: "gpt-5.5" },
  { id: "zuse:credits", agent: "zuse", name: "Zuse", payer: { kind: "credits" }, models: [{ id: "managed/glm-5", label: "GLM 5", reasoningLevels: ["low", "high"] }], defaultModel: null },
];
const machine = { id: "boxd", configured: true, managedBaseReady: true, preservesDisk: true, commandAdmissionVersion: 2, sizes: [{ id: "default", label: "Standard" }] };
const sizes = [{ id: "default", label: "Standard · 4 vCPU · 16 GB", vcpus: 4, memoryMib: 16384, machineRate: 4, available: true, requiresPlan: null }, { id: "large", label: "Large · 8 vCPU · 32 GB", vcpus: 8, memoryMib: 32768, machineRate: 8, available: true, requiresPlan: null }];

Object.assign(world, { signedIn: true, org: "org_acme", subscribed: true, github: true, projects: ["acme/storefront", "acme/api"], workspaces: [{ id: "org_acme", name: "Acme", role: "owner" }] });
const ACCOUNT = "user_ada";
const row = (change: Row = {}) => ({ workspaceId: "ws1", chatId: "chat_c1", initialSessionId: "chat1", branch: "fix-cart", state: "provisioning", desiredState: "ready", statusCode: "", revision: 1, title: "Fix the cart total", projectId: "p-acme-storefront", createdAt: Date.now(), updatedAt: Date.now(), ...change });
const sharing = { workspaceId: "ws1", revision: 1, audience: "private", permission: "view", canManage: true, yourPermission: "edit", workspaceName: "Acme", creator: { membershipId: "m1", displayName: "Ada Lovelace", email: "ada@acme.dev" }, grants: [{ membershipId: "m2", displayName: "Grace Hopper", email: "grace@acme.dev", permission: "view" }], candidates: [{ membershipId: "m3", displayName: "Alan Turing", email: "alan@acme.dev" }] };
const server = { commands: { pending: [] as Row[], results: [] as { id: string; computer: string; command: string; state: string; result: Row }[] }, holdUploads: true, holdStop: false, status: row(), revision: 1, messages: [] as Row[], held: null as string | null, kept: null as string | null, refuse: null as Row | null, gone: null as Row | null, hang: false, settings: { sessionId: "chat1", revision: 1, settings: { harness: "codex", model: "gpt-5.5", reasoning: "high", modelOptions: {}, sandbox: "workspace-write", plan: false } }, fail: {} as Record<string, string | undefined>, create: null as string | null, sharing, queue: { items: [] as Row[], queuePaused: false, queueError: null as string | null } };
if (chatgpt) Object.assign(server.settings, { account: "connection_a", settings: { ...server.settings.settings, harness: "zuse", model: "chatgpt/gpt-6-luna" } });
const bound = (extra: Row) => ({ accountId: ACCOUNT, organizationId: "org_acme", ...extra });
/** Writes a record the way the server does: every change gets the next revision. */
const stored = new Map<string, string>();
const pieces = new Map<string, Row[]>();
function put(messageId: unknown, change: Row) {
  const old = server.messages.find(item => item.messageId === messageId);
  const next = { messageId, sessionId: "chat1", attempt: 1, waitingForPerson: false, noticeOpen: false, canRetry: false, acceptedAt: Date.now(), origin: "app", intent: "run", ...old, ...change, revision: ++server.revision };
  server.messages = [...server.messages.filter(item => item !== old), next];
  return next;
}
const receipt = ({ messageId, state, heldReason, attempt, revision }: Row) => ({ messageId, state, heldReason, attempt, revision });
world.extra = {
  [M.CLOUD_CONTEXT]: (params: Row) => bound({
    projects: ["acme/storefront", "acme/api"].map(slug => ({ projectId: `p-${slug.replace("/", "-")}`, providerId: "boxd", displayName: slug, defaultBranch: "main", canCreate: true })),
    agentCatalog: { providers: [] }, providerOffers: { boxd: { offers } }, computerCapabilities: { defaultProvider: "boxd", providers: [machine], computerSizes: sizes },
    commandAdmissionVersion: 2, launchAttachmentHoldVersion: 1, launchAttachmentLimit: 8, agentConnections: [],
    ...(params.workspaceId ? { taskWorkspaceId: params.workspaceId, taskOffers: { offers } } : {}),
  }),
  [M.CLOUD_CREATE]: () => { if (server.create) throw new Error(server.create); world.chats = [server.status]; return bound({ workspace: server.status }); },
  [M.CLOUD_WORKSPACES]: () => bound({ workspaces: world.chats }),
  [M.CLOUD_WORKSPACE]: () => bound({ workspace: server.status }),
  [M.CLOUD_HISTORY]: () => bound({ commandAdmissions: [] }),
  [MESSAGES.submit]: async (params: Row) => {
    const { messageId, content, settings, intent } = params.submit as { messageId: string; content: Row; settings: Row | null; intent: string };
    if (server.hang) await new Promise(() => {});
    if (server.refuse) return { refusal: server.refuse };
    const known = server.messages.find(item => item.messageId === messageId);
    if (known) return { receipt: receipt(known) };
    if (settings && !server.kept) server.settings = { ...server.settings, revision: ++server.revision, settings: settings as typeof server.settings.settings };
    const state = server.held ? { state: "held", heldReason: server.held } : intent === "queue" ? { state: "held", intent: "queue", heldReason: "turn-running", position: 1 } : { state: "accepted" };
    return { receipt: receipt(put(messageId, { ...state, input: content, ...(server.kept ? { settingsKept: server.kept } : {}) })) };
  },
  [MESSAGES.act]: (params: Row) => {
    const { verb, content } = params.act as { verb: string; content?: Row };
    return { receipt: receipt(put(params.messageId, verb === "cancel" ? { state: "cancelled" } : verb === "retry" ? { state: "started", noticeOpen: false, canRetry: false, attempt: 5 } : verb === "dismiss" ? { noticeOpen: false } : verb === "edit" ? { input: content } : {})) };
  },
  [MESSAGES.read]: (params: Row) => server.gone ? { refusal: server.gone } : ({ records: server.messages.filter(item => Number(item.revision) > Number(params.since ?? -1)), revision: server.revision, more: false, settings: server.settings }),
  [M.CLOUD_TASK_COMMAND]: async (params: Row) => {
    const { action, commandId } = params.request as { action: Row; commandId: string };
    while (action.type === "submit" && server.holdStop) await new Promise(done => setTimeout(done, 50));
    if (action.type === "pause-queue") { server.queue.queuePaused = false; publishQueue(); }
    return bound({ data: { commandId, durablyAdmitted: true } });
  },
  [M.CLOUD_TASK_ASSET]: async (params: Row) => {
    const inner = params.params as Row;
    while (server.holdUploads) await new Promise(done => setTimeout(done, 50));
    if (params.method === "UploadChunk") { pieces.set(String(inner.uploadId), [...(pieces.get(String(inner.uploadId)) ?? []), inner]); return bound({ data: {} }); }
    const create = requests.filter(item => item.method === M.CLOUD_CREATE).at(-1)?.params as { pendingAttachments: Row[] } | undefined;
    const file = create?.pendingAttachments.find(item => item.uploadId === inner.uploadId);
    if (file) return bound({ data: { asset: { assetId: "a1", sizeBytes: file.sizeBytes, sha256: file.sha256 } } });
    // A file of a message in an open chat: the asset says what arrived.
    const bytes = Uint8Array.from(atob(pieces.get(String(inner.uploadId))!.sort((a, b) => Number(a.seq) - Number(b.seq)).map(piece => String(piece.data)).join("")), char => char.charCodeAt(0));
    const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
    return bound({ data: { asset: { assetId: `asset-${String(inner.uploadId)}`, mimeType: "image/png", originalName: inner.fileName, sizeBytes: bytes.length, sha256: btoa(String.fromCharCode(...hash)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "") } } });
  },
  [M.CLOUD_COMPUTER_CONTROL]: (params: Row) => {
    if (params.action === "decide") { server.commands.pending = []; server.commands.results = [{ id: "run1", computer: "Ada's Mac", command: "make test", state: "running", result: { status: "Running", output: "ok 1" } }]; }
    if (params.action === "cancel") server.commands.results = server.commands.results.map(run => ({ ...run, state: "cancelled" }));
    return params.action === "pending" ? server.commands.pending : params.action === "results" ? server.commands.results : [];
  },
  [M.CLOUD_CHAT_SHARING]: () => bound({ data: server.sharing }),
  [M.CLOUD_CHAT_SHARING_UPDATE]: (params: Row) => {
    const people = [...server.sharing.grants, ...server.sharing.candidates];
    server.sharing = { ...server.sharing, revision: server.sharing.revision + 1, audience: String(params.audience), permission: String(params.permission), grants: (params.grants as Row[]).map(grant => ({ ...people.find(person => person.membershipId === grant.membershipId)!, permission: String(grant.permission) })) };
    return bound({ data: server.sharing });
  },
  // The computer's own methods, as the chat's page asks for them.
  [M.QUEUE_COMMAND]: () => ({ commandId: "c", revision: 1, durablyAdmitted: true }),
  [M.QUEUE_MESSAGE]: () => ({ commandId: "c", revision: 1, durablyAdmitted: true }),
  [M.UPLOAD_CHUNK]: (params: Row) => { stored.set(String(params.uploadId).slice(0, 8), String(params.data)); return {}; },
  [M.UPLOAD_COMMIT]: (params: Row) => ({ path: `/data/uploads/${String(params.uploadId).slice(0, 8)}-${String(params.fileName)}` }),
  // Every file of these tests is one chunk.
  [M.READ_ATTACHMENT_CHUNK]: (params: Row) => {
    const data = stored.get(String(params.path).split("/").pop()!.split("-")[0]!) ?? "";
    return { data, nextOffset: atob(data).length, done: true };
  },
  [M.REMOVE_QUEUED_MESSAGE]: () => ({}), [M.MOVE_QUEUED_MESSAGE]: () => ({}), [M.STEER_QUEUED_MESSAGE_NOW]: () => ({ sent: true }), [M.SEND_QUEUED_MESSAGE_NOW]: () => ({ sent: true }),
  [M.FINISH_QUEUED_MESSAGE_EDIT]: () => ({ outcome: "committed" }),
};
const call = async (method: string, params: unknown) => {
  if (server.fail[method]) { requests.push({ method, params: params as Row }); throw new Error(server.fail[method]); }
  return structuredClone(await reply(method, structuredClone(params)));
};
const watches = new Map<string, (value: unknown) => void>();
const subscribe = (method: string, _: unknown, onItem: (value: unknown) => void) => { watches.set(method, onItem); queueMicrotask(() => { if (method === M.WATCH_QUEUE) publishQueue(); if (method === M.WATCH_DOC_MESSAGES) publishTranscript(); }); return { cancel: () => {} }; };
Object.assign(rpc, { call, subscribe });
function publishQueue() { watches.get(M.WATCH_QUEUE)?.(structuredClone(server.queue)); flush(); }
// A test that reloads the page leaves the chat it had here.
let transcript: Row = JSON.parse(sessionStorage.getItem("transcript") ?? "{}");
function publishTranscript(change: Row = {}) {
  const text = (id: string, role: string, value: string) => ({ id, role, parts: [{ kind: "text", id: "t", text: value }], createdAt: Date.now(), deviceId: "box", status: "complete" });
  transcript = { reset: [text("m1", "user", "Fix the cart total"), text("m2", "assistant", "The total ignored discounts. I fixed the sum and added a test.")], contextUsage: null, ...transcript, ...change };
  watches.get(M.WATCH_DOC_MESSAGES)?.(structuredClone(transcript)); flush();
}

setHostedBrowser(!frame);
publishAccount();
setState(draft => {
  draft.connection = { kind: "connected" }; draft.workspaceSynced = true;
  if (!frame) return;
  draft.localDeviceId = "box";
  draft.devices = { box: { id: "box", name: "Cloud", platform: "linux", lastSeenAt: new Date().toISOString() } };
  draft.chats = { chat1: { id: "chat1", deviceId: "box", title: "Fix the cart total", archived: false, cwd: "/home/user/storefront", createdAt: new Date().toISOString(), config: { harness: "codex", model: "gpt-5.5", reasoning: "high", modelOptions: {}, sandbox: "workspace-write" } } };
});
if (frame) setView(draft => { draft.selectedChatId = "chat1"; draft.route = { kind: "chat" }; });
flush();
Object.assign(window, { chat: {
  account: () => (state.account as { user?: { id?: string } } | null)?.user?.id,
  server, requests, row, publishQueue, transcript: publishTranscript, put,
  /** Every message ran to its end. */
  settle: () => { for (const item of server.messages) if (item.state !== "finished" && item.state !== "cancelled") put(item.messageId, { state: "finished", noticeOpen: false, canRetry: false }); },
  asked: (method: string) => requests.filter(item => item.method === method).map(item => item.params),
  live: (on: boolean) => { setState(draft => { draft.sessions = { chat1: { chatId: "chat1", status: on ? "working" : "idle" } }; }); flush(); },
  connected: (on: boolean) => { setState(draft => { draft.connection = on ? { kind: "connected" } : { kind: "reconnecting", attempt: 0, message: "" }; }); flush(); },
  chats: (rows: Row[]) => { world.chats = rows; },
  org: (org: string | null) => { world.org = org; publishAccount(); },
} });
render(() => <App />, document.getElementById("root")!);
