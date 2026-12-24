// A message that ended badly and that no transcript holds: its computer died before running it, or the server ended it.
// Only its record has what the person wrote, so it is shown from there, in its place in the conversation.
import type { SessionMessageEntry } from "@/core/protocol";
import { failureClass, failureWording, type Wording } from "../failureClass";
import { isInternal, type MessageRecord } from "./contract";

const ended = (record: MessageRecord) => record.state === "failed" || record.state === "interrupted";

/** `MessageRecord::settled` of crates/protocol/src/messages.rs: over, nobody is asked anything, and the history has its text. */
export const settled = (record: MessageRecord) =>
  record.state === "finished" || record.state === "cancelled" || (ended(record) && !record.noticeOpen && record.startedAt !== undefined);

/** The records that ended badly and are shown from here, unless the transcript has the message. */
export const unrun = (records: MessageRecord[], shown: { has(messageId: string): boolean }) =>
  records.filter(record => ended(record) && !isInternal(record) && !settled(record) && !shown.has(record.messageId)).sort((a, b) => a.acceptedAt - b.acceptedAt);

/** Puts each entry after everything that was there when it was sent. */
export function placed(entries: readonly SessionMessageEntry[], extra: SessionMessageEntry[]): readonly SessionMessageEntry[] {
  const rows = [...entries];
  for (const entry of extra) {
    let at = rows.length;
    while (at && rows[at - 1]!.createdAt > entry.createdAt) at--;
    rows.splice(at, 0, entry);
  }
  return rows;
}

/** Why it ended, in the desktop's words (`notice_wording`). Retry is only named where the server takes one. */
export function endedWords(record: MessageRecord): Wording {
  const known = failureWording(failureClass(record.outcomeCode));
  if (known) return record.canRetry || !/retry/i.test(known.next) ? known : { ...known, next: "Send it as a new message." };
  if (record.startedAt !== undefined) return { title: "The turn failed", next: record.canRetry ? "It started and then stopped. Retry to run it again." : "It started and then stopped. Send it as a new message." };
  if (record.state === "interrupted" && !record.canRetry) return { title: "Couldn't confirm this message", next: "It may have run. Check its reply." };
  return { title: "Message didn't go through", next: record.canRetry ? "The computer couldn't run it. Retry to send it again." : "The computer couldn't run it. Send it as a new message." };
}
