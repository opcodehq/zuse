// Cloud Interns in the hosted app over the stand-in controller. The same page, loaded in a frame with #cloud=, is the
// Intern's computer: a stand-in engine with one Intern, its conversation and its automations.
import { setHostedBrowser } from "@/core/auth";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { setState, state } from "@/core/store";
import type { Intern } from "@/core/intern-types";
import { setInternsEnabled } from "@/core/experiments";
import { setView } from "@/core/view";
import { App } from "@/shell/App";
import "@/shell/shell.css";
import "@/shell/theme";
import "@/ui/primitives.css";
import "@/ui/tokens.css";
import { render } from "@solidjs/web";
import { flush } from "solid-js";
import { publishAccount, reply, requests, world } from "./hosted-controller";

const framed = location.hash.startsWith("#cloud=");
const bound = { accountId: "user_ada", organizationId: "org_acme" };
const intern: Intern = {
  id: "release", revision: 4, activityRevision: 2, status: "active", coordinatorChatId: "intern-chat", previousCoordinatorChats: [],
  config: { name: "Release captain", purpose: "Keep the storefront releasable and answer what breaks it.", homeDeviceId: "cloud", workerDeviceId: "cloud", repositories: [], coordinatorModel: { harness: "claude-code", model: "claude-opus-5-5" }, maxConcurrentWorkers: 32, maxFollowups: 3, avatar: { mascot: "hex", color: "teal" } },
  workers: [{ chatId: "worker", deviceId: "cloud", spaceId: "p", objective: "Fix the flaky checkout test", followups: 0 }],
  decisions: [{ id: "d", workerChatId: null, question: "Ship on Friday?", answer: null }],
  issues: [{ id: "i", number: 3, createdAt: 0, updatedAt: Date.now(), details: { title: "Checkout test is flaky", description: "", status: "inProgress", priority: "high", assigned: true, dueDate: null, labels: [], relations: [] }, threads: ["worker"], pullRequests: [], activity: [] },
    { id: "j", number: 2, createdAt: 0, updatedAt: 0, details: { title: "Write release notes", description: "", status: "done", priority: "low", assigned: false, dueDate: null, labels: [], relations: [] }, threads: [], pullRequests: [], activity: [] }],
};
const launch = (id: string, name: string, purpose: string, mascot: string) => ({ commandId: `intern-launch-${id}`, internId: id, expectedRevision: null, action: { type: "create", config: { ...intern.config, name, purpose, avatar: { mascot, color: "violet" } } } });
let computers: { internId: string; workspace: { workspaceId: string; state: string; desiredState: string }; launch: unknown }[] = [
  { internId: "release", workspace: { workspaceId: "w1", state: "running", desiredState: "running" }, launch: launch("release", "Release captain", "", "hex") },
  { internId: "triage", workspace: { workspaceId: "w2", state: "allocating", desiredState: "running" }, launch: launch("triage", "Triage", "Sort new bug reports.", "brawler") },
  { internId: "night", workspace: { workspaceId: "w3", state: "failed", desiredState: "running" }, launch: launch("night", "Night shift", "", "viking") },
];
const offers = [
  { id: "claude-code:c1", agent: "claude-code", name: "Claude Code", payer: { kind: "connection", connectionId: "c1", owner: "personal" }, models: [{ id: "claude-opus-5-5", label: "Opus 5.5" }, { id: "claude-sonnet-5-5", label: "Sonnet 5.5" }], defaultModel: "claude-opus-5-5" },
  { id: "zuse:credits", agent: "zuse", name: "Zuse", payer: { kind: "credits" }, models: [{ id: "managed/z-ai/glm-5.3", label: "GLM 5.3" }] },
];
world.extra[M.CLOUD_INTERN_COMPUTERS] = () => ({ ...bound, internComputers: structuredClone(computers) });
world.extra[M.CLOUD_INTERNS] = (p: Record<string, unknown>) => ({ accountId: bound.accountId, interns: p.workspaceId === "w1" ? [{ intern: structuredClone(intern), files: [], events: [], threads: { worker: { workspaceId: "w9", sessionId: "s9" } } }] : [] });
world.extra[M.CLOUD_INTERN_COMPUTER_DELETE] = (p: Record<string, unknown>) => { computers = computers.filter(row => row.internId !== p.internId); return { ...bound, deleted: true }; };
world.extra[M.CLOUD_CREATE] = (p: { zapper: { zapperId: string } }) => {
  const workspace = { workspaceId: `w-${computers.length + 1}`, state: "allocating", desiredState: "running" };
  computers = [...computers, { internId: p.zapper.zapperId, workspace, launch: { ...p.zapper, internId: p.zapper.zapperId } }];
  return { ...bound, workspace };
};
world.extra[M.CLOUD_CONTEXT] = () => ({ ...bound, projects: ["acme/storefront", "acme/api"].map(slug => ({ projectId: slug, repositoryIdentity: `github.com/${slug}`, displayName: slug, providerId: "boxd", defaultBranch: "main" })),
  agentCatalog: { providers: [] }, providerOffers: { boxd: { offers } }, commandAdmissionVersion: 2, computerCapabilities: { defaultProvider: "boxd", providers: [{ id: "boxd", configured: true, managedBaseReady: true, commandAdmissionVersion: 2, sizes: [{ id: "default" }] }] } });

const schedule = (cron: string) => ({ _tag: "schedule", cron, timezone: Intl.DateTimeFormat().resolvedOptions().timeZone, onceAt: null });
let automations: Record<string, unknown>[] = [
  { id: "a1", revision: 2, config: { name: "Morning summary", prompt: "Summarise what changed since yesterday.", triggers: [schedule("0 8 * * *")], enabled: true }, lastRun: { status: "completed", createdAt: 1, finishedAt: Date.now() - 3600e3 } },
  { id: "a2", revision: 1, needsApproval: true, config: { name: "Watch failed checks", prompt: "When a check fails on main, find out why.", triggers: [{ _tag: "github", events: ["check_run"], repositories: ["acme/storefront"], actions: [] }], enabled: false } },
  { id: "a3", revision: 5, pausedReason: "It failed five times in a row.", config: { name: "Weekly report", prompt: "Write the weekly report.", triggers: [schedule("0 10 * * 1")], enabled: false } },
];
const engine = async (method: string, raw: unknown): Promise<unknown> => {
  if (method === "CloudComputerControl") return [];
  if (method.startsWith("Cloud")) return reply(method, raw);
  const p = (raw ?? {}) as Record<string, unknown>;
  requests.push({ method, params: p });
  if (method === M.CONTROL_INTERN_AUTOMATIONS) {
    if (p.action === "setEnabled") automations = automations.map(row => (row.id === p.id ? { ...row, needsApproval: false, config: { ...(row.config as object), enabled: p.enabled } } : row));
    if (p.action === "delete") automations = automations.filter(row => row.id !== p.id);
    if (p.action === "save") automations = [...automations, { id: "check", revision: 1, config: p.automation }];
    return p.action === "list" ? structuredClone(automations) : null;
  }
  if (method === M.SET_INTERN_REACTION) return null;
  if (method === M.UPLOAD_COMMIT) return { path: `/data/uploads/${String(p.uploadId).slice(0, 8)}-${String(p.fileName)}` };
  if (method === M.INTERN_USAGE_SUMMARY) return { generatedAt: new Date().toISOString(), summary: { inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0, costUsd: 1.25, runs: 1 }, partial: false, byDay: [], byModel: [], byMachine: [], byChat: [], chatMachines: {}, compute: null };
  return [];
};
const text = (id: string, role: string, body: string, source?: unknown) => ({ id, role, deviceId: "cloud", createdAt: Date.now(), status: "complete", parts: [{ kind: "text", id: "t", text: body }, ...(source ? [{ kind: "messageSource", id: "source", source }] : [])] });
const sender = { internId: "release", chatId: "intern-chat", name: "Release captain" };
const messages = [
  text("intern-introduction-release", "user", "SECRET BRIEF", { _tag: "intern", text: "Introduce yourself", sender }),
  text("hello", "assistant", "I look after the storefront. Tell me what matters most this week."),
  text("ask", "user", "SECRET BRIEF\n\nKeep main green.", { _tag: "intern", text: "Keep main green.", sender, typed: true }),
  text("thumb", "assistant", "👍"),
  text("update", "user", "SECRET BRIEF", { _tag: "intern", text: "1 thread finished", sender }),
  text("slack", "user", "SECRET THREAD", { _tag: "slack", text: "Can we ship today?", author: "Grace", channel: "releases" }),
  text("answer", "assistant", "Yes. Checkout is fixed and every check passed."),
];

let publish: (value: unknown) => void = () => {};

setHostedBrowser(true);
Object.assign(rpc, {
  call: framed ? engine : reply,
  subscribe: (method: string, _params: unknown, onItem: (value: unknown) => void) => { requests.push({ method, params: null }); if (framed && method === M.WATCH_DOC_MESSAGES) { publish = onItem; queueMicrotask(() => onItem({ reset: messages })); } return { cancel: () => {} }; },
});
setState(draft => { draft.connection = { kind: "connected" }; draft.accountEpoch = draft.epoch; draft.workspaceSynced = true; });
world.signedIn = true;
world.org = bound.organizationId;
world.workspaces = [{ id: "org_acme", name: "Acme", role: "owner" }];
world.members = [{ id: "m1", membershipId: "m1", userId: bound.accountId, displayName: "Ada Lovelace", email: "ada@acme.dev", role: "owner", status: "active" }];
world.subscribed = true;
world.github = true;
world.projects = ["acme/storefront"];
world.agents = ["claude"];
world.revision = 1;
world.image = { state: "ready" };
publishAccount();
setInternsEnabled(true);
if (framed) {
  setState(draft => {
    draft.localDeviceId = "cloud";
    draft.devices.cloud = { id: "cloud", name: "Cloud", lastSeenAt: new Date().toISOString() } as (typeof draft.devices)[string];
    draft.chats["intern-chat"] = { id: "intern-chat", deviceId: "cloud", archived: false, createdAt: "", title: "Release captain", config: { harness: "claude-code", sandbox: "auto" } } as (typeof draft.chats)[string];
    draft.sessions["intern-chat"] = { chatId: "intern-chat", deviceId: "cloud", status: "working", updatedAt: new Date().toISOString() } as (typeof draft.sessions)[string];
    draft.interns = [intern]; draft.internsReady = true; draft.internsSupported = true;
    draft.transcript = { chatId: "intern-chat", ready: true, messages, count: messages.length } as unknown as typeof draft.transcript;
  });
  setView(draft => { draft.selectedChatId = "intern-chat"; draft.route = { kind: "interns", internId: "release" }; });
} else setView(draft => { draft.selectedChatId = null; draft.route = { kind: "interns", internId: "" }; });
flush();
Object.assign(window, { interns: {
  requests, state: () => state,
  /** The Intern's reply ends in this question. */
  ask: (part: unknown) => { publish({ reset: [...messages, { ...text("question", "assistant", ""), status: "streaming", parts: [part] }] }); flush(); },
  thread: () => { setView(draft => { draft.selectedChatId = "worker"; }); flush(); },
} });
render(() => <App />, document.getElementById("root")!);
