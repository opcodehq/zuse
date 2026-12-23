// Settings → Workspace over a small stand-in for the account service, with real-shaped replies.
import { setHostedBrowser } from "@/core/auth";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { setState } from "@/core/store";
import { setView } from "@/core/view";
import { WorkspaceSettings } from "@/features/team/WorkspaceSettings";
import { render } from "@solidjs/web";
import { flush } from "solid-js";
import "@/ui/tokens.css";
import "@/ui/primitives.css";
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
  security: { domains: [] as Row[], connection: null as Row | null, required: false as unknown, autoJoin: false as unknown, defaultRole: "member" as unknown, revision: 0, signedInWithSso: true },
  log: [
    { id: 2, summary: "Changed Ada Lovelace from member to developer", action: "workspace.member.role", createdAt: Date.now() - 60_000, actorId: "account", actorName: "Grace Hopper", ip: "203.0.113.9", client: "Zuse/0.29.4" },
    { id: 1, summary: "Couldn't sign in with a password", action: "signin.failed", createdAt: Date.now() - 7_200_000, actorId: "", actorEmail: "katherine@example.invalid", ip: "198.51.100.4", client: "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_5) Chrome/140.0.0.0 Safari/537.36" },
  ] as Row[],
};
const admin = () => ["owner", "admin"].includes(server.role);
const account = () => setState(draft => { draft.account = { user: { id: server.accountId, name: "Grace Hopper", email: "grace@example.invalid" }, orgId: server.org }; });
const preview = () => ({ seatBilling: true, billableMembers: 3, amountDueCents: server.price, currency: "usd", agreement: { priceMicros: 40_000_000, seatPriceMicros: 10_000_000, interval: "month" } });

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
    case M.CLOUD_WORKSPACE_SECURITY: return server.security;
    case M.CLOUD_WORKSPACE_SECURITY_UPDATE: {
      const { required, autoJoin, defaultRole, expectedRevision } = params;
      if (expectedRevision !== server.security.revision) throw new Error("Someone else changed these settings.");
      return Object.assign(server.security, { required, autoJoin, defaultRole, revision: server.security.revision + 1 });
    }
    case M.CLOUD_WORKSPACE_DOMAIN_ADD: server.security.domains.push({ id: `d${server.security.domains.length + 1}`, domain: params.domain, state: "pending", record: { type: "TXT", name: params.domain, value: "workos-verification=q8Jw2vX0sTn4" } }); return server.security;
    case M.CLOUD_WORKSPACE_DOMAIN_VERIFY: server.security.domains.find(row => row.id === params.domainId)!.state = "verified"; return server.security;
    case M.CLOUD_WORKSPACE_AUDIT: return { events: server.log, nextCursor: null, groups: [{ id: "signin", label: "Sign-ins" }, { id: "sso", label: "Single sign-on" }], retentionDays: 365 };
    case M.CLOUD_WORKSPACE_AUDIT_EXPORT: return { csv: "time,person\n", nextCursor: null };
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
Object.assign(window, { fixture: {
  server, requests,
  start: (change: Partial<typeof server> = {}) => {
    Object.assign(server, change); setHostedBrowser(true);
    setState(draft => { draft.connection = { kind: "connected" }; draft.epoch++; });
    account(); flush();
  },
  theme: (theme: "dark" | "light") => { setView(draft => { draft.preferences.theme = theme; }); flush(); },
} });
render(() => <div style={{ height: "100vh", "overflow-y": "auto", "container-type": "inline-size", background: "var(--bg)", color: "var(--text)" }}><WorkspaceSettings /></div>, document.getElementById("root")!);
