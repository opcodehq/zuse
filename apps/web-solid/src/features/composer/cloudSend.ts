// What a message to an open cloud chat carries (crates/ui/src/composer/cloud.rs new_cloud_request) and how the server's
// refusals read. The server admits these commands itself, so paths are relative to the task and every queue change
// names the row revision it was made against.
import type { Model } from "./catalog";

export interface RunSelection { harness: string; model: string; reasoning: string | null; modelOptions: Record<string, unknown>; sandbox: string }
export interface SavedConfig { harness: string; model?: string | null; reasoning?: string | null; modelOptions?: Record<string, unknown> | null; sandbox?: string | null }
export type SendKind = "run" | "steer" | "queue";

/** Choices only this browser's own computers understand; a cloud computer's account is fixed. */
const LOCAL_OPTIONS = ["zuseAgentAccount", "zuseClaudeConnection"];

/** The agent settings a cloud message names, or null until an agent and a model are known. */
export function runSelection(config: SavedConfig | null | undefined, model?: Model): RunSelection | null {
  if (!config?.harness || !config.model?.trim()) return null;
  const modelOptions = Object.fromEntries(Object.entries(config.modelOptions ?? {}).filter(([id, value]) =>
    !LOCAL_OPTIONS.includes(id) && (!model || !!model.options?.some(option => option.id === id && option.choices.some(choice => choice.id === value)))));
  const sandbox = !config.sandbox || config.sandbox === "read-only" ? "workspace-write" : config.sandbox;
  return { harness: config.harness, model: config.model, reasoning: config.reasoning ?? null, modelOptions, sandbox };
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
export const sameSelection = (a: RunSelection, b: RunSelection, models: Model[] = []) => steersInto(a, b, models) && a.sandbox === b.sandbox;

/** A running agent reads new text mid-turn; files and changed settings wait for the next turn. */
export const sendKind = (busy: boolean, files: number, changed: boolean): SendKind => (!busy ? "run" : files || changed ? "queue" : "steer");

export interface Identity { chatId: string; commandId: string; messageId: string }
/** QueueCommand parameters that start a turn, waking the computer when it sleeps. */
export const runParams = (id: Identity, prompt: string, selection: RunSelection, attachments: string[] = []) => ({
  chatId: id.chatId,
  commandId: id.commandId,
  wake: "explicit-resume",
  command: {
    kind: "run",
    messageId: id.messageId,
    // The saved working directory is an absolute path there; the server only takes one inside the task.
    request: { prompt, ...selection, cwd: ".", autoApprove: selection.sandbox === "danger-full-access", resume: null, attachments },
  },
});
export const steerParams = (id: Identity, prompt: string) => ({ chatId: id.chatId, commandId: id.commandId, command: { kind: "steer", prompt, messageId: id.messageId } });
/** QueueMessage parameters. The queue id is the command's, so a resend never queues a second row. */
export const queueParams = (id: Identity, text: string, selection: RunSelection, attachments: string[] = []) => ({
  chatId: id.chatId, commandId: id.commandId, queueId: id.commandId, messageId: id.messageId, text, runSelection: selection, attachments, holdForTurnEnd: true,
});

/** The revision a queue change names. Hosts other than the cloud keep none. */
export const rowRevision = (row: { revision?: unknown } | null | undefined): { revision?: number } =>
  typeof row?.revision === "number" && row.revision > 0 ? { revision: row.revision } : {};

/** Why the server holds a cloud queue (crates/engine/src/cloud/task_commands.rs queue_hold_message). */
export function queueHoldMessage(code: unknown): string | null {
  switch (code) {
    case "workspace_plan_required": return "Waiting: this workspace needs a paid plan";
    case "cloud_task_unknown_outcome_review_required": return "Waiting: retry or discard the earlier message";
    case "cloud_task_queue_computer_asleep": return "Waiting: sends when the computer wakes";
    default: return null;
  }
}
/** The queue panel's header. A dropped connection outranks a pause, which outranks a server hold. */
export const queueHeader = (queue: { degraded: boolean; paused: boolean; error: unknown }) =>
  queue.degraded ? "Waiting for connection" : queue.paused ? "Queue paused" : queueHoldMessage(queue.error) ?? "Queued";

export type SendError =
  /** Refused outright: nothing was admitted, so the next send is a new message. */
  | { kind: "rejected"; message: string }
  /** An earlier message must be retried or discarded first. */
  | { kind: "review"; message: string }
  /** The cloud could not be reached, or did not say whether it took the message. */
  | { kind: "unreachable"; message: string }
  | { kind: "other"; message: string };

export function readSendError(raw: string, outcomeUnknown = false): SendError {
  const text = raw.replace(/^(transport|capability error|bad params): /, "");
  if (text.startsWith("cloud_task_rejected:")) {
    const message = text.slice("cloud_task_rejected:".length);
    return { kind: "rejected", message: /^[a-z0-9_]+$/.test(message) ? "This computer needs an update before it can take this message. Your draft is kept." : message };
  }
  if (text.startsWith("cloud_task_unknown_outcome:")) return { kind: "review", message: "Your earlier message didn't go through. Retry or discard it first. Your draft is kept." };
  if (outcomeUnknown || text === "cloud_task_unreachable" || raw.startsWith("transport: ") || text === "connection closed") return { kind: "unreachable", message: "Couldn't reach the cloud. Send it again. The same message can't arrive twice." };
  return { kind: "other", message: text };
}

/** A goal the agent keeps working on (crates/ui/src/composer/tray.rs goal_pill). */
export function goalPill(goal: unknown): { title: string; objective: string } | null {
  const { objective, status } = (goal ?? {}) as { objective?: unknown; status?: unknown };
  if (typeof objective !== "string" || !objective.trim() || status === "complete") return null;
  const titles: Record<string, string> = { paused: "Goal paused", blocked: "Goal blocked", usageLimited: "Goal · usage limit", budgetLimited: "Goal · budget limit" };
  return { title: (typeof status === "string" && titles[status]) || "Goal", objective: objective.trim() };
}
