// What the chat shows of its messages, from their records.
import type { SessionMessageEntry } from "@/core/protocol";
import { failureClass, failureWording } from "../failureClass";
import type { View } from "./client";
import { heldKind, type MessageRecord } from "./contract";
import type { OlderRecord } from "./older";

const waitsForComputer = (record: MessageRecord) => record.state === "accepted" || (record.state === "held" && heldKind(record.heldReason) === "computer");
/** On its way to the computer, or there and not in the transcript yet. */
const onItsWay = (record: MessageRecord) => waitsForComputer(record) || record.state === "delivered" || record.state === "started";
const written = (record: { input: { text: string } }) => record.input.text;

/** Whether the agent began answering this exact message; then an older server must never be asked to run it again. */
export function responseStarted(messages: SessionMessageEntry[], message: string): boolean {
  const index = messages.findIndex(entry => entry.id === message);
  if (index < 0) return false;
  for (const entry of messages.slice(index + 1)) {
    if (entry.role === "user") return false;
    if (entry.role === "assistant" && entry.parts.some(part => (part.kind === "text" || part.kind === "reasoning" ? !!part.text.trim() : part.kind !== "agentContext"))) return true;
  }
  return false;
}

export interface PendingMessage { messageId: string; text: string; at: number }
/** Sent, not in the transcript, and not waiting for its turn (the queue shows those). */
export function pendingMessages(view: View, transcript: ReadonlySet<string>): PendingMessage[] {
  const known = new Set(view.records.map(record => record.messageId));
  return [
    ...view.records.filter(record => onItsWay(record) && !transcript.has(record.messageId)).sort((a, b) => a.acceptedAt - b.acceptedAt).map(record => ({ messageId: record.messageId, text: written(record), at: record.acceptedAt })),
    ...view.outgoing.filter(message => message.state === "sending" && !known.has(message.messageId) && !transcript.has(message.messageId)).map(message => ({ messageId: message.messageId, text: written(message), at: message.createdAt })),
  ];
}
/** The server has a message the transcript doesn't show yet. */
export const liveOnServer = (view: View, transcript: ReadonlySet<string>) => view.records.some(record => onItsWay(record) && !transcript.has(record.messageId));

/** Waiting for the turn before it, or for a person. */
export const queuedRecords = (view: View) => view.records.filter(record => record.state === "held" && heldKind(record.heldReason) !== "computer")
  .sort((a, b) => (a.position ?? Infinity) - (b.position ?? Infinity) || a.acceptedAt - b.acceptedAt);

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

export interface Notice { messageId: string; title: string; subtitle?: string; retry: boolean; dismiss: "Discard" | "Dismiss"; from: "server" | "device"; failed?: boolean }
const quoted = (text: string) => (text.trim() ? `“${text.trim()}”` : undefined);
/**
 * The newest message that did not make it: not sent, or ended failed or interrupted with nobody having dealt with it.
 * `answered` says whether the agent began a reply to a message.
 */
export function notice(view: View, answered: (messageId: string) => boolean): Notice | null {
  const unsent = view.outgoing.find(message => message.state === "not-sent");
  if (unsent) return { messageId: unsent.messageId, title: "Not sent", subtitle: quoted(written(unsent)), retry: true, dismiss: "Discard", from: "device" };
  const record = view.records.filter(item => item.noticeOpen && !((item as Partial<OlderRecord>).superseded && answered(item.messageId))).sort((a, b) => b.acceptedAt - a.acceptedAt)[0];
  if (!record) return null;
  const wording = failureWording(failureClass(record.outcomeCode));
  // An older server would run it a second time from the start, not as an attempt that knows it was cut off.
  const mayRepeat = view.recordsKept || !answered(record.messageId);
  if (!mayRepeat) return { messageId: record.messageId, title: wording?.title ?? "This message was interrupted", subtitle: "It may have run. Check its reply.", retry: false, dismiss: "Dismiss", from: "server" };
  return {
    messageId: record.messageId, title: wording?.title ?? (record.state === "failed" ? "This message failed" : "This message was interrupted"),
    subtitle: wording?.next ?? quoted(written(record)), retry: record.canRetry, dismiss: "Dismiss", from: "server", failed: record.state === "failed",
  };
}
