// What a Stop is pressed for: the desktop's rule (`to_stop` of crates/ui/src/turn_activity/cloud.rs).
import type { SessionMessageEntry } from "@/core/protocol";
import { clearsByItself, onItsWay, type MessageRecord } from "./contract";

/** Whether the transcript shows the message's turn over. A turn can have several replies: only the newest one says so. */
function turnEnded(entries: readonly SessionMessageEntry[], messageId: string) {
  const start = entries.findIndex(entry => entry.id === messageId);
  if (start < 0) return false;
  const reply = entries.slice(start + 1).filter(entry => entry.role === "assistant").at(-1);
  return reply?.status === "complete" || reply?.status === "aborted";
}

/**
 * The message whose turn runs, before one that is only on its way to it. Null when no message has the running turn (an
 * Intern's own): that Stop is for whatever runs.
 */
export function toStop(records: readonly MessageRecord[], entries: readonly SessionMessageEntry[]): string | null {
  const open = records.filter(record => onItsWay(record) && (record.state !== "held" || clearsByItself(record.heldReason)) && !turnEnded(entries, record.messageId));
  const newest = (...states: string[]) => open.filter(record => states.includes(record.state)).sort((a, b) => b.acceptedAt - a.acceptedAt)[0]?.messageId;
  return newest("started") ?? newest("delivered") ?? newest("accepted", "held") ?? null;
}
