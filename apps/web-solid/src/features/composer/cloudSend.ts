// The settings a message to an open cloud chat carries.
import type { Model } from "./catalog";
import type { Attachment } from "./drafts";
import type { Intent, RunSelection } from "./messages/contract";

export interface SavedConfig { harness: string; model?: string | null; reasoning?: string | null; modelOptions?: Record<string, unknown> | null; sandbox?: string | null; plan?: boolean; payer?: Record<string, unknown> | null }

const ACCOUNT = "zuseAgentAccount";
/** A connected Cloud account, which a cloud chat can run on. One saved on a computer never is. */
const cloudAccount = (id: string, value: unknown) => id === ACCOUNT && typeof value === "string" && value.startsWith("connection_");
/** Choices only a person's own computers understand. */
const LOCAL_OPTIONS = [ACCOUNT, "zuseClaudeConnection"];
/** `config` with the account the server says the chat runs on, unless it names one itself. */
export const onAccount = <T extends SavedConfig>(config: T, account: string | null | undefined): T =>
  account && !config.modelOptions?.[ACCOUNT] ? { ...config, modelOptions: { ...config.modelOptions, [ACCOUNT]: account } } : config;

/** The agent settings a cloud message names, or null until an agent and a model are known. */
export function runSelection(config: SavedConfig | null | undefined, model?: Model): RunSelection | null {
  if (!config?.harness || !config.model?.trim()) return null;
  const modelOptions = Object.fromEntries(Object.entries(config.modelOptions ?? {}).filter(([id, value]) =>
    cloudAccount(id, value) || !LOCAL_OPTIONS.includes(id) && (!model || !!model.options?.some(option => option.id === id && option.choices.some(choice => choice.id === value)))));
  const sandbox = !config.sandbox || config.sandbox === "read-only" ? "workspace-write" : config.sandbox;
  return { harness: config.harness, model: config.model, reasoning: config.reasoning ?? null, modelOptions, sandbox, plan: config.plan === true, ...(config.payer ? { payer: config.payer } : {}) };
}

const defaultLevel = (ladder: string[] = []) => ["high", "medium"].find(level => ladder.includes(level)) ?? ladder[0] ?? null;
function normalized(selection: RunSelection, models: Model[]) {
  const model = models.find(row => row.id === selection.model);
  const options: Record<string, string> = {};
  for (const option of model?.options ?? []) options[option.id] = option.defaultChoice;
  for (const [id, value] of Object.entries(selection.modelOptions)) if (id !== ACCOUNT) options[id] = String(value);
  return JSON.stringify([selection.model, selection.reasoning ?? defaultLevel(model?.reasoningLevels), Object.entries(options).sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0)]);
}
/**
 * Whether a message with these settings can join the running turn (cloud_task_commands.rs steers_into). An omitted
 * reasoning or option equals its default. Access and the account are not compared: they apply to the next run.
 */
export const steersInto = (next: RunSelection, running: RunSelection, models: Model[] = []) =>
  next.harness === running.harness && normalized(next, models) === normalized(running, models);
export const sameSelection = (a: RunSelection, b: RunSelection, models: Model[] = []) => steersInto(a, b, models) && a.sandbox === b.sandbox && !!a.plan === !!b.plan;

/**
 * A running agent reads new text mid-turn; files and changed settings wait for the next turn. An Intern is always
 * steered: whatever the message carries joins the running turn, and changed settings apply from the next one.
 */
export const sendIntent = (busy: boolean, files: number, changed: boolean, intern = false): Intent => (!busy ? "run" : !intern && (files || changed) ? "queue" : "join-turn");

/** The revision a queue change names. Hosts other than the cloud keep none. */
export const rowRevision = (row: { revision?: unknown } | null | undefined): { revision?: number } =>
  typeof row?.revision === "number" && row.revision > 0 ? { revision: row.revision } : {};

/** Why the server holds a cloud queue (crates/engine/src/cloud/task_commands.rs queue_hold_message). */
export function queueHoldMessage(code: unknown): string | null {
  switch (code) {
    case "workspace_plan_required": return "Waiting: this workspace needs a paid plan";
    default: return null;
  }
}
/** The queue panel's header. A dropped connection outranks a pause, which outranks a server hold. */
export const queueHeader = (queue: { degraded: boolean; paused: boolean; error: unknown }) =>
  queue.degraded ? "Waiting for connection" : queue.paused ? "Queue paused" : queueHoldMessage(queue.error) ?? "Queued";

export interface GoalPillView {
  title: string;
  objective: string;
  status: string;
  startedAt: number | null;
  timeUsedSeconds: number | null;
  continuations: number | null;
}

/** A goal the agent keeps working on (crates/ui/src/composer/tray.rs goal_pill). */
export function goalPill(goal: unknown): GoalPillView | null {
  const { objective, status, startedAt, timeUsedSeconds, continuations } = (goal ?? {}) as {
    objective?: unknown;
    status?: unknown;
    startedAt?: unknown;
    timeUsedSeconds?: unknown;
    continuations?: unknown;
  };
  if (typeof objective !== "string" || !objective.trim() || status === "complete") return null;
  const normalizedStatus = typeof status === "string" && status.trim() ? status : "active";
  const titles: Record<string, string> = {
    paused: "Goal paused",
    blocked: "Goal blocked",
    usageLimited: "Goal · usage limit",
    budgetLimited: "Goal · budget limit",
  };
  return {
    title: titles[normalizedStatus] || "Goal",
    objective: objective.trim(),
    status: normalizedStatus,
    startedAt: typeof startedAt === "number" && Number.isFinite(startedAt) ? startedAt : null,
    timeUsedSeconds: typeof timeUsedSeconds === "number" && Number.isFinite(timeUsedSeconds) ? timeUsedSeconds : null,
    continuations: typeof continuations === "number" && Number.isFinite(continuations) && continuations > 0 ? continuations : null,
  };
}

/** Active goals tick live from `startedAt`; paused/limited goals freeze on `timeUsedSeconds`. */
export function goalElapsedSeconds(goal: Pick<GoalPillView, "status" | "startedAt" | "timeUsedSeconds">, nowMs: number): number | null {
  if (goal.status === "active" && goal.startedAt !== null) {
    return Math.max(0, Math.floor((nowMs - goal.startedAt) / 1000));
  }
  return goal.timeUsedSeconds;
}

/**
 * The files of a message that came back, for its draft. One the cloud holds is named again by the next message, with
 * nothing uploaded. When the cloud says a file is gone (`gone`, the words to show), the ones this device still has are
 * uploaded again with the next message, and the others are marked expired: shown, and left out of what is sent.
 */
export function filesBack(held: Record<string, unknown>[], here: Attachment[], waiting: string, gone: string | null, missing?: string[]): Attachment[] {
  const local = [...here];
  // The refusal names the files that are gone when it can; otherwise any of them may be.
  const lost = (asset: Record<string, unknown> | undefined) => gone !== null && (!asset || !missing || missing.includes(String(asset.assetId)));
  // A file that goes up again does so as a new one: the place of the old upload is taken.
  const again = (file: Attachment): Attachment => ({ ...file, id: crypto.randomUUID(), asset: undefined });
  const back = held.map((asset): Attachment => {
    const name = String(asset.originalName ?? "file");
    const mine = local.findIndex(file => file.name === name && file.size === asset.sizeBytes);
    if (mine >= 0) return (file => (lost(asset) ? again(file) : { ...file, asset }))({ ...local.splice(mine, 1)[0]!, path: waiting, uploadId: undefined });
    const file = { id: String(asset.assetId ?? name), name, mime: String(asset.mimeType ?? ""), size: Number(asset.sizeBytes ?? 0), file: new File([], name), savedAt: Date.now(), path: waiting };
    return lost(asset) ? { ...file, error: gone!, expired: true } : { ...file, asset };
  });
  return [...back, ...local.map(file => (lost(file.asset) ? again(file) : file))];
}
