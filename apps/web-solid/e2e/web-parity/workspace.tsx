// Settings → Workspace (and Usage, with `show("usage")`) over a small stand-in for the account service, with
// real-shaped replies.
import { setHostedBrowser } from "@/core/auth";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { setState } from "@/core/store";
import { setView } from "@/core/view";
import { refreshBudgets } from "@/features/budgets/state";
import { WorkspaceSettings } from "@/features/team/WorkspaceSettings";
import { Usage } from "@/features/settings/usage/Usage";
import { render } from "@solidjs/web";
import { createSignal, flush, Show } from "solid-js";
import "@/ui/tokens.css";
import "@/ui/primitives.css";
import "@/features/settings/settings.css";
import "@/features/plugins-cloud/plugins-cloud.css";
import "@/shell/shell.css";
import "@/shell/theme";

type Row = Record<string, unknown>;
const at = (days: number) => new Date(Date.now() + days * 86_400_000).toISOString();
const requests: { method: string; params: Row }[] = [];
const server = {
  accountId: "account", org: "org_acme" as string | null, role: "owner", failNext: {} as Record<string, string>,
  rows: [{ id: "org_acme", name: "Acme", role: "owner" }, { id: "org_side", name: "Side Project", role: "member" }, { id: "personal", legacy: true, role: "owner" }] as Row[],
  members: [
    { id: "om_me", userId: "account", displayName: "Grace Hopper", email: "grace@example.invalid", status: "active", role: "owner" },
    { id: "om_ada", userId: "u2", displayName: "Ada Lovelace", email: "ada@example.invalid", status: "active", role: "developer" },
    { id: "om_kat", userId: "u3", displayName: "Member", email: "katherine@example.invalid", status: "active", role: "billing" },
  ] as Row[],
  invitations: [{ id: "inv_1", email: "alan@example.invalid", state: "pending", expiresAt: at(5) }, { id: "inv_2", email: "edsger@example.invalid", state: "expired", expiresAt: at(-1) }] as Row[],
  received: [{ id: "rec_1", workspaceName: "Northwind Labs", inviterName: "Mae Jemison", role: "member", expiresAt: at(3) }] as Row[],
  defaults: { newChatSharing: "private", revision: 0, available: true },
  policy: { revision: 2, allowPersonalKeys: true, allowedModels: ["claude-opus-5", "managed/a"] },
  keys: [
    { connectionId: "c1", agent: "claude", owner: "personal", priority: 0, allowedModels: [], endpoint: null, protocol: null },
    { connectionId: "w1", agent: "claude", owner: "workspace", priority: 0, allowedModels: [], endpoint: null, protocol: null },
    { connectionId: "w2", agent: "codex", owner: "workspace", priority: 1, allowedModels: ["gpt-5.5"], endpoint: "https://gateway.example/v1", protocol: "responses" },
  ] as Row[],
  limits: { revision: 1, defaultMachineMinutes: 6000 as number | null, overrides: [{ membershipId: "om_ada", machineMinutes: 2000 }] as Row[], usage: [{ membershipId: "om_me", usedMachineMinutes: 1840, limitMachineMinutes: 6000, limited: false }, { membershipId: "om_ada", usedMachineMinutes: 2000, limitMachineMinutes: 2000, limited: true }] },
  deletion: null as Row | null, price: 1250,
  budgets: { revision: 0, workspace: null as { limitMicros: number; atLimit: string } | null, members: [] as { membershipId: string; limitMicros: number; atLimit: string }[], spent: { om_me: 61_400_000, om_ada: 74_250_000, om_kat: 0 } as Record<string, number> },
};
const admin = () => ["owner", "admin"].includes(server.role);
const account = () => setState(draft => { draft.account = { user: { id: server.accountId, name: "Grace Hopper", email: "grace@example.invalid" }, orgId: server.org }; });
const preview = () => ({ seatBilling: true, billableMembers: 3, amountDueCents: server.price, currency: "usd", agreement: { priceMicros: 40_000_000, seatPriceMicros: 10_000_000, interval: "month" } });

/** What the cloud works out from its budgets (crates/protocol/src/budget.rs). */
function budgetStatus() {
  const { revision, workspace, members, spent } = server.budgets;
  const now = new Date(), used = Object.values(spent).reduce((sum, value) => sum + value, 0);
  const left = workspace?.atLimit === "pause" ? Math.max(0, workspace.limitMicros - used) : null;
  const rows = server.members.filter(row => admin() || server.role === "billing" || row.id === "om_me").map(row => {
    const id = String(row.id), own = members.find(member => member.membershipId === id), mine = spent[id] ?? 0;
    const capped = own && left !== null && mine + left < own.limitMicros ? mine + left : undefined;
    return { scope: "member", id, name: row.displayName, spentMicros: mine, limitMicros: own?.limitMicros, cappedMicros: capped, atLimit: own?.atLimit ?? "notify" };
  });
  return { revision, month: now.toISOString().slice(0, 7), resetsAt: Date.UTC(now.getUTCFullYear(), now.getUTCMonth() + 1, 1), canEdit: admin() || server.role === "billing", membershipId: "om_me", interns: [], members: rows,
    workspace: { scope: "workspace", spentMicros: used, limitMicros: workspace?.limitMicros, atLimit: workspace?.atLimit ?? "notify" } };
}
function usageReport() {
  const counts = (costUsd: number) => ({ inputTokens: costUsd * 90_000, outputTokens: costUsd * 9_000, cacheReadTokens: costUsd * 600_000, cacheCreationTokens: costUsd * 30_000, reasoningTokens: 0, costUsd, costStatus: "known", recordCount: Math.round(costUsd * 6), possibleDuplicateCount: 0 });
  const group = (key: string, label: string, costUsd: number) => ({ key, label, startedAt: null, endedAt: null, sourceIds: ["claude"], ...counts(costUsd) });
  const byDay = [18.2, 24.6, 9.1, 3.4, 26.3, 31.8, 22.25].map((cost, index) => { const day = at(index - 6); return group(day.slice(0, 10), new Date(day).toLocaleDateString("en-US", { month: "short", day: "numeric" }), cost); });
  return { generatedAt: at(0), summary: counts(135.65), partial: false, byDay, byModel: [group("claude-opus-5", "Opus 5", 88.4), group("gpt-5.5", "GPT-5.5", 47.25)], byMachine: [group("m1", "Acme base", 135.65)],
    byChat: [group("c1", "Move the invoice job to the new queue", 74.25), group("c2", "Fix flaky checkout test", 61.4)], chatMachines: { c1: "m1", c2: "m1" }, compute: { minutes: 1840, periodStart: Date.now() - 12 * 86_400_000, periodEnd: Date.now() + 18 * 86_400_000 } };
}

function answer(method: string, params: Row): unknown {
  const policy = () => ({ ...structuredClone(server.policy), ...(admin() ? { creditCatalog: { providers: [{ id: "zuse", name: "Zuse", models: [{ id: "managed/a", label: "Managed A" }, { id: "managed/b", label: "Managed B" }] }] } } : {}) });
  switch (method) {
    case M.CLOUD_WORKSPACE_LIST: return { available: true, workspaces: server.rows };
    case M.CLOUD_WORKSPACE_INVITATIONS_RECEIVED: return { invitations: server.received };
    case M.CLOUD_WORKSPACE_TEAM: return { billingRequired: false, role: server.role, membershipId: "om_me", members: admin() ? server.members : [], invitations: admin() ? server.invitations : [], resources: [], defaults: server.defaults, ...(server.role === "billing" ? { billingMembers: server.members.map(row => ({ id: row.id, displayName: row.displayName })) } : {}) };
    case M.CLOUD_WORKSPACE_NAME_UPDATE: server.rows[0]!.name = params.name; return { workspace: { id: server.org, name: params.name } };
    case M.CLOUD_WORKSPACE_MEMBER_UPDATE: {
      const print = `print-${server.price}`;
      if (params.previewOnly) return { preview: preview(), previewFingerprint: print, membershipId: params.membershipId, role: params.role };
      if (params.expectedPreview !== print) throw new Error("The billing preview changed. Review a new preview before confirming.");
      if (params.membershipId === "om_me") server.rows = server.rows.filter(row => row.id !== server.org);
      else if (params.role === null) server.members = server.members.filter(row => row.id !== params.membershipId);
      else server.members.find(row => row.id === params.membershipId)!.role = params.role;
      return { updated: true };
    }
    case M.CLOUD_WORKSPACE_INVITE: server.invitations.push({ id: `inv_${server.invitations.length + 1}`, email: params.email, state: "pending", expiresAt: at(7) }); return { duplicate: false };
    case M.CLOUD_WORKSPACE_INVITE_REVOKE: server.invitations = server.invitations.filter(row => row.id !== params.invitationId); return { revoked: true };
    case M.CLOUD_WORKSPACE_INVITE_RESEND: return { resent: true };
    case M.CLOUD_WORKSPACE_DEFAULTS_UPDATE: server.defaults = { newChatSharing: String(params.newChatSharing), revision: server.defaults.revision + 1, available: true }; return server.defaults;
    case M.CLOUD_WORKSPACE_DELETION: return { deletion: server.deletion };
    case M.CLOUD_WORKSPACE_DELETION_REQUEST:
      if (params.previewOnly) return { preview: { retainedResources: 2, hostedMachines: 1, nativeChats: 3, teammates: 2, pendingInvitations: 1, activeSubscription: true, alreadyRequested: false }, retainsFinancialHistory: true, requiresConfirmation: server.org };
      server.deletion = { state: "requested" };
      server.rows = server.rows.filter(row => row.id !== server.org);
      return { accepted: true, state: "requested", resources: {} };
    case M.CLOUD_MODEL_POLICY: return policy();
    case M.CLOUD_MODEL_POLICY_UPDATE:
      if (params.expectedRevision !== server.policy.revision) throw new Error("Cloud settings are unavailable.");
      server.policy = { revision: server.policy.revision + 1, allowPersonalKeys: !!params.allowPersonalKeys, allowedModels: params.allowedModels as string[] }; return structuredClone(server.policy);
    case M.CLOUD_MODEL_PREFERENCES: return { connections: server.keys };
    case M.CLOUD_MODEL_PREFERENCES_UPDATE: Object.assign(server.keys.find(row => row.connectionId === params.connectionId)!, { priority: params.priority, allowedModels: params.allowedModels, endpoint: params.endpoint, protocol: params.protocol }); return { updated: true };
    case M.CLOUD_AGENT_CONNECTIONS: return { connections: [{ connectionId: "w1", agent: "claude", method: "api-key", state: "connected", accountLabel: "Team key", ownerScope: "workspace", version: 1 }] };
    case M.CLOUD_BILLING_MEMBER_LIMITS: return server.limits;
    case M.CLOUD_BILLING_MEMBER_LIMITS_UPDATE: Object.assign(server.limits, { revision: server.limits.revision + 1, defaultMachineMinutes: params.defaultMachineMinutes, overrides: params.overrides }); return server.limits;
    case M.CLOUD_BUDGETS: return budgetStatus();
    case M.CLOUD_BUDGETS_UPDATE:
      if (params.expectedRevision !== server.budgets.revision) throw new Error("Budgets changed. Review the latest ones and try again.");
      Object.assign(server.budgets, { revision: server.budgets.revision + 1, workspace: params.workspace, members: params.members }); return budgetStatus();
    case M.CLOUD_AGENT_USAGE: return usageReport();
    default: throw new Error(`Not in this fixture: ${method}`);
  }
}
Object.assign(rpc, {
  call: async (method: string, params: Row) => {
    requests.push(structuredClone({ method, params }));
    await new Promise(resolve => setTimeout(resolve, 5));
    const fail = server.failNext[method];
    if (fail) { delete server.failNext[method]; throw new Error(fail); }
    if (method === M.SELECT_ORG) { server.org = params.organizationId === "personal" ? null : String(params.organizationId); server.role = String(server.rows.find(row => row.id === server.org)?.role ?? "owner"); account(); return {}; }
    const who = { accountId: params.expectedAccountId, organizationId: params.expectedOrganizationId };
    if (method === M.CLOUD_CONTEXT) return { ...who, projects: [], agentCatalog: { providers: [{ id: "claude-code", name: "Claude Code", models: [{ id: "claude-opus-5", label: "Opus 5" }, { id: "claude-sonnet-5", label: "Sonnet 5" }] }, { id: "codex", name: "Codex", models: [{ id: "gpt-5.5", label: "GPT-5.5" }] }] }, providerAgentCatalogs: null };
    return structuredClone({ ...who, data: answer(method, params) });
  },
  subscribe: () => ({ cancel: () => {} }),
});
const [page, setPage] = createSignal("workspace");
Object.assign(window, { fixture: {
  server, requests,
  refresh: refreshBudgets,
  show: (name: string) => { setPage(name); flush(); },
  start: (change: Partial<typeof server> = {}) => {
    Object.assign(server, change); setHostedBrowser(true);
    setState(draft => { draft.connection = { kind: "connected" }; draft.epoch++; });
    account(); flush();
  },
  theme: (theme: "dark" | "light") => { setView(draft => { draft.preferences.theme = theme; }); flush(); },
} });
render(() => <div style={{ height: "100vh", "overflow-y": "auto", "container-type": "inline-size", background: "var(--bg)", color: "var(--text)" }}><Show when={page() === "usage"} fallback={<WorkspaceSettings />}><Usage /></Show></div>, document.getElementById("root")!);
