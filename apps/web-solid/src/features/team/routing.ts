// Which models and keys a workspace's cloud chats may use, and each member's share of its machine minutes
// (crates/viewport/src/cloud_repositories/connections.rs, cloud_billing_view/member_limits.rs).

export interface ModelPolicy { revision: number; allowPersonalKeys: boolean; allowedModels: string[]; creditCatalog?: unknown }
export interface ModelGroup { provider: string; name: string; models: { id: string; label: string }[] }
interface Catalog { providers?: { id?: string; name?: string; models?: { id?: string; label?: string }[] }[] }

/** Models by provider across catalogs, each once. These are the ids the policy matches. */
export function modelGroups(catalogs: readonly unknown[]): ModelGroup[] {
  const groups: ModelGroup[] = [];
  for (const catalog of catalogs) {
    const providers = (catalog as Catalog | null)?.providers;
    for (const provider of Array.isArray(providers) ? providers : []) {
      if (!provider.id) continue;
      let group = groups.find(row => row.provider === provider.id);
      if (!group) groups.push(group = { provider: provider.id, name: provider.name ?? provider.id, models: [] });
      for (const model of provider.models ?? []) {
        if (model.id && !group.models.some(row => row.id === model.id)) group.models.push({ id: model.id, label: model.label || model.id });
      }
    }
  }
  return groups.filter(group => group.models.length);
}
/** The catalogs a `CloudContext` reply carries: the account's, then each computer provider's. */
export const contextCatalogs = (context: { agentCatalog?: unknown; providerAgentCatalogs?: Record<string, unknown> | null } | null): unknown[] =>
  [context?.agentCatalog, ...Object.values(context?.providerAgentCatalogs ?? {})];
/** Saved models no catalog lists any more, so they stay removable. */
export const unlisted = (groups: readonly ModelGroup[], allowed: readonly string[]) => allowed.filter(id => !groups.some(group => group.models.some(model => model.id === id)));
export const modelLabel = (groups: readonly ModelGroup[], id: string) => groups.flatMap(group => group.models).find(model => model.id === id)?.label ?? id;
/** "Every model", or up to two names and a count of the rest. */
export function allowedSummary(groups: readonly ModelGroup[], allowed: readonly string[]): string {
  if (!allowed.length) return "Every model";
  return allowed.slice(0, 2).map(id => modelLabel(groups, id)).join(", ") + (allowed.length > 2 ? ` +${allowed.length - 2}` : "");
}
/** The groups a search leaves, by provider, model name or id; saved ids no catalog lists follow under "Other". */
export function shownGroups(groups: readonly ModelGroup[], allowed: readonly string[], query: string): ModelGroup[] {
  const wanted = query.trim().toLowerCase();
  const has = (text: string) => text.toLowerCase().includes(wanted);
  return [...groups, { provider: "", name: "Other", models: unlisted(groups, allowed).map(id => ({ id, label: id })) }]
    .map(group => ({ ...group, models: has(group.name) ? group.models : group.models.filter(model => has(model.id) || has(model.label)) }))
    .filter(group => group.models.length);
}
/** Checks all of `ids`, or unchecks them when every one already is. */
export const toggleAll = (allowed: readonly string[], ids: readonly string[]): string[] =>
  ids.every(id => allowed.includes(id)) ? allowed.filter(id => !ids.includes(id)) : [...allowed, ...ids.filter(id => !allowed.includes(id))];
/** The picker's footer: "All models allowed", or "3 of 14 allowed". */
export function allowedCount(groups: readonly ModelGroup[], allowed: readonly string[]): string {
  if (!allowed.length) return "All models allowed";
  const known = new Set([...groups.flatMap(group => group.models.map(model => model.id)), ...allowed]);
  return `${allowed.length} of ${known.size} allowed`;
}
export function policyChanged(saved: ModelPolicy, allowPersonalKeys: boolean, allowed: readonly string[]): boolean {
  return saved.allowPersonalKeys !== allowPersonalKeys || [...saved.allowedModels].sort().join("\n") !== [...allowed].sort().join("\n");
}
export function readPolicy(value: unknown): ModelPolicy | null {
  const row = value as Partial<ModelPolicy> | null;
  if (!row || typeof row !== "object") return null;
  return { revision: row.revision ?? 0, allowPersonalKeys: row.allowPersonalKeys !== false, allowedModels: Array.isArray(row.allowedModels) ? row.allowedModels : [], creditCatalog: row.creditCatalog };
}

// API key connections ------------------------------------------------------------------------------------------------

export type KeyScope = "personal" | "workspace";
export type Protocol = "messages" | "responses" | "chat-completions";
export interface KeyRow { connectionId: string; agent: string; owner: KeyScope; priority: number; allowedModels: string[]; endpoint: string | null; protocol: Protocol | null }
export const PROTOCOLS: { value: Protocol | ""; label: string }[] = [
  { value: "", label: "Provider default" }, { value: "messages", label: "Messages" }, { value: "responses", label: "Responses" }, { value: "chat-completions", label: "Chat completions" },
];
/** One scope's keys in the order they are tried; equal priorities keep the server's order. */
export const keysOf = (rows: readonly KeyRow[], scope: KeyScope) => rows.filter(row => row.owner === scope).sort((a, b) => a.priority - b.priority);

const PROVIDERS: Record<string, [name: string, icon: string]> = { claude: ["Anthropic", "claude-mark"], codex: ["OpenAI", "openai-mark"], grok: ["xAI", "grok-mark"] };
export const keyProvider = (agent: string) => PROVIDERS[agent]?.[0] ?? (agent.startsWith("custom-") ? "Custom endpoint" : agent);
export const keyIcon = (agent: string) => PROVIDERS[agent]?.[1] ?? "key-minimalistic";
const serves = (models: readonly string[]) => (!models.length ? "Every model" : models.length <= 2 ? models.join(", ") : `${models.length} models`);
export function keySubtitle(row: KeyRow): string {
  const route = row.endpoint ? `via ${row.endpoint.replace(/^https?:\/\//, "").split("/")[0]}` : "API key";
  return `${keyProvider(row.agent)} ${route} · ${serves(row.allowedModels)}`;
}
export const modelList = (text: string) => text.split(/[,\n]/).map(part => part.trim()).filter(Boolean);

export type KeyUpdate = Record<string, unknown> & { connectionId: string; scope: KeyScope; priority: number };
export const keyUpdate = (row: KeyRow): KeyUpdate => ({ connectionId: row.connectionId, scope: row.owner, priority: row.priority, allowedModels: [...row.allowedModels], endpoint: row.endpoint, protocol: row.protocol });
/** The keys after moving one within its scope, and the priorities that have to be written for it. */
export function moveKey(rows: readonly KeyRow[], scope: KeyScope, index: number, up: boolean): { rows: KeyRow[]; writes: KeyUpdate[] } | null {
  const ordered = keysOf(rows, scope);
  const target = up ? index - 1 : index + 1;
  if (!ordered[index] || !ordered[target]) return null;
  [ordered[index], ordered[target]] = [ordered[target]!, ordered[index]!];
  const next = ordered.map((row, priority) => ({ ...row, priority }));
  return { rows: [...rows.filter(row => row.owner !== scope), ...next], writes: next.filter((row, at) => ordered[at]!.priority !== row.priority).map(keyUpdate) };
}
/** Why a gateway can't be saved yet, or null. A gateway and its protocol come together. */
export const routingProblem = (endpoint: string, protocol: string) =>
  !!endpoint.trim() === !!protocol ? null : endpoint.trim() ? "Choose the protocol your gateway speaks." : "Add the gateway URL, or choose Provider default.";

// Member limits ------------------------------------------------------------------------------------------------------

export interface MemberLimits {
  revision: number;
  defaultMachineMinutes?: number | null;
  overrides: { membershipId: string; machineMinutes: number | null }[];
  usage: { membershipId: string; usedMachineMinutes: number; limitMachineMinutes?: number | null; limited: boolean }[];
}
export interface LimitRow { id: string; name: string; used: number; limit: number | null; custom: boolean; limited: boolean; known: boolean }
const MAX_MINUTES = 10_000_000;

export function readLimits(value: unknown): MemberLimits | null {
  const row = value as Partial<MemberLimits> | null;
  return row && typeof row.revision === "number" ? { revision: row.revision, defaultMachineMinutes: row.defaultMachineMinutes ?? null, overrides: row.overrides ?? [], usage: row.usage ?? [] } : null;
}
/** Every member in roster order, then anyone else with usage or a limit of their own. */
export function limitRows(limits: MemberLimits, members: readonly { id: string; name: string }[]): LimitRow[] {
  const ids = new Set([...members, ...limits.usage.map(row => ({ id: row.membershipId })), ...limits.overrides.map(row => ({ id: row.membershipId }))].map(row => row.id));
  return [...ids].map(id => {
    const usage = limits.usage.find(row => row.membershipId === id);
    const own = limits.overrides.find(row => row.membershipId === id);
    const member = members.find(row => row.id === id);
    const limit = own ? (own.machineMinutes ?? null) : (limits.defaultMachineMinutes ?? null);
    return { id, name: member?.name ?? "Former member", used: usage?.usedMachineMinutes ?? 0, limit, custom: !!own, limited: usage ? usage.limited : limit === 0, known: !!member };
  });
}
/** Typed minutes: blank is no limit (null), anything but a whole number in range is undefined. */
export function parseMinutes(text: string): number | null | undefined {
  const value = text.trim().replaceAll(",", "");
  if (!value) return null;
  return /^\d+$/.test(value) && Number(value) <= MAX_MINUTES ? Number(value) : undefined;
}
export const limitDetail = (row: LimitRow) => (row.custom ? (row.limit === null ? "Own setting" : "Own limit") : "Workspace default");
/** Replaces one member's limit; `undefined` puts them back on the default. */
export const withOverride = (limits: MemberLimits, id: string, minutes: number | null | undefined) =>
  [...limits.overrides.filter(row => row.membershipId !== id).map(row => ({ ...row })), ...(minutes === undefined ? [] : [{ membershipId: id, machineMinutes: minutes }])];
