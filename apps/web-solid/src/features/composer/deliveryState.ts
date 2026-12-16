// What the server says became of a cloud chat's messages (crates/ui/src/composer/cloud/unknown.rs).
import type { SessionMessageEntry } from "@/core/protocol";
import { failureClass, failureWording, type Wording } from "./failureClass";

export interface Admission { commandId?: string; messageId?: string; text?: string; attachments?: unknown[]; executionState?: string; unknownReviewed?: boolean; failureClass?: unknown; createdAt?: number }
export interface Lost { command: string; message: string | null; text: string | null; attachments: unknown[]; wording: Wording | null }

const lost = (row: Admission): Lost => ({
  command: row.commandId!, message: row.messageId || null, text: typeof row.text === "string" ? row.text : null,
  attachments: Array.isArray(row.attachments) ? row.attachments : [], wording: failureWording(failureClass(row.failureClass)),
});
const newest = (rows: Admission[]) => rows.reduce<Admission | null>((best, row) => (!best || (row.createdAt ?? 0) >= (best.createdAt ?? 0) ? row : best), null);

/** The newest message still waiting for a review, and the newest message when it failed for a reason worth naming. */
export function readAdmissions(value: unknown, settled: ReadonlySet<string>): { unknown: Lost | null; failed: Lost | null } {
  const rows = (Array.isArray(value) ? value : []).filter((row): row is Admission => !!row && typeof row === "object" && typeof (row as Admission).commandId === "string" && !!(row as Admission).commandId);
  const unknown = newest(rows.filter(row => row.executionState === "outcome-unknown" && row.unknownReviewed !== true && !settled.has(row.commandId!)));
  const last = newest(rows.filter(row => row.messageId));
  const failed = last?.executionState === "failed" && !settled.has(last.commandId!) ? lost(last) : null;
  return { unknown: unknown ? lost(unknown) : null, failed: failed?.wording && failed.text !== null ? failed : null };
}

/** Whether the agent began answering this exact message; then it may have run and must never be sent again. */
export function responseStarted(messages: SessionMessageEntry[], message: string): boolean {
  const index = messages.findIndex(entry => entry.id === message);
  if (index < 0) return false;
  for (const entry of messages.slice(index + 1)) {
    if (entry.role === "user") return false;
    if (entry.role === "assistant" && entry.parts.some(part => (part.kind === "text" || part.kind === "reasoning" ? !!part.text.trim() : part.kind !== "agentContext"))) return true;
  }
  return false;
}

export interface LostRow { title: string; subtitle?: string; retry: boolean; dismiss: "Discard" | "Dismiss" }
export function unknownRow(item: Lost, answered: boolean): LostRow {
  if (!item.message) return { title: "Couldn't confirm the last action", retry: false, dismiss: "Dismiss" };
  if (item.text === null || answered) return { title: item.wording?.title ?? "Couldn't confirm this message", subtitle: "It may have run. Check its reply.", retry: false, dismiss: "Dismiss" };
  return { ...lostWording(item), retry: true, dismiss: "Discard" };
}
export const lostWording = (item: Lost) => item.wording ? { title: item.wording.title, subtitle: item.wording.next } : { title: "Didn't go through", subtitle: `“${(item.text ?? "").trim()}”` };

/** A stored file as messages name it (crates/engine/src/cloud/task_commands.rs asset_ref). */
export function assetRef(asset: unknown): string | null {
  const row = asset as { assetId?: unknown; originalName?: unknown } | null;
  if (!row || typeof row.assetId !== "string" || typeof row.originalName !== "string") return null;
  const bytes = new TextEncoder().encode(JSON.stringify(row));
  const encoded = btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  return encoded.length <= 4096 ? `cloud-asset://${encoded}/${row.originalName.replace(/[/\\]/g, "_")}` : null;
}
