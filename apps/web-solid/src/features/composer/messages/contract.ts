// The message contract (crates/protocol/src/messages.rs) as the web uses it, and what its records mean on screen. What
// the server says is typed by wire.ts, generated from the contract's fixtures; contract.test.ts holds what the web
// writes to the same fixtures. Every set of strings can grow: an unknown held reason reads as waiting, an unknown state
// as sent, an unknown refusal keeps the general wording.
import { failureClass, failureWording } from "../failureClass";
import type { Act, Receipt, Records, Refusal } from "./wire";

export type { Receipt, Refusal, Records } from "./wire";
export type MessageRecord = Records["records"][number];
export type SettingsView = Records["settings"];
type Json = Record<string, unknown>;

/** What a message runs with, as the composer showed it. */
export interface RunSelection { harness: string; model: string; reasoning?: string | null; modelOptions: Json; sandbox: string; payer?: Json; plan?: boolean }
export interface Content { text: string; attachments: Json[]; computerFiles?: string[]; fileRefs: string[]; skillRefs: string[]; annotations: string[]; asGoal: boolean }
export const contentOf = (text: string, computerFiles: string[] = [], attachments: Json[] = []): Content => ({ text, attachments, fileRefs: [], skillRefs: [], annotations: [], asGoal: false, ...(computerFiles.length ? { computerFiles } : {}) });
export type Intent = "run" | "queue" | "join-turn";
/** The one request a message is sent as. */
export const submitOf = (messageId: string, content: Content, settings: RunSelection | null, intent: Intent) => ({ messageId, content, ...(settings ? { settings } : {}), intent });
export type Verb = { verb: "cancel" | "retry" | "dismiss" | "send-now" | "join-turn" } | { verb: "edit"; content: Content } | { verb: "move"; toIndex: number };
/** An act names the record's revision only where the server compares it. */
export const actOf = (verb: Verb, revision: number | undefined): Act => ({ ...verb, ...((verb.verb === "edit" || verb.verb === "move") && revision !== undefined ? { revision } : {}) });

/** What the person changed in the composer and no message has carried yet. */
export interface SettingsPick { model?: { harness: string; model: string; reasoning?: string; modelOptions: Json; payer?: Json }; access?: string; plan?: boolean }
export const applyPick = <T extends { harness: string; model?: string | null; sandbox?: string | null }>(settings: T, pick: SettingsPick | null): T => ({
  ...settings,
  ...(pick?.model ? { payer: undefined, ...pick.model, reasoning: pick.model.reasoning ?? null } : {}),
  ...(pick?.access !== undefined ? { sandbox: pick.access } : {}),
  ...(pick?.plan !== undefined ? { plan: pick.plan } : {}),
});

/** What came back for a request: the status and the body, read as JSON when it is. */
export interface Reply { status: number; body: unknown }
const object = (value: unknown): Json | null => (value && typeof value === "object" && !Array.isArray(value) ? (value as Json) : null);
const reply = (value: unknown) => { const row = object(value); return { status: typeof row?.status === "number" ? row.status : 0, body: object(row?.body) }; };
/** A receipt is a 200 that names the message and its state. Anything else is no answer. */
export function readReceipt(value: unknown): Receipt | null {
  const { status, body } = reply(value);
  return status === 200 && typeof body?.messageId === "string" && typeof body.state === "string" ? (body as unknown as Receipt) : null;
}
/** A refusal is a 4xx whose body names a reason and a code. It is final; anything else is no answer. */
export function readRefusal(value: unknown): Refusal | null {
  const { status, body } = reply(value);
  return status >= 400 && status < 500 && typeof body?.reason === "string" && typeof body.code === "string" ? (body as unknown as Refusal) : null;
}
export function readRecords(value: unknown): Records | null {
  const { status, body } = reply(value);
  if (status !== 200 || !Array.isArray(body?.records) || typeof body.revision !== "number") return null;
  return { ...(body as unknown as Records), records: (body.records as MessageRecord[]).filter(record => typeof record?.messageId === "string") };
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
