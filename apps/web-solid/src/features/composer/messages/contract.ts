// The message contract (crates/protocol/src/messages.rs) as the web uses it, and what its records mean on screen. What
// the server says is typed by wire.ts, generated from the contract's fixtures; contract.test.ts holds what the web
// writes to the same fixtures. Every set of strings can grow: an unknown held reason reads as waiting, an unknown state
// as sent, an unknown refusal keeps the general wording.
import { messageLine } from "@/features/interns/messages";
import { failureClass, failureWording } from "../failureClass";
import { CODES } from "./codes";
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

/** What a code says to a person, with the code: every failed or waiting message shows both, and its reference. */
export const codeWords = (code: string) => `${CODES[code]?.text ?? "Something went wrong."} (${code})`;
/** Said under a message that ran on the chat's own settings, whatever word its record gives. Nothing failed: no code, no reference. */
export const SETTINGS_KEPT = CODES["settings-kept"]!.text;
/** The reference a person can quote for a message: the first 40 bits of its id's SHA-256, as on the server and the computer. */
export async function referenceOf(messageId: string) {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(messageId)));
  let bits = 0n;
  for (const byte of digest.subarray(0, 5)) bits = (bits << 8n) | BigInt(byte);
  return Array.from({ length: 8 }, (_, index) => "0123456789ABCDEFGHJKMNPQRSTVWXYZ"[Number((bits >> BigInt(35 - 5 * index)) & 31n)]).join("");
}
/**
 * Whether a held message goes on without anybody doing anything about it: the reasons the shared code table classes
 * as waiting, and the two the queue itself shows. Every other reason, also one this app has never heard of, is said
 * to the person. A held message is never a refusal.
 */
export const clearsByItself = (reason: string | undefined) => !reason || CODES[reason]?.class === "waiting" || reason === "being-edited" || reason === "paused-by-person";
/** What a held queue waits for, when that isn't simply the running turn. */
export const heldLabel = (reason: string | undefined) => (reason && (!clearsByItself(reason) || reason === "paused-by-person") ? codeWords(reason) : null);
/**
 * On its way to the computer, or there and not in the transcript yet. The server says where a message is placed
 * (`intent`): one placed `run` is about to run, also while it waits for its computer, and is never a queue row.
 */
export const onItsWay = (record: MessageRecord) => ["accepted", "delivered", "started"].includes(record.state) || (record.state === "held" && record.intent !== "queue");
/** About to run, and held for something that does not clear by itself: its reason is shown, never only a thinking indicator. */
export const needsPerson = (records: MessageRecord[]) => records.find(record => record.state === "held" && record.intent !== "queue" && !clearsByItself(record.heldReason)) ?? null;
/** Waiting in the queue: for the turn before it, or for a person. */
export const queuedRecords = (records: MessageRecord[]) => records.filter(record => record.state === "held" && record.intent === "queue")
  .sort((a, b) => (a.position ?? Infinity) - (b.position ?? Infinity) || a.acceptedAt - b.acceptedAt);

/**
 * What Interns, their worker threads and computers send by themselves (`origin` of crates/protocol/src/messages.rs).
 * Nobody wrote it, so it is no queue row and nobody is asked about it. Any other origin, also an unknown one or
 * none, is shown.
 */
const INTERNAL = ["report", "own-thread", "self-started"];
export const isInternal = (record: MessageRecord) => INTERNAL.includes(record.origin ?? "");
/** The waiting messages a person sees in the queue. */
export const listedRecords = (records: MessageRecord[]) => queuedRecords(records).filter(record => !isInternal(record));
/** Where the server's queue, which counts the hidden messages too, holds the message listed at `index`. */
export const queuePlace = (records: MessageRecord[], index: number) => {
  const target = listedRecords(records)[index];
  return target ? queuedRecords(records).indexOf(target) : index;
};

export interface Notice { messageId: string; title: string; subtitle?: string; retry: boolean; failed: boolean; code: string }
/** The newest message that ended failed or interrupted with nobody having dealt with it. */
export function notice(records: MessageRecord[]): Notice | null {
  const record = records.filter(item => item.noticeOpen && !isInternal(item)).sort((a, b) => b.acceptedAt - a.acceptedAt)[0];
  if (!record) return null;
  const wording = failureWording(failureClass(record.outcomeCode));
  const failed = record.state === "failed";
  const text = messageLine(record.input.text).trim();
  const quoted = text ? `“${text}”` : undefined;
  return { messageId: record.messageId, title: wording?.title ?? (failed ? "This message failed" : "This message was interrupted"), subtitle: wording?.next ?? quoted, retry: record.canRetry, failed, code: record.outcomeCode ?? record.state };
}

/** The words for a refusal. The server names the reason; an unknown one still says something went wrong, and which. */
export const refusalWords = (refusal: Refusal) => codeWords(refusal.reason);
