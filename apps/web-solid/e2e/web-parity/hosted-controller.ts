// A stateful stand-in for the hosted controller: enough of one account to walk sign-up, onboarding and settings
// without a service. Every reply has the wire shape of crates/engine/src/cloud/hosted.rs.
import { M } from "@/core/methods";
import { setState } from "@/core/store";
import { flush } from "solid-js";

const DAY = 86_400_000;
const now = () => Date.now();
const REPOS = ["acme/storefront", "acme/api", "acme/mobile", "acme/infra", "acme/design-system", "ada/dotfiles"];
type Row = Record<string, unknown>;
export interface Scenario {
  signedIn: boolean;
  org: string | null;
  workspaces: Row[];
  invitations: Row[];
  role: string;
  members: Row[];
  sent: Row[];
  github: boolean;
  githubState: string | null;
  projects: string[];
  agents: string[];
  login: Row | null;
  subscribed: boolean;
  trial: boolean;
  checkoutFails: boolean;
  image: { state: string; phase?: string; error?: string };
  revision: number;
  chats: Row[];
  /** Replies added by a page's own check, keyed by method. */
  extra: Record<string, unknown>;
}
export const fresh = (): Scenario => ({
  signedIn: false, org: null, workspaces: [], invitations: [], role: "owner", members: [], sent: [], github: false, githubState: null, projects: [], agents: [], login: null,
  subscribed: false, trial: true, checkoutFails: false, image: { state: "none" }, revision: 0, chats: [], extra: {},
});
export const world: Scenario = fresh();
export const requests: { method: string; params: unknown }[] = [];
let ACCOUNT = "user_ada";
let people = 0;
/** Each scenario is a different person: the app remembers in the tab what someone already finished. */
export const newPerson = () => { ACCOUNT = `user_ada_${++people}`; };
const NAME = "Ada Lovelace";
const EMAIL = "ada@acme.dev";

export function publishAccount() {
  setState(draft => { draft.account = world.signedIn ? { user: { id: ACCOUNT, name: NAME, email: EMAIL }, orgId: world.org } : { user: null }; });
  flush();
}
const project = (slug: string) => ({ projectId: `p-${slug.replace("/", "-")}`, repositoryIdentity: `github.com/${slug}`, repositoryUrl: `https://github.com/${slug}`, displayName: slug, defaultBranch: "main", visibility: "private", state: "ready", createdAt: now() - DAY, updatedAt: now() });
const plans = [
  { offerId: "cloud-workspace-standard-v1", planId: "cloud", name: "Cloud", priceMicros: 20_000_000, includedMachineMinutes: 33_600, maxVcpus: 4, maxMemoryMib: 16384, payAsYouGo: true, available: true },
  { offerId: "cloud-max-v1", planId: "cloud-max", name: "Cloud Max", priceMicros: 50_000_000, includedMachineMinutes: 84_000, maxVcpus: 8, maxMemoryMib: 32768, payAsYouGo: true, available: true },
];
const recipe = { version: 1, setupScript: world.revision ? "corepack enable\n" : "", skills: [], instructions: "", files: [], setupTimeoutSeconds: 1800 };
const machine = () => ({ revision: world.revision, recipe, createdAt: now() - DAY, imageState: world.image.state, imageError: world.image.error ?? null, image: world.image.state === "none" ? null : { phase: world.image.phase ?? null }, lastGoodImage: null, canEdit: world.role !== "member", history: [] });
const planUsage = () => ({ planId: "cloud", planName: "Cloud", priceMicros: 20_000_000, trial: false, trialEndsAt: null, renewsAt: now() + 20 * DAY, includedMachineMinutes: 33_600, usedMachineMinutes: 12_480, remainingMachineMinutes: 21_120, extraMachineMinutes: 0, extraChargeMicros: 0, overageCapMicros: 25_000_000, payAsYouGo: true, usageHold: false, holdReason: null, defaultMachineRate: 4, maxVcpus: 4, maxMemoryMib: 16384 });
const agentCatalog = { providers: [
  { id: "claude", name: "Claude Code", defaultModel: "claude-opus-5-5", models: [{ id: "claude-opus-5-5", label: "Opus 5.5" }, { id: "claude-sonnet-5-5", label: "Sonnet 5.5" }] },
  { id: "codex", name: "Codex", defaultModel: "gpt-5.3-codex", models: [{ id: "gpt-5.3-codex", label: "GPT-5.3 Codex" }] },
] };
/** What a ready account can launch: each connected subscription's models on a computer that is up. */
const cloudMachine = { id: "boxd", configured: true, managedBaseReady: true, preservesDisk: true, commandAdmissionVersion: 2, sizes: [{ id: "default", label: "Standard" }] };
const computerSizes = [{ id: "default", label: "Standard · 4 vCPU · 16 GB", vcpus: 4, memoryMib: 16384, machineRate: 4, available: true, requiresPlan: null }, { id: "large", label: "Large · 8 vCPU · 32 GB", vcpus: 8, memoryMib: 32768, machineRate: 8, available: false, requiresPlan: "cloud-max" }];
const offers = () => world.agents.flatMap((agent, i) => {
  const provider = agentCatalog.providers.find(row => row.id === agent);
  return provider ? [{ id: `${agent}:c${i}`, agent, name: provider.name, payer: { kind: "connection", connectionId: `c${i}`, owner: "personal", label: EMAIL }, models: provider.models, defaultModel: provider.defaultModel }] : [];
});
let counter = 0;
const workspace = (name: string, role = "owner") => ({ id: `org_${name.toLowerCase().replace(/\W+/g, "-")}`, name, role });

export async function reply(method: string, raw: unknown): Promise<unknown> {
  const params = (raw ?? {}) as Row;
  requests.push({ method, params });
  const ok = (data: unknown) => ({ accountId: ACCOUNT, organizationId: world.org, data });
  if (method in world.extra) { const value = world.extra[method]; return typeof value === "function" ? (value as (p: Row) => unknown)(params) : ok(value); }
  switch (method) {
    case M.CLOUD_ACCOUNT_SIGN_OUT: world.signedIn = false; world.org = null; publishAccount(); return null;
    case M.SELECT_ORG: world.org = params.organizationId === "personal" ? null : String(params.organizationId); queueMicrotask(publishAccount); return null;
    case M.CLOUD_WORKSPACE_LIST: return ok({ workspaces: world.workspaces, available: true });
    case M.CLOUD_WORKSPACE_INVITATIONS_RECEIVED: return ok({ invitations: world.invitations });
    case M.CLOUD_WORKSPACE_CREATE: {
      const row = workspace(String(params.name));
      world.workspaces = [...world.workspaces, row];
      world.members = [{ id: "m1", membershipId: "m1", userId: ACCOUNT, displayName: NAME, email: EMAIL, role: "owner", status: "active" }];
      return ok({ workspace: row });
    }
    case M.CLOUD_WORKSPACE_INVITATION_ACCEPT: {
      const invitation = world.invitations.find(row => row.id === params.invitationId)!;
      const row = workspace(String(invitation.workspaceName), String(invitation.role));
      world.invitations = world.invitations.filter(other => other !== invitation);
      world.workspaces = [...world.workspaces, row];
      world.role = String(invitation.role);
      return ok({ workspace: row });
    }
    case M.CLOUD_WORKSPACE_INVITATION_DECLINE: world.invitations = world.invitations.filter(row => row.id !== params.invitationId); return ok({});
    case M.CLOUD_WORKSPACE_TEAM: return ok({ role: world.role, members: world.members, invitations: world.sent, billingRequired: false, defaults: { newChatSharing: "private", revision: 1 } });
    case M.CLOUD_WORKSPACE_INVITE: {
      const duplicate = world.sent.some(row => row.email === params.email);
      if (!duplicate) world.sent = [...world.sent, { id: `i${++counter}`, email: params.email, role: "member", state: "pending", expiresAt: new Date(now() + 7 * DAY).toISOString() }];
      return ok({ duplicate });
    }
    case M.CLOUD_GITHUB: return ok({ configured: true, canManageInstallations: world.role === "owner" || world.role === "admin", user: world.github ? { login: "ada", name: NAME, email: EMAIL } : null,
      installations: world.github ? [{ installationId: 1, accountLogin: "acme", accountType: "Organization", repositorySelection: "all", suspended: false }] : [],
      repositories: world.github ? REPOS.map(name => ({ nameWithOwner: name, description: null, sshUrl: `git@github.com:${name}.git`, httpsUrl: `https://github.com/${name}`, isPrivate: !name.startsWith("ada/"), defaultBranch: "main", updatedAt: new Date().toISOString() })) : [] });
    case M.CLOUD_GITHUB_INSTALL: {
      if (!params.action) { world.githubState = "authorizing"; return ok({ url: "https://github.com/login/oauth/authorize", operationId: "op", expiresAt: now() + 600_000 }); }
      if (params.action === "status") return ok({ operationId: "op", state: world.githubState, user: { login: "ada" }, installUrl: "https://github.com/apps/zuse/installations/new", installations: [{ installationId: 1, accountLogin: "acme" }, { installationId: 2, accountLogin: "ada" }] });
      if (params.action === "confirm" || params.action === "select") { world.github = true; world.githubState = null; }
      return ok({ operationId: "op", state: "complete" });
    }
    case M.CLOUD_PROJECTS: return ok({ projects: world.projects.map(project) });
    case M.CLOUD_PROJECT_CONNECT: {
      const slug = String(params.repositoryUrl).replace("https://github.com/", "");
      world.projects = [...world.projects, slug];
      return ok(project(slug));
    }
    case M.CLOUD_AGENT_CONNECTIONS: return ok({ connections: world.agents.map((agent, i) => ({ connectionId: `c${i}`, agent, method: agent === "claude" ? "setup-token" : "device-code", state: "connected", accountLabel: EMAIL, ownerScope: "personal" })) });
    case M.CLOUD_AGENT_LOGIN: world.login = { operationId: `l${++counter}`, connectionId: "c9", agent: params.agent, state: "authorizing", verificationUrl: params.agent === "antigravity" ? "https://accounts.google.com/o/oauth2" : "https://auth.openai.com/codex/device", verificationCode: params.agent === "antigravity" ? null : "QX7F-19KD", expiresAt: now() + 600_000, awaitingCode: params.agent === "antigravity" }; return ok(world.login);
    case M.CLOUD_AGENT_LOGIN_STATUS: return ok(world.login);
    case M.CLOUD_AGENT_LOGIN_CANCEL: world.login = null; return ok({});
    case M.CLOUD_AGENT_CONFIGURE: world.agents = [...world.agents, String(params.agent)]; return ok({ connectionId: "c9", agent: params.agent, state: "connected" });
    case M.CLOUD_BILLING_ENTITLEMENTS: return ok({ entitlements: world.subscribed ? [{ offerId: "cloud-workspace-standard-v1", status: "active", paidThrough: now() + 20 * DAY }] : [], catalog: { plans, trialAvailable: world.trial, trialDays: 7, trialPriceMicros: 1_000_000, trialMachineMinutes: 8_400, enterpriseContactUrl: "https://www.zuse.sh/enterprise" } });
    case M.CLOUD_BILLING_CHECKOUT: if (world.checkoutFails) throw new Error("The payment provider didn't answer. Try again."); return ok({ checkoutUrl: "https://checkout.example.test/session" });
    case M.CLOUD_BILLING_SUMMARY: if (!world.subscribed) throw new Error("An active cloud billing period is required."); return ok({ currency: "usd", status: "active", periodStart: now() - 10 * DAY, periodEnd: now() + 20 * DAY, basePriceMicros: 20_000_000, includedProviderCostMicros: 20_000_000, providerCostMicros: 7_400_000, storageCostMicros: 0, includedUsedMicros: 7_400_000, includedRemainingMicros: 12_600_000, overageProviderCostMicros: 0, overageChargeMicros: 0, overageCapMicros: 25_000_000, markupBasisPoints: 0, currentInvoiceEstimateMicros: 20_000_000, usageProvisional: false, plan: planUsage() });
    case M.CLOUD_BILLING_USAGE: return ok({ items: [], nextCursor: null });
    case M.CLOUD_PREPAID_BALANCE: return ok({ available: true, creditCents: 2500, debitCents: 620, currency: "usd" });
    case M.CLOUD_MACHINE: return ok(machine());
    case M.CLOUD_MACHINE_SAVE: case M.CLOUD_MACHINE_REBUILD: world.revision = Math.max(1, world.revision); world.image = { state: "building", phase: "repositories" }; return ok(machine());
    case M.CLOUD_CONTEXT: return { accountId: ACCOUNT, projects: world.projects.map(slug => ({ ...project(slug), providerId: "boxd", prepared: true })), agentCatalog, providerOffers: { boxd: { offers: offers() } }, computerCapabilities: { defaultProvider: "boxd", providers: [cloudMachine], computerSizes }, commandAdmissionVersion: 2, launchAttachmentHoldVersion: 1, launchAttachmentLimit: 8 };
    case M.CLOUD_WORKSPACES: return { accountId: ACCOUNT, workspaces: world.chats };
    case M.SLACK_CONNECTIONS: return ok({ workspaceId: world.org ? `organization:${world.org}` : "personal", executionAvailable: true, connections: [], pending: [], projects: world.projects.map(slug => ({ ...project(slug), prepared: true, supportsSlack: true })), catalog: agentCatalog });
    case M.SLACK_CONNECT: return ok({ url: "https://code.zuse.sh/slack/oauth/start?state=x" });
    case M.CLOUD_WORKSPACE_DELETION: return ok({ deletion: null });
    case M.CLOUD_MODEL_POLICY: return ok({ revision: 1, allowPersonalKeys: true, allowedModels: [], creditCatalog: { providers: [] } });
    case M.CLOUD_MODEL_PREFERENCES: return ok({ connections: [] });
    case M.CLOUD_BILLING_MEMBER_LIMITS: return ok({ revision: 1, defaultMachineMinutes: 6000, overrides: [], usage: [{ membershipId: "m1", usedMachineMinutes: 1840, limitMachineMinutes: 6000, limited: false }] });
    case M.PLUGINS: return { kind: "snapshot", canManage: true, endpoint: "https://plugins.example.test", tenantId: world.org ?? "personal", tenants: [{ id: world.org ?? "personal", kind: world.org ? "organization" : "personal", name: world.org ? "Acme" : "Personal" }],
      connections: [{ id: "p1", pluginId: "linear", label: "Acme", owner: ACCOUNT, state: "connected", createdAt: now(), enabled: true }],
      catalog: [["linear", "Linear", "Issues and projects", "linear.app"], ["notion", "Notion", "Docs and wikis", "notion.so"], ["sentry", "Sentry", "Errors and traces", "sentry.io"]].map(([id, name, description, domain]) => ({ id, name, description, domain, featured: true })) };
    default: throw new Error(`${method} is not part of this fixture`);
  }
}
