// Agent and model catalogs per execution device, and the run config a send would carry.
import { refreshHarnesses, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import type { Chat, Harness, Space } from "@/core/protocol";
import { state } from "@/core/store";
import { setView, view } from "@/core/view";
import { area } from "@/features/connection/status";
import { CLOUD_DEVICE, cloudListing, cloudPick, cloudTarget, openCloud, setCloudPick } from "./cloudCatalog";
import { resolveModel } from "./cloudLaunch";
import { chatProvider, CONNECTION, toWire, wireHarness, without } from "@/ui/harness";
import { createEffect, createRoot, createStore, reconcile, untrack } from "solid-js";

export const ACCOUNT_OPTION = "zuseAgentAccount";
export const pickerLabelKey = (harness: string, account?: string) => account ? `${harness}/${account}` : harness;
const [labels, setLabels] = createStore<Record<string, Loadable<Record<string,string>>>>({});
export function pickerLabels(device: string | null | undefined) {
  if (device === CLOUD_DEVICE) return undefined;
  const key = isLocal(device) ? "local" : device!;
  const request = `labels:${key}`;
  if (state.connection.kind === "connected" && !requested.has(request)) {
    requested.add(request);
    const epoch = state.epoch;
    queueMicrotask(() => { void rpc.call<Record<string,string>>(M.LIST_PICKER_LABELS, targetParams(device)).then(
      value => {if(state.epoch === epoch) setLabels(d => {d[key] = {status:"ready",value};});},
      error => {if(state.epoch === epoch) setLabels(d => {d[key] = {status:"error",message:errorText(error)};});}
    ); });
  }
  return labels[key];
}
export async function setPickerLabel(key: string, label: string) {
  const device = targetDeviceId();
  const value = await rpc.call<Record<string,string>>(M.SET_PICKER_LABEL, {key,label,...targetParams(device)});
  setLabels(d => {d[isLocal(device) ? "local" : device!] = {status:"ready",value};});
}

export interface ChatAccount { id: string; harness: string; email?: string | null; displayName?: string | null; organization?: string | null; active: boolean; switchable?: boolean }
export const accountLabel = (account: ChatAccount) => {
  const name = account.email || account.displayName || `Account ${account.id.slice(0, 6)}`;
  return account.organization ? `${name} · ${account.organization}` : name;
};
export interface ModelOptionChoice { id: string; label: string }
export interface ModelOption { id: string; label: string; choices: ModelOptionChoice[]; defaultChoice: string }
export interface Model { id: string; label: string; description?: string | null; reasoningLevels?: string[]; options?: ModelOption[] }
export interface HarnessInfo extends Harness {
  reasoningLevels?: string[];
  supportsSteering?: boolean;
  steeringMode?: string;
}

export type Loadable<T> = { status: "loading" } | { status: "ready"; value: T } | { status: "error"; message: string };

export type Sandbox = "workspace-write" | "auto" | "danger-full-access";
export const SANDBOXES: Sandbox[] = ["workspace-write", "auto", "danger-full-access"];

/** Composer memory for new chats, persisted with the web preferences. */
export interface ComposerDefaults {
  harness?: string;
  connection?: string;
  models: Record<string, { id: string; label: string }>;
  reasoning: Record<string, string>;
  options: Record<string, Record<string, string>>;
  favorites: string[];
  sandbox?: Sandbox;
  /** The cloud computer size new chats start on. */
  cloudSize?: string;
}
const emptyDefaults: ComposerDefaults = { models: {}, reasoning: {}, options: {}, favorites: [] };
const CLAUDE = "claude-code";
const PROXY = "cliproxyapi";

export function defaults(): ComposerDefaults {
  const raw = view.preferences.composerDefaults as Partial<ComposerDefaults> | undefined;
  return { ...emptyDefaults, ...(raw ?? {}) };
}
export function updateDefaults(change: (draft: ComposerDefaults) => void) {
  setView(draft => {
    const next = JSON.parse(JSON.stringify({ ...emptyDefaults, ...(draft.preferences.composerDefaults ?? {}) })) as ComposerDefaults;
    change(next);
    draft["preferences"]!["composerDefaults"] = next;
  });
}
export function rememberHarness(memory: ComposerDefaults, harness: string) {
  memory.harness = harness;
  if (harness === CLAUDE) memory.connection = "direct";
  else delete memory.connection;
}
export const pinnedDefault = (provider: string, model: string, label: string) => ({ provider, model, label, ...(provider === CLAUDE ? { connection: "direct" } : {}) });

function savedChoices() {
  const pin = view.preferences.defaultModel;
  const memory = defaults();
  const saved = [pin && { harness: pin.provider, model: pin.model, connection: pin.connection }, memory.harness && { harness: memory.harness, model: memory.models[memory.harness]?.id, connection: memory.connection }];
  return saved.flatMap((c) => (c ? [{ harness: c.harness, model: c.model, recorded: c.harness !== CLAUDE || !!c.connection }] : []));
}

function newChatChoices() {
  const saved = savedChoices();
  const picked = catalog.draft.harness ? [{ harness: catalog.draft.harness, model: undefined, recorded: true }] : [];
  return [...picked, ...saved];
}

/** What the new-chat canvas has picked so far; existing chats read their saved config instead. */
export interface DraftConfig {
  accountId?: string;
  accountDeviceId?: string | null;
  accountHarness?: string;
  harness?: string;
  model?: string;
  reasoning?: string;
  sandbox?: Sandbox;
  plan: boolean;
  /** Host for a project-less chat. */
  deviceId?: string;
  /** The user chose to work without a project. */
  noProject: boolean;
}

interface CatalogState {
  /** Harness lists for devices other than the connected engine. */
  harnesses: Record<string, Loadable<HarnessInfo[]>>;
  models: Record<string, Loadable<Model[]>>;
  /** Models turned off in Settings: never listed, but a chat already on one keeps its reasoning levels and options. */
  hiddenModels: Record<string, Model[]>;
  accounts: Record<string, Loadable<ChatAccount[]>>;
  draft: DraftConfig;
  saving: Record<string, boolean>;
}

const [catalog, setCatalog] = createStore<CatalogState>({ harnesses: {}, models: {}, hiddenModels: {}, accounts: {}, draft: { plan: false, noProject: false }, saving: {} });
export { catalog,setCatalog };

const isLocal = (deviceId: string | null | undefined) => !deviceId || deviceId === state.localDeviceId;
const targetParams = (deviceId: string | null | undefined) => (isLocal(deviceId) ? {} : { targetDeviceId: deviceId });
const errorText = (error: unknown) => (error instanceof Error ? error.message : String(error));

// Loads start outside the reading computation, once per key until the next connection.
const requested = new Set<string>();
const loads = new Map<string, number>();
/** Sets aside the rows the engine marks hidden and returns the ones to offer. */
function shownModels(key: string, rows: (Model & { hidden?: boolean })[], current: () => boolean): Model[] {
  if (current()) setCatalog(draft => { draft.hiddenModels[key] = rows.filter(row => row.hidden); });
  return rows.filter(row => !row.hidden);
}
function load<T>(domain: "harnesses" | "models" | "accounts", key: string, method: string, params: Record<string, unknown>, force = false) {
  const id = `${domain}:${key}`;
  if (state.connection.kind !== "connected" || (requested.has(id) && !force)) return;
  requested.add(id);
  const call = (loads.get(id) ?? 0) + 1;
  loads.set(id, call);
  // Revalidation keeps loaded rows on screen until the fresh list lands.
  const stale = untrack(() => catalog[domain][key]?.status === "ready");
  queueMicrotask(() => {
    if (!stale) setCatalog(draft => { draft[domain]![key] = { status: "loading" }; });
    rpc.call<T[] | { accounts: T[] }>(method, params).then(reply => Array.isArray(reply) ? reply : reply.accounts).then(rows => domain === "models" ? shownModels(key, rows as never, () => loads.get(id) === call) as T[] : rows).then(
      (rows) =>
        loads.get(id) !== call ? undefined :
        // Unchanged rows keep their identity so open lists and menus stay put.
        catalog[domain][key]?.status === "ready"
          ? setCatalog(draft => { { const next = rows as never; if (draft[domain]![key]!["value" as never] == null) draft[domain]![key]!["value" as never] = next; else reconcile(next, "id")(draft[domain]![key]!["value" as never]); } })
          : setCatalog(draft => { draft[domain]![key] = { status: "ready", value: rows as never }; }),
      (error) => loads.get(id) === call && setCatalog(draft => { draft[domain]![key] = { status: "error", message: errorText(error) }; }),
    );
  });
}
// One effect, request memory first: readers re-run as soon as the lists clear and must be able to load again.
createRoot(() => {
  createEffect(() => state.epoch, () => {
    requested.clear();
    setCatalog(draft => { draft.accounts = {}; });
    (() => {
      setCatalog(draft => { { const next = {}; if (draft["harnesses"] == null) draft["harnesses"] = next; else reconcile(next)(draft["harnesses"]); } });
      setCatalog(draft => { { const next = {}; if (draft["models"] == null) draft["models"] = next; else reconcile(next)(draft["models"]); } });
    })();
  }, { defer: true });
  createEffect(() => area.mode === "owner" && !view.preferences.claudeProxyAdopted && state.harnesses.some((h) => h.claudeDefault === true), (legacy) => {
    if (legacy) adoptClaudeProxy();
  });
});

function adoptClaudeProxy() {
  const recorded = savedChoices().some((c) => c.harness === CLAUDE && c.recorded);
  updateDefaults((d) => {
    if (!recorded && (!d.harness || d.harness === CLAUDE)) d.harness = PROXY;
    for (const memory of [d.models, d.reasoning, d.options] as Record<string, unknown>[]) {
      for (const key of Object.keys(memory)) if (key === CLAUDE || key.startsWith(`${CLAUDE}|`)) memory[PROXY + key.slice(CLAUDE.length)] ??= memory === d.options ? without(d.options[key]!, ACCOUNT_OPTION) : memory[key];
    }
  });
  setView(draft => {
    const chosen = draft.preferences.defaultModel;
    if (!recorded && chosen?.provider === CLAUDE) chosen.provider = PROXY;
    draft.preferences.claudeProxyAdopted = true;
  });
}

export function harnessList(deviceId: string | null | undefined, force = false): Loadable<HarnessInfo[]> {
  const cloud = cloudListing(deviceId, force);
  if (cloud) return cloud.status === "ready" ? { status: "ready", value: cloud.value.harnesses } : cloud;
  if (isLocal(deviceId)) {
    if (force) void refreshHarnesses();
    return state.harnesses.length ? { status: "ready", value: state.harnesses as HarnessInfo[] } : { status: "loading" };
  }
  load<HarnessInfo>("harnesses", deviceId!, M.LIST_HARNESSES, targetParams(deviceId), force);
  return catalog.harnesses[deviceId!] ?? { status: "loading" };
}

export function accountList(deviceId: string | null | undefined, force = false): Loadable<ChatAccount[]> {
  // The harness list's refresh already covers the cloud's accounts.
  const cloud = cloudListing(deviceId);
  if (cloud) return cloud.status === "ready" ? { status: "ready", value: cloud.value.accounts } : cloud;
  const key = isLocal(deviceId) ? "local" : deviceId!;
  load<ChatAccount>("accounts", key, M.LIST_AGENT_ACCOUNTS, { forceUsage: false, ...targetParams(deviceId) }, force);
  return catalog.accounts[key] ?? { status: "loading" };
}

export function modelList(deviceId: string | null | undefined, harness: string, force = false): Loadable<Model[]> {
  const cloud = cloudListing(deviceId);
  if (cloud) return cloud.status === "ready" ? { status: "ready", value: cloud.value.models[harness] ?? [] } : cloud;
  const key = `${isLocal(deviceId) ? "local" : deviceId}|${harness}`;
  load<Model>("models", key, M.LIST_MODELS, { harness, force, includeHidden: true, ...targetParams(deviceId) }, force);
  return catalog.models[key] ?? { status: "loading" };
}
/** The model a pick names, including one turned off in Settings since. */
function pickedModel(deviceId: string | null | undefined, harness: string, models: Model[], id: string | null | undefined): Model | undefined {
  const same = (model: Model) => model.id === id;
  return models.find(same) ?? (cloudListing(deviceId) ? undefined : catalog.hiddenModels[`${isLocal(deviceId) ? "local" : deviceId}|${harness}`]?.find(same));
}

/** Agents this device offers: installed and enabled. The mock agent only shows when nothing else exists. */
export function offeredHarnesses(list: HarnessInfo[]): HarnessInfo[] {
  const real = list.filter((h) => h.id !== "mock");
  const visible = real.length ? real : list;
  return visible.filter((h) => h.installed !== false && h.enabled !== false);
}

export const REASONING_LABELS: Record<string, string> = {
  minimal: "Minimal", low: "Low", medium: "Medium", high: "High", xhigh: "X-High",
  max: "Max", ultra: "Ultra", ultracode: "Ultracode", ultrathink: "Ultrathink", persistent: "Persistent (24h)",
};
export const reasoningLabel = (level: string) => REASONING_LABELS[level] ?? level;

export function defaultReasoning(ladder: string[]): string | undefined {
  if (ladder.includes("high")) return "high";
  if (ladder.includes("medium")) return "medium";
  return ladder[0];
}
export function clampReasoning(level: string | null | undefined, ladder: string[]) {
  return level && ladder.includes(level) ? level : defaultReasoning(ladder);
}

/** The option choice that means "fast", and its opposite. */
export function fastModeValues(option: ModelOption): { on: string; off: string } | null {
  const has = (id: string) => option.choices.some((c) => c.id === id);
  let on: string;
  if ((option.id === "fastMode" || option.id === "fast_mode") && has("on")) on = "on";
  else if (option.id === "fast" && has("true")) on = "true";
  else if (has("fast")) on = "fast";
  else return null;
  const off = option.defaultChoice !== on && has(option.defaultChoice) ? option.defaultChoice : option.choices.find((c) => c.id !== on)?.id;
  return off ? { on, off } : null;
}
export function effortOption(model: Model): ModelOption | undefined {
  return model.options?.find((o) => ["effort", "reasoning", "reasoning_effort"].includes(o.id) && o.choices.length > 1);
}
export function offeredOptions(model: Model | undefined, picks: Record<string, unknown>): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [id, value] of Object.entries(picks)) {
    if (typeof value !== "string") continue;
    if (id === ACCOUNT_OPTION || id === CONNECTION || !model || model.options?.some((o) => o.id === id && o.choices.some((c) => c.id === value))) out[id] = value;
  }
  return out;
}

/** "Approve for me" needs the agent's own automatic approver. */
export function automaticReviewSupported(harness: string | undefined) {
  return !harness || ["claude-code", "codex", "antigravity", "mock"].includes(wireHarness(harness));
}
export function effectiveSandbox(level: Sandbox, harness: string | undefined): Sandbox {
  return level === "auto" && !automaticReviewSupported(harness) ? "workspace-write" : level;
}
export function planAvailable(harness: string | undefined) {
  // Cloud chats don't take plan mode.
  if (openCloud || cloudTarget()) return false;
  return !harness || !["pi", "muse"].includes(wireHarness(harness));
}

export const selectedChat = (): Chat | undefined => (view.selectedChatId ? state.chats[view.selectedChatId] : undefined);

export function spaceName(space: Space) {
  return space.name?.trim() || space.path.replace(/\/+$/, "").split("/").pop() || space.path;
}

/** The project a new chat starts in: the sidebar's pick, unless the user opted out. */
export function draftSpace(): Space | undefined {
  if (catalog.draft.noProject || !view.draftProjectPath) return undefined;
  const matches = Object.values(state.spaces).filter((s) => s.path === view.draftProjectPath);
  return matches.find((s) => s.deviceId === catalog.draft.deviceId) ?? matches.find((s) => s.deviceId === state.localDeviceId) ?? matches[0];
}

/** The device the next run executes on. */
export function targetDeviceId(): string | null {
  const chat = selectedChat();
  if (chat) return chat.deviceId;
  if (cloudTarget()) return CLOUD_DEVICE;
  return draftSpace()?.deviceId ?? catalog.draft.deviceId ?? state.localDeviceId;
}

export { deviceOnline } from "@/core/util";

export interface Resolved {
  harness?: string;
  harnessInfo?: HarnessInfo;
  model?: Model;
  modelId?: string;
  modelLabel?: string;
  reasoning?: string;
  ladder: string[];
  options: Record<string, string>;
  sandbox: Sandbox;
  plan: boolean;
  /** Nothing runnable once the catalog has loaded. */
  noAgents: boolean;
  leftToComputer: boolean;
  loading: boolean;
  locked: boolean;
}

const modelKey = (harness: string, model: string | undefined) => `${harness}|${model ?? ""}`;

export function resolve(): Resolved {
  const chat = selectedChat();
  const device = targetDeviceId();
  const list = harnessList(device);
  const ready = list.status === "ready" ? list.value : undefined;
  const offered = ready ? offeredHarnesses(ready) : [];
  const memory = defaults();
  const config = cloudPick(chat?.id) ?? chat?.config ?? null;
  const launching = !chat && cloudTarget();
  let harness: string | undefined;
  let choice: ReturnType<typeof newChatChoices>[number] | undefined;
  let unrecordedClaude = false;
  if (chat) harness = chatProvider(config) ?? undefined;
  else {
    const choices = newChatChoices();
    choice = choices.find((c) => !ready || offered.some((o) => o.id === c.harness));
    const listing = launching ? cloudListing(CLOUD_DEVICE) : null;
    const defaultsTo = listing?.status === "ready" ? listing.value.defaults : undefined;
    harness = choice?.harness ?? (offered.find(o => defaultsTo?.[o.id]) ?? offered[0])?.id;
    const marked = !launching && offered.some((h) => h.id === PROXY && h.claudeDefault === true);
    unrecordedClaude = launching ? false : choice ? choice.harness === CLAUDE && !choices.some((c) => c.harness === CLAUDE && c.recorded) : harness === CLAUDE || (harness === PROXY && marked);
    if (unrecordedClaude && marked) harness = PROXY;
  }
  const harnessInfo = ready?.find((h) => h.id === harness);
  const models = harness ? modelList(device, harness) : undefined;
  const catalogModels = models?.status === "ready" ? models.value : undefined;
  const explicit = chat ? config?.model ?? undefined : catalog.draft.model ?? (choice?.harness === harness ? choice?.model : undefined) ?? (view.preferences.defaultModel?.provider === harness ? view.preferences.defaultModel?.model : undefined) ?? (harness ? memory.models[harness]?.id : undefined);
  const model = catalogModels ? (launching ? launchModel(harness, catalogModels, explicit) : explicit ? pickedModel(device, harness!, catalogModels, explicit) : catalogModels[0]) : undefined;
  const modelId = model?.id ?? (launching ? undefined : explicit);
  const modelLabel = model?.label ?? (harness && explicit && !launching ? memory.models[harness]?.label ?? explicit : undefined);
  const ladder = model?.reasoningLevels?.length ? model.reasoningLevels : model ? harnessInfo?.reasoningLevels ?? [] : [];
  const pickedReasoning = chat
    ? config?.reasoning ?? undefined
    : catalog.draft.reasoning ?? (harness ? memory.reasoning[modelKey(harness, modelId)] ?? memory.reasoning[harness] : undefined);
  const reasoning = model ? clampReasoning(pickedReasoning, ladder) : pickedReasoning;
  const options = offeredOptions(model, chat ? config?.modelOptions ?? {} : harness ? memory.options[modelKey(harness, modelId)] ?? {} : {});
  if (!chat && catalog.draft.accountDeviceId === device && catalog.draft.accountHarness === harness && catalog.draft.accountId) options[ACCOUNT_OPTION] = catalog.draft.accountId;
  const savedSandbox = (chat ? (config?.sandbox === "read-only" ? "workspace-write" : config?.sandbox) : catalog.draft.sandbox ?? memory.sandbox) as Sandbox | undefined;
  const sandbox = effectiveSandbox(SANDBOXES.includes(savedSandbox as Sandbox) ? savedSandbox! : "workspace-write", harness);
  return {
    harness,
    harnessInfo,
    model,
    modelId,
    modelLabel,
    reasoning,
    ladder,
    options,
    sandbox,
    plan: openCloud || launching ? false : chat ? chat.config?.plan === true : catalog.draft.plan,
    noAgents: !chat && !!ready && offered.length === 0,
    leftToComputer: unrecordedClaude,
    loading: !ready || (!!harness && models?.status === "loading"),
    // Desktop lets a live chat hand off to another agent; only archived chats are fixed.
    locked: !!chat?.archived,
  };
}

/** A new cloud chat's model: the chosen one while it's offered, else the agent's default, which never spends credits. */
function launchModel(harness: string | undefined, models: Model[], wanted: string | undefined) {
  const listing = cloudListing(CLOUD_DEVICE);
  const fallback = harness && listing?.status === "ready" ? listing.value.defaults[harness] : undefined;
  return (wanted && harness ? resolveModel(harness, models, wanted) : undefined) ?? models.find(model => model.id === fallback);
}

/** The ChatConfig recorded on createChat and setChatConfig. */
export function chatConfig(r: Resolved) {
  if (!r.harness) return null;
  const wire = r.leftToComputer ? toWire(CLAUDE, { ...r.options, [CONNECTION]: "computer" }) : toWire(r.harness, r.options);
  return { model: r.modelId ?? null, reasoning: r.reasoning ?? null, sandbox: r.sandbox, plan: r.plan, ...wire };
}

/** What a new chat on this row would run with: the current pick as it stands, any other with its remembered settings. */
export function resolveRow(harnessInfo: HarnessInfo, model: Model, accountId?: string): Resolved {
  const current = resolve();
  const harness = harnessInfo.id;
  if (current.harness === harness && current.modelId === model.id) return current;
  const memory = defaults();
  const key = modelKey(harness, model.id);
  const ladder = model.reasoningLevels?.length ? model.reasoningLevels : harnessInfo.reasoningLevels ?? [];
  return {
    ...current, harness, harnessInfo, model, modelId: model.id, modelLabel: model.label, ladder,
    reasoning: clampReasoning(memory.reasoning[key] ?? memory.reasoning[harness], ladder),
    options: { ...offeredOptions(model, memory.options[key] ?? {}), ...(accountId ? { [ACCOUNT_OPTION]: accountId } : {}) },
    sandbox: effectiveSandbox(catalog.draft.sandbox ?? memory.sandbox ?? "workspace-write", harness),
    plan: catalog.draft.plan && planAvailable(harness),
    leftToComputer: current.leftToComputer && current.harness === harness,
  };
}

/** The config each picked model's chat starts with; null while a picked model is not in the catalog. */
export function pickConfig(pick: { harness: string; model: string; accountId?: string }) {
  const device = targetDeviceId();
  const list = harnessList(device);
  const models = modelList(device, pick.harness);
  const info = list.status === "ready" ? list.value.find(h => h.id === pick.harness) : undefined;
  const model = models.status === "ready" ? models.value.find(m => m.id === pick.model) : undefined;
  if (!info || !model) return null;
  const row = resolveRow(info, model, pick.accountId);
  return chatConfig({ ...row, options: { ...row.options, ...(pick.accountId ? { [ACCOUNT_OPTION]: pick.accountId } : {}) } });
}

/** Remember a setting for a model that is not the current pick. */
export function changeModelMemory(harness: string, model: string, change: { reasoning?: string; option?: { id: string; value: string; isDefault: boolean } }) {
  updateDefaults(d => {
    const key = modelKey(harness, model);
    if (change.reasoning !== undefined) d.reasoning[key] = change.reasoning;
    if (!change.option) return;
    const picks = (d.options[key] ??= {});
    if (change.option.isDefault) delete picks[change.option.id];
    else picks[change.option.id] = change.option.value;
  });
}

/** Persist a change to the selected chat's saved config, or remember it for the next new chat. */
export async function changeConfig(change: { accountId?: string | null; harness?: string; model?: string; reasoning?: string; option?: { id: string; value: string; isDefault: boolean }; sandbox?: Sandbox; plan?: boolean }): Promise<void> {
  const chat = selectedChat();
  const r = resolve();
  if (!chat) {
    const harness = change.harness ?? r.harness;
    if (change.harness !== undefined) setCatalog(draft => { Object.assign(draft["draft"]!, change.harness === r.harness ? { harness: change.harness } : { harness: change.harness, model: undefined, reasoning: undefined, accountId: undefined }); });
    if (change.accountId !== undefined) setCatalog(draft => { draft.draft.accountId = change.accountId ?? undefined; draft.draft.accountDeviceId = targetDeviceId(); draft.draft.accountHarness = harness; });
    if (change.harness) updateDefaults((d) => rememberHarness(d, change.harness!));
    if (change.model !== undefined && harness) {
      const models = modelList(targetDeviceId(), harness);
      const label = models.status === "ready" ? models.value.find((m) => m.id === change.model)?.label ?? change.model : change.model;
      setCatalog(draft => { Object.assign(draft["draft"]!, { model: change.model, reasoning: undefined }); });
      updateDefaults((d) => (d.models[harness] = { id: change.model!, label }));
    }
    if (change.reasoning !== undefined && harness) {
      setCatalog(draft => { draft["draft"]!["reasoning"] = change.reasoning; });
      updateDefaults((d) => {
        d.reasoning[modelKey(harness, change.model ?? r.modelId)] = change.reasoning!;
        d.reasoning[harness] = change.reasoning!;
      });
    }
    if (change.option && harness && (change.model ?? r.modelId)) {
      const { id, value, isDefault } = change.option;
      updateDefaults((d) => {
        const picks = (d.options[modelKey(harness, change.model ?? r.modelId)] ??= {});
        if (isDefault) delete picks[id];
        else picks[id] = value;
      });
    }
    if (change.sandbox !== undefined) {
      setCatalog(draft => { draft["draft"]!["sandbox"] = change.sandbox; });
      updateDefaults((d) => (d.sandbox = change.sandbox));
    }
    if (change.plan !== undefined) setCatalog(draft => { draft["draft"]!["plan"] = change.plan!; });
    return;
  }
  const base = chatConfig(r);
  if (!base) throw new Error("Choose an agent before changing this chat's settings.");
  const next = { ...base, harness: r.harness!, modelOptions: { ...r.options } };
  if (change.harness !== undefined && change.harness !== next.harness) {
    next.harness = change.harness;
    next.model = null;
    next.reasoning = null;
    next.modelOptions = {};
  }
  if (change.accountId !== undefined) {
    if (change.accountId === null) delete next.modelOptions[ACCOUNT_OPTION];
    else next.modelOptions[ACCOUNT_OPTION] = change.accountId;
  }
  if (change.model !== undefined) next.model = change.model;
  if (change.reasoning !== undefined) next.reasoning = change.reasoning;
  if (change.option) {
    if (change.option.isDefault) delete next.modelOptions[change.option.id];
    else next.modelOptions[change.option.id] = change.option.value;
  }
  if (change.sandbox !== undefined) next.sandbox = change.sandbox;
  if (change.plan !== undefined) next.plan = change.plan!;
  const models = modelList(chat.deviceId, next.harness);
  const target = models.status === "ready" ? pickedModel(chat.deviceId, next.harness, models.value, next.model) : undefined;
  if (target) {
    const info = next.harness === r.harness ? r.harnessInfo : (harnessList(chat.deviceId) as { value?: HarnessInfo[] }).value?.find((h) => h.id === next.harness);
    const ladder = target.reasoningLevels?.length ? target.reasoningLevels : info?.reasoningLevels ?? [];
    if (ladder.length) next.reasoning = clampReasoning(next.reasoning, ladder) ?? null;
    next.modelOptions = offeredOptions(target, next.modelOptions);
  }
  if (change.sandbox !== undefined) updateDefaults((d) => (d.sandbox = change.sandbox));
  if (openCloud) {
    // The server owns this chat's settings: the choice goes with the next message.
    setCloudPick(chat.id, { harness: next.harness, model: next.model, reasoning: next.reasoning, modelOptions: next.modelOptions, sandbox: next.sandbox });
    return;
  }
  setCatalog(draft => { draft["saving"]![chat.id] = true; });
  try {
    await rpc.call(M.MUTATE, {
      op: "setChatConfig",
      chatId: chat.id,
      targetDeviceId: chat.deviceId,
      config: { ...(chat.config ?? {}), ...next, ...toWire(next.harness, next.modelOptions) },
      expectedConfig: { deviceId: chat.deviceId, config: chat.config ?? null },
    });
  } finally {
    setCatalog(draft => { draft["saving"]![chat.id] = false; });
  }
}

/** Every picker open revalidates: the enabled agents and their models move under the cache. */
export function revalidateCatalog() {
  const device = targetDeviceId();
  accountList(device, true);
  const list = harnessList(device, true);
  if (list.status !== "ready") return;
  for (const h of offeredHarnesses(list.value)) modelList(device, h.id, true);
}
