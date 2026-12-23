// The message contract (crates/protocol/src/messages.rs), held to the same fixtures by contract.test.ts
// (crates/protocol/fixtures/messages), and what its records mean on screen. Every set of strings here can grow: an
// unknown held reason reads as waiting, an unknown state as sent, an unknown refusal keeps the general wording.
import { failureClass, failureWording } from "../failureClass";

type Json = Record<string, unknown>;

/** What a message runs with, as the composer showed it. */
export interface RunSelection { harness: string; model: string; reasoning?: string | null; modelOptions: Json; sandbox: string; payer?: Json; plan?: boolean }
export interface Content { text: string; attachments: Json[]; computerFiles: string[]; fileRefs: string[]; skillRefs: string[]; annotations: string[]; asGoal: boolean }
export const contentOf = (text: string, computerFiles: string[] = []): Content => ({ text, attachments: [], computerFiles, fileRefs: [], skillRefs: [], annotations: [], asGoal: false });
export type Intent = "run" | "queue" | "join-turn";
export interface Submit { messageId: string; content: Content; settings: RunSelection | null; intent: Intent }
export type Verb = { verb: "cancel" | "retry" | "dismiss" | "send-now" | "join-turn" } | { verb: "edit"; content: Content } | { verb: "move"; toIndex: number };
/** An act names the record's revision only where the server compares it. */
export const actOf = (verb: Verb, revision: number | undefined) => ({ ...verb, ...((verb.verb === "edit" || verb.verb === "move") && revision !== undefined ? { revision } : {}) });

const STATES = ["accepted", "held", "delivered", "started", "finished", "failed", "cancelled", "interrupted"] as const;
export type MessageState = (typeof STATES)[number] | "other";
const stateOf = (value: unknown): MessageState => (STATES as readonly unknown[]).includes(value) ? (value as MessageState) : "other";

export interface Input extends Omit<Content, "computerFiles"> { runSelection?: RunSelection; computerFiles?: string[] }
export interface MessageRecord {
  messageId: string; sessionId: string; state: MessageState; heldReason?: string; outcomeCode?: string; waitingForPerson: boolean;
  attempt: number; retryCause?: string; noticeOpen: boolean; canRetry: boolean; revision: number; position?: number; queueId?: string;
  turnId?: string; acceptedAt: number; input: Input;
}
export interface Receipt { messageId: string; state: MessageState; heldReason?: string; attempt: number; revision: number }
export interface Refusal { reason: string; code: string }
export interface SettingsView { sessionId: string; settings: RunSelection | null; revision: number; changedBy?: string; changedAt?: number; fixed: string[] }
export interface Records { records: MessageRecord[]; revision: number; more: boolean; settings: SettingsView | null }
export interface ModelPick { harness: string; model: string; reasoning?: string; modelOptions: Json; payer?: Json }
/** What the person changed in the composer and no message has carried yet. */
export interface SettingsPick { model?: ModelPick; access?: string; plan?: boolean }
export const applyPick = <T extends { harness: string; model?: string | null; sandbox?: string | null }>(settings: T, pick: SettingsPick | null): T => ({
  ...settings,
  ...(pick?.model ? { payer: undefined, ...pick.model, reasoning: pick.model.reasoning ?? null } : {}),
  ...(pick?.access !== undefined ? { sandbox: pick.access } : {}),
  ...(pick?.plan !== undefined ? { plan: pick.plan } : {}),
});

const object = (value: unknown): Json | null => (value && typeof value === "object" && !Array.isArray(value) ? (value as Json) : null);
const text = (value: unknown) => (typeof value === "string" ? value : undefined);
const number = (value: unknown) => (typeof value === "number" ? value : undefined);
const list = <T>(value: unknown) => (Array.isArray(value) ? (value as T[]) : []);

function readInput(value: unknown): Input {
  const row = object(value) ?? {};
  const selection = object(row.runSelection);
  return { ...contentOf(text(row.text) ?? "", list(row.computerFiles)), attachments: list(row.attachments), fileRefs: list(row.fileRefs), skillRefs: list(row.skillRefs), annotations: list(row.annotations), asGoal: row.asGoal === true, ...(selection ? { runSelection: selection as unknown as RunSelection } : {}) };
}
export function readRecord(value: unknown): MessageRecord | null {
  const row = object(value);
  const messageId = text(row?.messageId);
  if (!row || !messageId) return null;
  return {
    messageId, sessionId: text(row.sessionId) ?? "", state: stateOf(row.state), heldReason: text(row.heldReason), outcomeCode: text(row.outcomeCode),
    waitingForPerson: row.waitingForPerson === true, attempt: number(row.attempt) ?? 1, retryCause: text(row.retryCause), noticeOpen: row.noticeOpen === true,
    canRetry: row.canRetry === true, revision: number(row.revision) ?? 0, position: number(row.position), queueId: text(row.queueId), turnId: text(row.turnId),
    acceptedAt: number(row.acceptedAt) ?? 0, input: readInput(row.input),
  };
}
/** Null for anything that isn't a receipt: that is no answer. */
export function readReceipt(body: unknown): Receipt | null {
  const row = object(body);
  const messageId = text(row?.messageId);
  return row && messageId && typeof row.state === "string" ? { messageId, state: stateOf(row.state), heldReason: text(row.heldReason), attempt: number(row.attempt) ?? 1, revision: number(row.revision) ?? 0 } : null;
}
/** Null for anything that isn't a refusal: that is no answer either. */
export function readRefusal(body: unknown): Refusal | null {
  const row = object(body);
  return row && typeof row.reason === "string" && typeof row.code === "string" ? { reason: row.reason, code: row.code } : null;
}
function readSettings(value: unknown): SettingsView | null {
  const row = object(value);
  if (!row || typeof row.sessionId !== "string" || typeof row.revision !== "number") return null;
  return { sessionId: row.sessionId, settings: object(row.settings) as RunSelection | null, revision: row.revision, changedBy: text(row.changedBy), changedAt: number(row.changedAt), fixed: list(row.fixed) };
}
export function readRecords(body: unknown): Records | null {
  const row = object(body);
  if (!row || !Array.isArray(row.records) || typeof row.revision !== "number") return null;
  return { records: row.records.flatMap(item => readRecord(item) ?? []), revision: row.revision, more: row.more === true, settings: readSettings(row.settings) };
}

// ---- what a record means on screen

/** Accepted and waiting. None of these is ever a refusal. */
export type HeldKind = "computer" | "turn" | "attention";
/** What a held message waits for: its computer (nothing to show but the thinking indicator), its turn, or a person. */
export function heldKind(reason: string | undefined): HeldKind {
  switch (reason) {
    case "computer-asleep": case "computer-waking": case "computer-updating": case "agent-updating": case "computer-restarting":
    case "computer-recreating": case "computer-starting": case "moving-to-another-computer": return "computer";
    case "computer-needs-attention": case "plan-or-credits-needed": case "sender-access-changed": return "attention";
    default: return "turn";
  }
}
/** What a held queue waits for, when that isn't simply the running turn. */
export function heldLabel(reason: string | undefined): string | null {
  switch (reason) {
    case "plan-or-credits-needed": return "Waiting: this workspace needs a paid plan or credits";
    case "sender-access-changed": return "Waiting: the sender's access to this chat changed";
    case "computer-needs-attention": return "Waiting: this computer needs attention";
    case "paused-by-person": return "Queue paused";
    default: return null;
  }
}
/** On its way to the computer, or there and not in the transcript yet. */
export const onItsWay = (record: MessageRecord) => ["accepted", "delivered", "started"].includes(record.state) || (record.state === "held" && heldKind(record.heldReason) === "computer");
/** Waiting for the turn before it, or for a person. */
export const queuedRecords = (records: MessageRecord[]) => records.filter(record => record.state === "held" && heldKind(record.heldReason) !== "computer")
  .sort((a, b) => (a.position ?? Infinity) - (b.position ?? Infinity) || a.acceptedAt - b.acceptedAt);

export interface Notice { messageId: string; title: string; subtitle?: string; retry: boolean; failed: boolean }
/** The newest message that ended failed or interrupted with nobody having dealt with it. */
export function notice(records: MessageRecord[]): Notice | null {
  const record = records.filter(item => item.noticeOpen).sort((a, b) => b.acceptedAt - a.acceptedAt)[0];
  if (!record) return null;
  const wording = failureWording(failureClass(record.outcomeCode));
  const failed = record.state === "failed";
  const quoted = record.input.text.trim() ? `“${record.input.text.trim()}”` : undefined;
  return { messageId: record.messageId, title: wording?.title ?? (failed ? "This message failed" : "This message was interrupted"), subtitle: wording?.next ?? quoted, retry: record.canRetry, failed };
}

const REFUSED: Record<string, string> = {
  invalid: "This message can't be sent as it is.",
  "not-allowed": "You can't send messages to this chat.",
  "conversation-unavailable": "This chat isn't available right now.",
  "model-not-offered": "This computer doesn't offer that model. Pick another one.",
  "agent-not-connected": "Connect this agent's account first.",
  "file-missing": "An attached file is no longer available. Attach it again.",
  "plan-or-credits-needed": "This workspace needs a paid plan or credits.",
  "message-changed": "This message changed meanwhile.",
};
/** The words for a refusal. The server names the reason; an unknown one still says the message was not taken. */
export const refusalWords = (refusal: Refusal) => REFUSED[refusal.reason] ?? "The cloud didn't take this message.";
