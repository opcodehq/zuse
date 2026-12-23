// A cloud chat over stand-in replies: the hosted page that starts and shows it, and (with #cloud=) the chat's own
// page as its computer serves it. `window.chat` changes what the stand-in answers and lists what was asked.
import { setHostedBrowser } from "@/core/auth";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { setState } from "@/core/store";
import { setView } from "@/core/view";
import { App } from "@/shell/App";
import "@/shell/shell.css";
import "@/shell/theme";
import "@/ui/primitives.css";
import "@/ui/tokens.css";
import { render } from "@solidjs/web";
import { flush } from "solid-js";
import { publishAccount, reply, requests, world } from "./hosted-controller";

type Row = Record<string, unknown>;
const frame = location.hash.startsWith("#cloud=");
const levels = ["low", "medium", "high", "persistent"];
const tier = { id: "service_tier", label: "Speed", defaultChoice: "standard", choices: [{ id: "standard", label: "Standard" }, { id: "fast", label: "Fast" }] };
const codex = [{ id: "gpt-5.5", label: "GPT-5.5", reasoningLevels: levels, options: [tier] }, { id: "gpt-5.5-mini", label: "GPT-5.5 Mini", reasoningLevels: ["low", "medium"] }];
const offers = [
  { id: "codex:c1", agent: "codex", name: "Codex", payer: { kind: "connection", connectionId: "c1", owner: "personal", label: "ada@acme.dev" }, models: codex, defaultModel: "gpt-5.5" },
  { id: "codex:c2", agent: "codex", name: "Codex", payer: { kind: "connection", connectionId: "c2", owner: "workspace", label: "Acme" }, models: codex, defaultModel: "gpt-5.5" },
  { id: "zuse:credits", agent: "zuse", name: "Zuse", payer: { kind: "credits" }, models: [{ id: "managed/glm-5", label: "GLM 5", reasoningLevels: ["low", "high"] }], defaultModel: null },
];
const machine = { id: "boxd", configured: true, managedBaseReady: true, preservesDisk: true, commandAdmissionVersion: 2, sizes: [{ id: "default", label: "Standard" }] };
const sizes = [{ id: "default", label: "Standard · 4 vCPU · 16 GB", vcpus: 4, memoryMib: 16384, machineRate: 4, available: true, requiresPlan: null }, { id: "large", label: "Large · 8 vCPU · 32 GB", vcpus: 8, memoryMib: 32768, machineRate: 8, available: true, requiresPlan: null }];

Object.assign(world, { signedIn: true, org: "org_acme", subscribed: true, github: true, projects: ["acme/storefront", "acme/api"], workspaces: [{ id: "org_acme", name: "Acme", role: "owner" }] });
const ACCOUNT = "user_ada";
const row = (change: Row = {}) => ({ workspaceId: "ws1", chatId: "chat1", initialSessionId: "chat1", branch: "fix-cart", state: "provisioning", desiredState: "ready", statusCode: "", revision: 1, title: "Fix the cart total", projectId: "p-acme-storefront", createdAt: Date.now(), updatedAt: Date.now(), ...change });
const sharing = { workspaceId: "ws1", revision: 1, audience: "private", permission: "view", canManage: true, yourPermission: "edit", workspaceName: "Acme", creator: { membershipId: "m1", displayName: "Ada Lovelace", email: "ada@acme.dev" }, grants: [{ membershipId: "m2", displayName: "Grace Hopper", email: "grace@acme.dev", permission: "view" }], candidates: [{ membershipId: "m3", displayName: "Alan Turing", email: "alan@acme.dev" }] };
const server = { holdUploads: true, status: row(), admissions: [] as Row[], records: true, messages: [] as Row[], held: null as string | null, settings: { sessionId: "chat1", revision: 1, settings: { harness: "codex", model: "gpt-5.5", reasoning: "high", modelOptions: {}, sandbox: "workspace-write", plan: false } }, fail: {} as Record<string, string | undefined>, create: null as string | null, sharing, queue: { items: [] as Row[], queuePaused: false, queueError: null as string | null } };
const bound = (extra: Row) => ({ accountId: ACCOUNT, organizationId: "org_acme", ...extra });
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
  [M.CLOUD_HISTORY]: () => bound(server.records
    ? { commandAdmissions: [], messageRecordVersion: 1, messages: server.messages, conversationSettingsVersion: 1, conversationSettings: server.settings }
    : { commandAdmissions: server.admissions }),
  PickConversationSettings: (params: Row) => {
    const { model, access, plan } = params.pick as { model?: Row; access?: string; plan?: boolean };
    const { settings } = server.settings;
    server.settings = { ...server.settings, revision: server.settings.revision + 1, settings: { ...settings, ...model, ...(access ? { sandbox: access } : {}), ...(plan === undefined ? {} : { plan }) } as typeof settings };
    return server.settings;
  },
  [M.CLOUD_TASK_COMMAND]: (params: Row) => {
    const { action, commandId, sessionId } = params.request as { action: Row; commandId: string; sessionId: string };
    const change = (id: unknown, with_: Row) => { server.messages = server.messages.map(item => (item.messageId === id || item.queueId === id ? { ...item, revision: Number(item.revision) + 1, ...with_ } : item)); };
    if (server.records && action.type === "queue") {
      const state = server.held ? { state: "held", heldReason: server.held } : action.holdForTurnEnd ? { state: "held", heldReason: "turn-running", position: 1 } : { state: "accepted" };
      server.messages = [...server.messages, { messageId: action.messageId, sessionId, attempt: 1, revision: 1, acceptedAt: Date.now(), input: action.input, ...state }];
    }
    if (action.type === "retry") change(action.messageId, { state: "started", noticeOpen: false, canRetry: false, attempt: 5 });
    if (action.type === "dismiss") change(action.messageId, { noticeOpen: false });
    if (action.type === "delete") server.messages = server.messages.filter(item => item.queueId !== action.queueId);
    if (action.type === "review-unknown") server.admissions = server.admissions.map(item => (item.commandId === action.interruptedCommandId ? { ...item, unknownReviewed: true } : item));
    if (action.type === "pause-queue") { server.queue.queuePaused = false; publishQueue(); }
    return bound({ data: { commandId, durablyAdmitted: true } });
  },
  [M.CLOUD_TASK_ASSET]: async (params: Row) => {
    const inner = params.params as Row;
    while (server.holdUploads) await new Promise(done => setTimeout(done, 50));
    if (params.method === "UploadChunk") return bound({ data: {} });
    const create = requests.filter(item => item.method === M.CLOUD_CREATE).at(-1)!.params as { pendingAttachments: Row[] };
    const file = create.pendingAttachments.find(item => item.uploadId === inner.uploadId)!;
    return bound({ data: { asset: { assetId: "a1", sizeBytes: file.sizeBytes, sha256: file.sha256 } } });
  },
  [M.CLOUD_COMPUTER_CONTROL]: () => [],
  [M.CLOUD_CHAT_SHARING]: () => bound({ data: server.sharing }),
  [M.CLOUD_CHAT_SHARING_UPDATE]: (params: Row) => {
    const people = [...server.sharing.grants, ...server.sharing.candidates];
    server.sharing = { ...server.sharing, revision: server.sharing.revision + 1, audience: String(params.audience), permission: String(params.permission), grants: (params.grants as Row[]).map(grant => ({ ...people.find(person => person.membershipId === grant.membershipId)!, permission: String(grant.permission) })) };
    return bound({ data: server.sharing });
  },
  // The computer's own methods, as the chat's page asks for them.
  [M.QUEUE_COMMAND]: () => ({ commandId: "c", revision: 1, durablyAdmitted: true }),
  [M.QUEUE_MESSAGE]: () => ({ commandId: "c", revision: 1, durablyAdmitted: true }),
  [M.UPLOAD_CHUNK]: () => ({}),
  [M.UPLOAD_COMMIT]: (params: Row) => ({ path: `/data/uploads/${String(params.uploadId)}-${String(params.fileName)}` }),
  [M.REMOVE_QUEUED_MESSAGE]: () => ({}), [M.MOVE_QUEUED_MESSAGE]: () => ({}), [M.STEER_QUEUED_MESSAGE_NOW]: () => ({ sent: true }), [M.SEND_QUEUED_MESSAGE_NOW]: () => ({ sent: true }),
  [M.BEGIN_QUEUED_MESSAGE_EDIT]: () => ({ outcome: "acquired", leaseId: "l1", text: "Then update the changelog", attachments: [], baseTextHash: "h", expiresAtMs: Date.now() + 60_000 }),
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
let transcript: Row = {};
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
  server, requests, row, publishQueue, transcript: publishTranscript,
  asked: (method: string) => requests.filter(item => item.method === method).map(item => item.params),
  live: (on: boolean) => { setState(draft => { draft.sessions = { chat1: { chatId: "chat1", status: on ? "working" : "idle" } }; }); flush(); },
  connected: (on: boolean) => { setState(draft => { draft.connection = on ? { kind: "connected" } : { kind: "reconnecting", attempt: 0, message: "" }; }); flush(); },
  chats: (rows: Row[]) => { world.chats = rows; },
  org: (org: string | null) => { world.org = org; publishAccount(); },
} });
render(() => <App />, document.getElementById("root")!);
