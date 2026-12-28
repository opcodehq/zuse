// The launch choice of a new cloud chat: which agent runs it, on which model, who pays, and on what computer.
// Ports crates/protocol/src/cloud_launch.rs and crates/ui/src/pickers/cloud/{launch,providers}.rs, with their copy.
import type { ChatAccount, HarnessInfo, Model } from "./catalog";

export type Payer = { kind: "credits" } | { kind: "connection"; connectionId: string | null };
type OfferPayer = { kind: "credits" } | { kind: "connectRequired" } | { kind: "connection"; connectionId: string | null; owner?: string; label?: string | null };
export interface Offer { id: string; agent: string; name: string; payer: OfferPayer; models: Model[]; defaultModel?: string | null }
export interface LaunchChoice { agent: string; model: string; payer: Payer; reasoning: string | null; modelOptions: Record<string, string> }
export interface Preference { agent?: string; model?: string; payer?: Payer; reasoning?: string; modelOptions?: Record<string, string> }
export type Refusal = { kind: "nothingConnected" | "modelUnavailable" | "creditsNeedPick" | "reasoningInvalid" } | { kind: "agentNotConnected"; agent: string } | { kind: "optionInvalid"; option: string };

/** Everything the launch reads from CloudContext, kept loose: older servers leave parts out. */
export interface LaunchContext {
  providerOffers?: Record<string, { offers?: unknown } | null> | null;
  providerAgentCatalogs?: Record<string, { providers?: LegacyAgent[] } | null> | null;
  agentCatalog?: { providers?: LegacyAgent[] } | null;
  agentConnections?: unknown;
  computerCapabilities?: { defaultProvider?: string | null; providers?: ProviderRow[]; computerSizes?: SizeOption[] } | null;
  commandAdmissionVersion?: number | null;
  launchAttachmentHoldVersion?: number | null;
  launchAttachmentLimit?: number | null;
}
interface LegacyAgent { id: string; name: string; defaultModel?: string; models?: Model[] }
interface ProviderRow { id: string; configured?: boolean; managedBaseReady?: boolean; preservesDisk?: boolean; commandAdmissionVersion?: number | null; sizes?: { id?: string; label?: string }[]; unavailableReason?: string | null }
export interface SizeOption { id: string; label: string; vcpus: number; memoryMib: number; available: boolean; requiresPlan?: string | null }

const ZUSE = "zuse";
export const isCreditModel = (model: string) => model.startsWith("managed/") && model.length > "managed/".length;
/** The agent whose subscription a native model id belongs to. */
const nativeAgent = (model: string) => (/^chatgpt\/./.test(model) ? "codex" : /^supergrok\/./.test(model) ? "grok" : null);
/** Who answers for a picked model: credits, or an agent's own connection. Null when nothing could run it. */
function billing(harness: string, model: string): "credits" | { agent: string } | null {
  if (harness !== ZUSE) return { agent: harness };
  if (isCreditModel(model)) return "credits";
  const agent = nativeAgent(model);
  return agent ? { agent } : null;
}
/** The agent whose account pays for a model; null when credits do. */
export function payingAgent(harness: string, model: string): string | null {
  const payer = billing(harness, model);
  return payer && payer !== "credits" ? payer.agent : null;
}
/** Zuse's own harness runs credit models and an agent's native subscription models. */
const listedUnder = (agent: string, model: string) => (agent === ZUSE || nativeAgent(model) === agent ? ZUSE : agent);

const defaultReasoning = (ladder: string[] = []) => ["high", "medium"].find(level => ladder.includes(level)) ?? ladder[0] ?? null;
export function resolveModel(agent: string, models: Model[], id: string): Model | undefined {
  const family = agent === "claude-code" && ["sonnet", "opus", "haiku", "fable"].includes(id) ? `claude-${id}-` : null;
  return models.find(model => model.id === id) ?? (family ? models.find(model => model.id.startsWith(family)) : undefined);
}
const usable = (offer: Offer) => offer.payer.kind !== "connectRequired" && offer.models.length > 0;

export function parseOffers(value: unknown): Offer[] {
  const offers = (value as { offers?: unknown } | null)?.offers;
  if (!Array.isArray(offers)) return [];
  return (offers as Offer[]).filter(offer => offer && typeof offer.agent === "string" && !!offer.payer?.kind && Array.isArray(offer.models));
}

/** Servers without offers: the per-agent catalog, paid by the connection the account has for each agent. */
export function legacyOffers(catalog: { providers?: LegacyAgent[] } | null | undefined, connections: unknown): Offer[] {
  const rows = (Array.isArray(connections) ? connections : []) as { connectionId?: string; agent?: string; state?: string }[];
  const paying = (agent: string) => rows.find(row => row.state === "connected" && row.agent === (agent === "claude-code" ? "claude" : agent))?.connectionId ?? null;
  return (catalog?.providers ?? []).flatMap(provider => {
    const groups = new Map<string, Model[]>();
    for (const model of provider.models ?? []) {
      const payer = billing(provider.id, model.id);
      const key = payer === "credits" ? "credits" : payer?.agent ?? provider.id;
      groups.set(key, [...(groups.get(key) ?? []), model]);
    }
    return [...groups].map(([key, models]): Offer => key === "credits"
      ? { id: "zuse:credits", agent: ZUSE, name: provider.name, payer: { kind: "credits" }, models }
      : { id: `${key}:legacy`, agent: key, name: provider.name, payer: { kind: "connection", connectionId: paying(key) }, models, defaultModel: models.find(model => model.id === provider.defaultModel)?.id ?? models[0]?.id });
  });
}

/** The offers for a new chat on `provider`. */
export function offersIn(context: LaunchContext | null | undefined, provider: string | null): Offer[] {
  const offers = provider ? parseOffers(context?.providerOffers?.[provider]) : [];
  return offers.length ? offers : legacyOffers((provider && context?.providerAgentCatalogs?.[provider]) || context?.agentCatalog, context?.agentConnections);
}

export interface CloudCatalog { harnesses: HarnessInfo[]; models: Record<string, Model[]>; defaults: Record<string, string>; accounts: ChatAccount[] }
/** The model picker's lists. Credit and native subscription models list under Zuse; each still knows who pays. */
export function pickerCatalog(offers: Offer[]): CloudCatalog {
  const out: CloudCatalog = { harnesses: [], models: {}, defaults: {}, accounts: [] };
  for (const offer of offers.filter(usable)) {
    for (const model of offer.models) {
      const id = listedUnder(offer.agent, model.id);
      if (!out.models[id]) {
        out.models[id] = [];
        out.harnesses.push({ id, name: id === ZUSE ? "Zuse" : offer.name, installed: true, enabled: true, supportsSteering: true, steeringMode: "step-boundary" } as HarnessInfo);
      }
      if (!out.models[id]!.some(row => row.id === model.id)) out.models[id]!.push(model);
      if (!out.defaults[id] && offer.defaultModel === model.id) out.defaults[id] = model.id;
    }
    const payer = offer.payer;
    if (payer.kind === "connection" && payer.connectionId && !out.accounts.some(row => row.id === payer.connectionId)) {
      const first = !out.accounts.some(row => row.harness === offer.agent);
      out.accounts.push({ id: payer.connectionId, harness: offer.agent, displayName: payer.label?.trim() || (payer.owner === "workspace" ? "Workspace" : offer.name), active: first, switchable: true });
    }
  }
  // Credits are only spent on a model someone picked, so they are never a default.
  for (const [id, models] of Object.entries(out.models)) out.defaults[id] ??= models.find(model => !isCreditModel(model.id))?.id ?? "";
  return out;
}

/** One entry of the picker for an agent: the account paying there, if there is a choice, and the models it holds. */
export interface AccountGroup { account?: ChatAccount; holds: (model: string) => boolean }
/** An agent's models by the account that pays. Zuse's stay together, except those of an agent with several accounts. */
export function accountGroups(harness: string, models: Model[], accounts: ChatAccount[]): AccountGroup[] {
  const of = (agent: string) => accounts.filter(row => row.harness === agent);
  if (harness !== ZUSE) return of(harness).length ? of(harness).map(account => ({ account, holds: () => true })) : [{ holds: () => true }];
  const split = (model: string) => { const agent = payingAgent(harness, model); return !!agent && of(agent).length > 1; };
  const own = accounts.filter(row => models.some(model => split(model.id) && payingAgent(harness, model.id) === row.harness))
    .map((account): AccountGroup => ({ account, holds: model => payingAgent(harness, model) === account.harness }));
  return own.length && models.every(model => split(model.id)) ? own : [{ holds: model => !split(model) }, ...own];
}

/** What the picker's selection asks for. `account` is the connection picked for the paying agent, if any. */
export function preferenceFor(harness: string, model: string | undefined, account: string | undefined, reasoning?: string, modelOptions?: Record<string, string>): Preference {
  const payer = model ? billing(harness, model) : harness === ZUSE ? null : { agent: harness };
  return {
    agent: payer && payer !== "credits" ? payer.agent : undefined,
    model,
    payer: payer === "credits" ? { kind: "credits" } : payer && account ? { kind: "connection", connectionId: account } : undefined,
    reasoning,
    modelOptions,
  };
}

const refuse = (refusal: Refusal) => ({ refusal });
function pickOffer(offers: Offer[], want: Preference): { offer: Offer } | { refusal: Refusal } {
  const open = offers.filter(usable);
  const connected = (offer: Offer) => offer.payer.kind === "connection";
  const missing = (agent?: string): Refusal =>
    agent && !open.some(offer => offer.agent === agent && connected(offer)) ? { kind: "agentNotConnected", agent } : { kind: open.length ? "modelUnavailable" : "nothingConnected" };
  const answer = (offer: Offer | undefined, refusal: Refusal) => (offer ? { offer } : refuse(refusal));
  const payer = want.payer;
  if (payer) {
    const pays = (offer: Offer) => payer.kind === "credits" ? offer.payer.kind === "credits" : offer.payer.kind === "connection" && offer.payer.connectionId === payer.connectionId;
    return answer(open.find(offer => pays(offer) && (!want.agent || offer.agent === want.agent)), payer.kind === "connection" && want.agent ? { kind: "agentNotConnected", agent: want.agent } : { kind: "modelUnavailable" });
  }
  if (want.model) {
    const having = open.filter(offer => resolveModel(offer.agent, offer.models, want.model!));
    return answer(having.find(offer => !want.agent || offer.agent === want.agent) ?? having[0], missing(want.agent));
  }
  const defaults = open.filter(offer => connected(offer) && offer.defaultModel);
  if (want.agent) return answer(defaults.find(offer => offer.agent === want.agent), missing(want.agent));
  return answer(defaults[0], { kind: open.some(offer => offer.payer.kind === "credits") ? "creditsNeedPick" : "nothingConnected" });
}

/** Turns a preference into one decided launch. Credits are only chosen for an explicitly named credit model. */
export function chooseLaunch(offers: Offer[], want: Preference): { choice: LaunchChoice } | { refusal: Refusal } {
  const picked = pickOffer(offers, want);
  if ("refusal" in picked) return picked;
  const { offer } = picked;
  const id = want.model ?? offer.defaultModel;
  const model = id ? resolveModel(offer.agent, offer.models, id) : undefined;
  if (!model) return refuse({ kind: !want.model && offer.payer.kind === "credits" ? "creditsNeedPick" : "modelUnavailable" });
  const ladder = model.reasoningLevels ?? [];
  if (want.reasoning && !ladder.includes(want.reasoning)) return refuse({ kind: "reasoningInvalid" });
  const modelOptions = want.modelOptions ?? {};
  const bad = Object.entries(modelOptions).find(([name, value]) => !model.options?.some(option => option.id === name && option.choices.some(choice => choice.id === value)));
  if (bad) return refuse({ kind: "optionInvalid", option: bad[0] });
  const payer: Payer = offer.payer.kind === "connection" ? { kind: "connection", connectionId: offer.payer.connectionId } : { kind: "credits" };
  return { choice: { agent: offer.agent, model: model.id, payer, reasoning: want.reasoning ?? defaultReasoning(ladder), modelOptions } };
}

const AGENT_NAMES: Record<string, string> = { "claude-code": "Claude", codex: "Codex", grok: "Grok", antigravity: "Antigravity" };
export function refusalMessage(refusal: Refusal): string {
  const what = "start this chat";
  switch (refusal.kind) {
    case "nothingConnected": return `Connect Claude or Codex for this workspace, or pick a credit model, to ${what}.`;
    case "agentNotConnected": return `Connect ${AGENT_NAMES[refusal.agent] ?? "this agent"} for this workspace to ${what}.`;
    case "modelUnavailable": return `That model isn't available here. Choose another model to ${what}.`;
    case "creditsNeedPick": return `Choose a credit model to ${what}.`;
    case "reasoningInvalid": return `That reasoning level isn't available for this model. Choose another to ${what}.`;
    case "optionInvalid": return `The model setting “${refusal.option}” isn't available. Reset it to ${what}.`;
  }
}
const REFUSAL_CODES: Record<string, Refusal> = {
  launch_no_agent_connected: { kind: "nothingConnected" }, launch_agent_not_connected: { kind: "agentNotConnected", agent: "" }, launch_model_unavailable: { kind: "modelUnavailable" },
  launch_credits_need_pick: { kind: "creditsNeedPick" }, launch_reasoning_invalid: { kind: "reasoningInvalid" }, launch_model_option_invalid: { kind: "optionInvalid", option: "model setting" },
};
/** A server refusal that travelled as its code. */
export const serverRefusal = (message: string): string | null => {
  const code = Object.keys(REFUSAL_CODES).find(code => message.includes(code));
  return code ? refusalMessage(REFUSAL_CODES[code]!) : null;
};

/** The create-request fields a choice decides. */
export const launchFields = (choice: LaunchChoice) => ({
  agent: choice.agent,
  model: choice.model,
  reasoning: choice.reasoning,
  ...(Object.keys(choice.modelOptions).length ? { modelOptions: choice.modelOptions } : {}),
  agentConnectionId: choice.payer.kind === "connection" ? choice.payer.connectionId : null,
});

export const NOT_READY = "Cloud computers are not ready for this account yet. Open Cloud setup, or ask your administrator to finish the managed environment.";
const PROVIDERS = ["boat", "boxd", "daytona", "e2b"];
const canCreate = (row: ProviderRow) => !!row.configured && !!row.managedBaseReady && row.preservesDisk !== false && !!row.sizes?.length;
/** Where a new computer runs: the account's default when ready, else the first ready one. Never shown. */
export function selectProvider(context: LaunchContext | null | undefined): { provider: string } | { reason: string } {
  const rows = (context?.computerCapabilities?.providers ?? []).filter(row => PROVIDERS.includes(row.id)).sort((a, b) => (a.id < b.id ? -1 : 1));
  const ready = rows.filter(row => canCreate(row) && row.commandAdmissionVersion === 2);
  const row = ready.find(row => row.id === context?.computerCapabilities?.defaultProvider) ?? ready[0];
  if (row) return { provider: row.id };
  const reason = rows.map(row => row.unavailableReason?.trim()).find(text => text && !PROVIDERS.some(id => text.toLowerCase().includes(id)));
  return { reason: reason || NOT_READY };
}

const PLAN_NAMES: Record<string, string> = { "cloud-max": "Cloud Max", cloud: "Cloud" };
export const sizeName = (size: SizeOption) => size.label.split(" · ")[0] || size.label;
export const sizeResources = (size: SizeOption) => `${size.vcpus} vCPU · ${Math.ceil(size.memoryMib / 1024)} GB`;
export const sizeUpgrade = (size: SizeOption) => (!size.available && size.requiresPlan ? `Upgrade to ${PLAN_NAMES[size.requiresPlan] ?? "a larger plan"}` : null);
export const launchSizes = (context: LaunchContext | null | undefined) => context?.computerCapabilities?.computerSizes ?? [];
/** The size row shown for new computers: the remembered size while the plan allows it, else the default. */
export function selectedSize(context: LaunchContext | null | undefined, preferred: string | null): SizeOption | null {
  const sizes = launchSizes(context).filter(size => size.available);
  return sizes.find(size => size.id === preferred) ?? sizes.find(size => size.id === "default") ?? sizes[0] ?? null;
}
export const SIZE_UNAVAILABLE = "This computer size is unavailable. Choose another size.";
/** The size to send. */
export function launchSize(context: LaunchContext | null | undefined, provider: string, preferred: string | null): { sizeId: string } | { reason: string } {
  const reason = "No cloud computer size is available right now. Refresh Cloud setup.";
  const offered = launchSizes(context);
  if (offered.length) {
    const wanted = offered.find(size => size.id === preferred);
    if (wanted && !wanted.available) return { reason: SIZE_UNAVAILABLE };
    const size = selectedSize(context, preferred);
    return size ? { sizeId: size.id } : { reason };
  }
  const row = context?.computerCapabilities?.providers?.find(row => row.id === provider);
  if (!row || !canCreate(row)) return { reason };
  const ids = (row.sizes ?? []).flatMap(size => (size.id?.trim() ? [size.id] : []));
  const sizeId = ids.find(id => id === preferred) ?? ids.find(id => id === "default") ?? ids[0];
  return sizeId ? { sizeId } : { reason };
}

/** Whether a chat started on `provider` takes its messages from the server. Later messages need it. */
export const serverAdmits = (context: LaunchContext | null | undefined, provider: string) =>
  context?.commandAdmissionVersion === 2 && !!context.computerCapabilities?.providers?.some(row => row.id === provider && row.commandAdmissionVersion === 2);
/** Whether the computer starts while first-message files still upload. */
export const holdsAttachments = (context: LaunchContext | null | undefined, provider: string) => serverAdmits(context, provider) && context?.launchAttachmentHoldVersion === 1;
/** Most files one message takes: what the server says, at most 20; 8 when it says nothing. */
export const attachmentLimit = (value: unknown) => (typeof value === "number" && Number.isFinite(value) ? Math.min(20, Math.max(1, Math.trunc(value))) : 8);
export const tooManyFiles = (limit: number) => `A cloud message takes up to ${limit} files. Remove some and send again.`;
export const MAX_CLOUD_FILE = 20 * 1024 * 1024;
export const FILE_TOO_LARGE = "Cloud attachments must be 20 MB or smaller.";
export const FILES_TOO_LARGE = "A cloud message's files can total 200 MB. Remove some and send again.";
/** Why a message's files can't go, if they can't. */
export function filesRefusal(sizes: number[], limit: number): string | null {
  if (sizes.length > limit) return tooManyFiles(limit);
  if (sizes.some(size => size > MAX_CLOUD_FILE)) return FILE_TOO_LARGE;
  return sizes.reduce((total, size) => total + size, 0) > 200 * 1024 * 1024 ? FILES_TOO_LARGE : null;
}
