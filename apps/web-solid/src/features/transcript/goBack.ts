// "Edit from here": the chat goes back to just before a message you sent, and that message becomes the draft again.
// The chat's own computer does the going back (crates/protocol/src/rewind.rs).
import { chatRequest } from "@/core/chat";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import type { RewindMark } from "@/core/protocol";
import { RpcError } from "@/core/rpc";
import { state } from "@/core/store";
import { uuid } from "@/core/util";
import { view } from "@/core/view";
import { openCloud } from "@/features/composer/cloudTarget";
import { readableDraft } from "@/features/composer/completion";
import { addAttachment, attachmentsFor, focusComposer, removeAttachment, setDraft, snapshotDraft, type Draft } from "@/features/composer/drafts";
import { besides } from "@/features/composer/pastedKeys";
import { queueEdit } from "@/features/composer/queueEdit";
import { stageFiles } from "@/features/composer/send";
import { fetchAttachments } from "@/features/export/collect";
import { coordinatorOf } from "@/features/interns/state";
import { imageMime } from "@/ui/imageUrl";
import { toast } from "@/ui/primitives";
import { createSignal } from "solid-js";
import { isImagePath, parseAttachments, userRawText } from "./model";

const CAPABILITY = "message-rewind-v1";

export type FilesReason = "notAWorktree" | "shared" | "conflicts" | "noSnapshot";
export type ChangedFile = { path: string; additions: number; deletions: number };
export type RewindFiles = { state: "unchanged" } | { state: "changed"; count: number; files: ChangedFile[] } | { state: "unavailable"; reason: FilesReason };
export interface RewindPreview { stopsWork: boolean; files: RewindFiles }
interface RewindOutcome { notRestored?: string[] }

/** The chat's computer knows how to go back, and the chat is that computer's to change: the server decides what a cloud
 *  chat holds, and an Intern keeps its own record. */
export function canGoBack(chatId: string | null) {
  const chat = chatId ? state.chats[chatId] : undefined;
  return !!chat && !chat.archived && !openCloud && !coordinatorOf(chat.id) && !!state.devices[chat.deviceId]?.capabilities?.includes(CAPABILITY);
}

interface Question { chatId: string; messageId: string; preview: RewindPreview }
const [question, setQuestion] = createSignal<Question | null>(null);
/** The message being worked on: its footer shows that it is. */
const [goingBackTo, setGoingBackTo] = createSignal<string | null>(null);
const [undoing, setUndoing] = createSignal(false);
export { goingBackTo, question, undoing };
export const closeQuestion = () => { setQuestion(null); focusComposer(); };

const wentWrong = (what: string, error: unknown) => toast(`Couldn't ${what}: ${error instanceof Error ? error.message : String(error)}`, "danger");

/** Ask what going back would change, and go straight back when there is nothing to decide. */
export async function editFromHere(chatId: string, messageId: string) {
  if (goingBackTo() || question()) return;
  if (queueEdit()?.chatId === chatId) return void toast("Finish editing the queued message first.");
  setGoingBackTo(messageId);
  try {
    const preview = await rpc.call<RewindPreview>(M.PREVIEW_REWIND, chatRequest(chatId, { messageId }));
    setGoingBackTo(null);
    if (view.selectedChatId !== chatId) return;
    if (!preview.stopsWork && preview.files.state === "unchanged") await goBack(chatId, messageId, false);
    else setQuestion({ chatId, messageId, preview });
  } catch (error) {
    wentWrong("go back", error);
  } finally {
    setGoingBackTo(null);
  }
}

/** By chat: what the last one put in the draft, for Undo to take out again. */
const returned = new Map<string, { rewindId: string; before: Draft; after: string; files: string[] }>();
const written = (chatId: string) => JSON.stringify(snapshotDraft(chatId));
/** The chat may have gone back. A computer in between passes a lost answer on as text. */
const unanswered = (error: unknown) => error instanceof RpcError && (error.outcomeUnknown || error.message.startsWith("transport: ") || error.message === "connection closed");

export async function goBack(chatId: string, messageId: string, restoreFiles: boolean) {
  setQuestion(null);
  const entry = state.transcript?.chatId === chatId ? state.transcript.messages.find(entry => entry.id === messageId) : undefined;
  if (!entry) return;
  setGoingBackTo(messageId);
  try {
    const { text, attachments } = parseAttachments(userRawText(entry));
    // Read while the message still names them.
    const { bytes, failed } = await fetchAttachments(attachments.map(file => file.path), state.chats[chatId]?.deviceId ?? null);
    const rewindId = uuid();
    try {
      sayWhatStayed(await rpc.call<RewindOutcome>(M.REWIND_CHAT, chatRequest(chatId, { messageId, rewindId, restoreFiles })));
    } catch (error) {
      // Without an answer the chat may have gone back: the message must not be lost with it.
      if (!unanswered(error)) throw error;
      wentWrong("go back", error);
    }
    const files = attachments.flatMap(({ path, name }) => {
      const data = bytes.get(path);
      return data ? [new File([data as BlobPart], name, { type: isImagePath(path) ? imageMime(path) : "" })] : [];
    });
    placeMessage(chatId, rewindId, text, files, attachments.filter(file => failed.includes(file.path)).map(file => file.name));
  } catch (error) {
    wentWrong("go back", error);
  } finally {
    setGoingBackTo(null);
  }
}

/** The files a message mentions are named in its text by chips only the desktop app draws. */
const withoutChips = (text: string) => text.replace(/\[((?:[^\]\\]|\\.)*)\]\(zuse-(?:image|attachment):\d+\)/g, (_, label: string) => label.replace(/\\(.)/g, "$1"));

/** Put a removed message into its chat's draft, ahead of what is there. */
function placeMessage(chatId: string, rewindId: string, text: string, files: File[], lost: string[]) {
  const before = snapshotDraft(chatId);
  // Going back twice in a row is one Undo, so it takes both out.
  const last = returned.get(chatId);
  const earlier = last?.after === written(chatId) ? last : undefined;
  const message = readableDraft(withoutChips(text));
  const typed = besides(before, message.keys ?? []);
  setDraft(chatId, {
    text: typed.text.trim() ? `${message.text}\n\n${typed.text}` : message.text,
    mentions: [...message.mentions, ...typed.mentions],
    keys: [...(message.keys ?? []), ...typed.keys],
  });
  const own = new Set(attachmentsFor(chatId).map(file => file.id));
  stageFiles(files, chatId);
  // One that can't be read stays, saying so, until it is removed.
  for (const name of lost) addAttachment(chatId, { id: uuid(), name, mime: "", size: 0, file: new File([], name), error: "This file could not be returned. Attach it again." });
  queueMicrotask(() => {
    const files = attachmentsFor(chatId).map(file => file.id).filter(id => !own.has(id));
    returned.set(chatId, { rewindId, before: earlier?.before ?? before, after: written(chatId), files: [...(earlier?.files ?? []), ...files] });
  });
  focusComposer();
}

export async function undoGoingBack(chatId: string, mark: RewindMark) {
  if (undoing()) return;
  setUndoing(true);
  try {
    sayWhatStayed(await rpc.call<RewindOutcome>(M.UNDO_REWIND, chatRequest(chatId, { rewindId: mark.id })));
    // The message is back in the chat: take it out of the draft, unless it was changed there.
    const last = returned.get(chatId);
    returned.delete(chatId);
    if (last?.rewindId === mark.id && last.after === written(chatId)) {
      setDraft(chatId, last.before);
      for (const id of last.files) removeAttachment(chatId, id);
    }
  } catch (error) {
    wentWrong("undo", error);
  } finally {
    setUndoing(false);
  }
}

function sayWhatStayed(outcome: RewindOutcome | null) {
  if (outcome?.notRestored?.length) toast(`Left as they were: ${outcome.notRestored.join(", ")}`);
}
