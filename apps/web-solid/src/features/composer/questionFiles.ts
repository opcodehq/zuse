// Files on an agent's open question. Each page of it is a draft slot of its own beside its chat's, so staging,
// previews and the reload copy are the composer's.
import type { Attachment } from "./drafts";
import { attachmentsFor, composer, restoreAttachments, takeAttachments } from "./drafts";

/** The most files the answers to one request carry (crates/protocol/src/answer_files.rs). */
export const MAX_ANSWER_FILES = 20;
const MARK = "#question:";

export const questionSlot = (chatId: string, requestId: string, page: number) => `${chatId}${MARK}${requestId}#${page}`;
/** The chat a draft slot belongs to, "" for the new-chat canvas. */
export const slotChat = (slot: string) => slot.split(MARK)[0]!;

/** The files of every page of a request, in the order of its questions. */
export const answerFiles = (chatId: string, requestId: string, pages: number): Attachment[][] =>
  Array.from({ length: pages }, (_, page) => attachmentsFor(questionSlot(chatId, requestId, page)));

/** The chat's requests that have files staged. */
export function requestsWithFiles(chatId: string): string[] {
  const slots = Object.keys(composer.attachments).filter(slot => slot.startsWith(chatId + MARK) && attachmentsFor(slot).length);
  return [...new Set(slots.map(slot => slot.slice(chatId.length + MARK.length, slot.lastIndexOf("#"))))];
}

/** A request closed: files it was `answered` with are done, and the others go to the chat's next message. */
export function releaseFiles(chatId: string, requestId: string, answered: boolean) {
  for (const slot of Object.keys(composer.attachments)) {
    if (!slot.startsWith(`${chatId}${MARK}${requestId}#`)) continue;
    const files = takeAttachments(slot);
    if (!answered) restoreAttachments(chatId, files);
  }
}
