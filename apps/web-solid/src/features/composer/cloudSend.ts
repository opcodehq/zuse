// The settings a message to an open cloud chat carries.
import type { Model } from "./catalog";
import type { Attachment } from "./drafts";
import type { Intent, RunSelection } from "./messages/contract";

export interface SavedConfig { harness: string; model?: string | null; reasoning?: string | null; modelOptions?: Record<string, unknown> | null; sandbox?: string | null; plan?: boolean; payer?: Record<string, unknown> | null }

/** Choices only this browser's own computers understand; a cloud computer's account is fixed. */
const LOCAL_OPTIONS = ["zuseAgentAccount", "zuseClaudeConnection"];

/** The agent settings a cloud message names, or null until an agent and a model are known. */
export function runSelection(config: SavedConfig | null | undefined, model?: Model): RunSelection | null {
  if (!config?.harness || !config.model?.trim()) return null;
  const modelOptions = Object.fromEntries(Object.entries(config.modelOptions ?? {}).filter(([id, value]) =>
    !LOCAL_OPTIONS.includes(id) && (!model || !!model.options?.some(option => option.id === id && option.choices.some(choice => choice.id === value)))));
  const sandbox = !config.sandbox || config.sandbox === "read-only" ? "workspace-write" : config.sandbox;
  return { harness: config.harness, model: config.model, reasoning: config.reasoning ?? null, modelOptions, sandbox, plan: config.plan === true, ...(config.payer ? { payer: config.payer } : {}) };
}

const defaultLevel = (ladder: string[] = []) => ["high", "medium"].find(level => ladder.includes(level)) ?? ladder[0] ?? null;
function normalized(selection: RunSelection, models: Model[]) {
  const model = models.find(row => row.id === selection.model);
  const options: Record<string, string> = {};
  for (const option of model?.options ?? []) options[option.id] = option.defaultChoice;
  for (const [id, value] of Object.entries(selection.modelOptions)) options[id] = String(value);
  return JSON.stringify([selection.model, selection.reasoning ?? defaultLevel(model?.reasoningLevels), Object.entries(options).sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0)]);
}
/**
 * Whether a message with these settings can join the running turn (cloud_task_commands.rs steers_into). An omitted
 * reasoning or option equals its default. Access is not compared: it applies to the next run.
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

/** A goal the agent keeps working on (crates/ui/src/composer/tray.rs goal_pill). */
export function goalPill(goal: unknown): { title: string; objective: string } | null {
  const { objective, status } = (goal ?? {}) as { objective?: unknown; status?: unknown };
  if (typeof objective !== "string" || !objective.trim() || status === "complete") return null;
  const titles: Record<string, string> = { paused: "Goal paused", blocked: "Goal blocked", usageLimited: "Goal · usage limit", budgetLimited: "Goal · budget limit" };
  return { title: (typeof status === "string" && titles[status]) || "Goal", objective: objective.trim() };
}

/**
 * The files of a message that came back, for its draft. One the cloud holds is named again by the next message, with
 * nothing uploaded. When the cloud says a file is gone (`gone`, the words to show), the ones this device still has are
 * uploaded again with the next message, and the others are marked expired: shown, and left out of what is sent.
 */
export function filesBack(held: Record<string, unknown>[], here: Attachment[], waiting: string, gone: string | null): Attachment[] {
  const local = [...here];
  const back = held.map((asset): Attachment => {
    const name = String(asset.originalName ?? "file");
    const mine = local.findIndex(file => file.name === name && file.size === asset.sizeBytes);
    if (mine >= 0) return { ...local.splice(mine, 1)[0]!, path: waiting, uploadId: undefined, asset: gone === null ? asset : undefined };
    const file = { id: String(asset.assetId ?? name), name, mime: String(asset.mimeType ?? ""), size: Number(asset.sizeBytes ?? 0), file: new File([], name), savedAt: Date.now(), path: waiting };
    return gone === null ? { ...file, asset } : { ...file, error: gone, expired: true };
  });
  return [...back, ...local.map(file => (gone === null ? file : { ...file, asset: undefined }))];
}
