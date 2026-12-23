// Deterministic read replies for the page gallery. No account services or user files are contacted.
import bundled from "@repo/crates/protocol/src/plugin-catalog.json?raw";
import { M } from "@/core/methods";
import type { Summary } from "@/features/settings/usage/state";
const now = new Date().toISOString();
const summary: Summary = { inputTokens: 24000, outputTokens: 8000, cacheReadTokens: 64000, cacheCreationTokens: 4000, reasoningTokens: 0, costUsd: 1.24, costStatus: "known", recordCount: 24, possibleDuplicateCount: 0 };
const group = { ...summary, key: "codex", label: "Codex", startedAt: now, endedAt: now, sourceIds: ["codex"] };
export const git = { chatId: "parent", checkoutId: "fixture", cwd: "/workspace/zuse", branch: "web-parity", ahead: 1, behind: 0, files: [{ path: "README.md", index: "unchanged", worktree: "modified" }], complete: true, revision: "1" };
const accountId = "page-fixture";
const day = 86400000;
const at = Date.now();
const ok = (data: unknown) => ({ accountId, organizationId: null, data });
const project = { projectId: "project", repositoryIdentity: "github.com/example/workspace", repositoryUrl: "https://github.com/example/workspace", displayName: "example/workspace", defaultBranch: "main", visibility: "private", state: "ready", createdAt: at, updatedAt: at };
export function pageReply(method: string): unknown {
  switch (method) {
    case M.PLUGINS: return { kind: "snapshot", canManage: true, tenants: [{ id: `personal:${accountId}`, kind: "personal", name: "Personal" }], tenantId: `personal:${accountId}`, endpoint: "https://plugins.example.invalid", catalog: JSON.parse(bundled), connections: [{ id: "connected", pluginId: "notion", label: "Notion", owner: accountId, state: "connected", enabled: true, createdAt: at }] };
    case M.LIST_ACCOUNT_ENVIRONMENTS: return { environments: [] };
    case M.LIST_ACCOUNT_ROUTES: return { computers: [] };
    case M.LIST_ACCOUNT_DEVICES: return { clients: [] };
    case M.CLOUD_BILLING_ENTITLEMENTS: return ok({ entitlements: [{ offerId: "cloud-workspace-standard-v1", status: "active", paidThrough: at + 20 * day }] });
    case M.CLOUD_BILLING_SUMMARY: return ok({ currency: "usd", status: "active", periodStart: at - 10 * day, periodEnd: at + 20 * day, basePriceMicros: 40000000, includedProviderCostMicros: 35000000, providerCostMicros: 12340000, storageCostMicros: 750000, includedUsedMicros: 12340000, includedRemainingMicros: 22660000, overageProviderCostMicros: 0, overageChargeMicros: 0, overageCapMicros: 50000000, markupBasisPoints: 500, currentInvoiceEstimateMicros: 40000000, usageProvisional: true, plan: { planId: "cloud", planName: "Cloud", priceMicros: 20000000, trial: false, renewsAt: at + 20 * day, includedMachineMinutes: 10000, usedMachineMinutes: 2400, remainingMachineMinutes: 7600, extraMachineMinutes: 0, extraChargeMicros: 0, overageCapMicros: 50000000, payAsYouGo: true, usageHold: false, defaultMachineRate: 4, maxVcpus: 4, maxMemoryMib: 16384 } });
    case M.CLOUD_BILLING_USAGE: return ok({ items: [], nextCursor: null });
    case M.CLOUD_PREPAID_BALANCE: return ok({ available: true, creditCents: 2500, debitCents: 0, currency: "usd" });
    case M.CLOUD_PROJECTS: return ok({ projects: [project] });
    case M.CLOUD_GITHUB: return ok({ configured: true, canManageInstallations: true, user: { login: "developer" }, installations: [], repositories: [] });
    case M.CLOUD_IMAGE: return ok({ state: "ready", generation: "1", providerId: "boxd", runtimeVersion: "1", repositories: [{ projectId: "project", displayName: project.displayName, defaultBranch: "main", sourceCommit: "abc123" }], builds: [], builtAt: at, updatedAt: at, storage: null });
    case M.CLOUD_CONTEXT: return { accountId, projects: [{ projectId: "project", providerId: "boxd", displayName: project.displayName, defaultBranch: "main", prepared: true }], agentCatalog: { providers: [{ id: "codex", name: "Codex", defaultModel: "default", models: [{ id: "default", label: "Default" }] }] } };
    case "CloudComputerControl": return [{ deviceId: "remote", name: "Desktop", platform: "macos", alwaysAllowed: false, connected: true }];
    case M.CLOUD_WORKSPACES: return { accountId, workspaces: [] };
    case M.LIST_HARNESSES: return [{ id: "codex", name: "Codex", installed: true, enabled: true }, { id: "claude-code", name: "Claude Code", installed: true, enabled: true }];
    case M.GET_ANALYTICS_SETTINGS: return { enabled: false, configured: true };
    case M.GET_TITLE_SETTINGS: return { harness: "codex", model: null };
    case M.GET_COMMAND_SANDBOX: return { enabled: true };
    case M.GET_WORKTREE_SETTINGS: return { settings: { useCustomDirectory: false }, defaultDirectory: "/workspace/worktrees", effectiveDirectory: "/workspace/worktrees" };
    case M.GET_CUSTOM_ACP_AGENTS: return { revision: 1, agents: [] };
    case M.GET_CLAUDE_CONNECTION: return { enabled: false, status: "disconnected" };
    case M.LIST_PAIRINGS: return [];
    case M.BROWSER_ACCESS_STATUS: return { running: false };
    case M.RELAY_ACCESS_STATUS: return { running: false };
    case M.DIRECT_ACCESS_STATUS: return { running: false };
    case M.PROJECT_DEFAULT_PARENT: return "/workspace";
    case M.PROJECT_GITHUB_STATUS: return { installed: true, authenticated: true, login: "developer" };
    case M.PROJECT_GITHUB_REPOS: return { repositories: [], hasMore: false };
    case M.LIST_FOLDERS: return { path: "/workspace", parent: "/", entries: [] };
    case M.LIST_WORKSPACE_DIRECTORY: return { directory: "", entries: [{ path: "src", name: "src", kind: "directory", ignored: false, readOnly: false }, { path: "README.md", name: "README.md", kind: "file", ignored: false, readOnly: false }], truncated: false };
    case M.GET_GIT_WORKSPACE: return git;
    case M.LIST_GIT_HISTORY: return { commits: [{ sha: "a123456789", parentShas: [], subject: "Align the workspace with desktop", authorName: "Developer", authorEmail: "developer@example.invalid", authoredAt: now, refs: [{ kind: "branch", label: "web-parity" }] }], headSha: "a123456789", totalCount: 1, nextCursor: null };
    case "ListExternalChats": return [{ id: "imported", provider: "codex", title: "Review the workspace", preview: "Check the shared desktop controls", projectPath: "/workspace/zuse", projectName: "zuse", updatedAt: at, available: true }];
    case "UsageOverview": return { bucket: "day", generatedAt: now, summary, sessionCount: 8, previousSummary: summary, previousSessionCount: 8, groups: [{ ...group, key: now.slice(0, 10) }], bySource: [group], byModel: [{ ...group, label: "GPT-5.3 Codex" }], byProject: [{ ...group, label: "zuse" }], previousBySource: [], previousByModel: [], previousByProject: [], sources: [{ id: "codex", label: "Codex", detected: true, recordCount: 24, paths: [], warning: null }] };
    case "UsageSessions": return { rows: [group], total: 1, nextOffset: null };
    default: return undefined;
  }
}
