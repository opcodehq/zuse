// Transcript actions: each is one engine request. Nothing here edits server data locally.
import { chatRequest } from "@/core/chat";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import type { Chat } from "@/core/protocol";
import { RpcError } from "@/core/rpc";
import { holdsReference } from "@/core/secretReference";
import { state } from "@/core/store";
import { openChat, view } from "@/core/view";
import { restoreAttachments, takeAttachments } from "@/features/composer/drafts";
import { questionSlot } from "@/features/composer/questionFiles";
import { placeFiles } from "@/features/composer/send";
import { readCloudTarget } from "@/features/connection/cloud";
import { toast } from "@/ui/primitives";
import { createEffect, createRoot, createStore } from "solid-js";

const errorText = (error: unknown) => (error instanceof Error ? error.message : String(error));

function failure(action: string, error: unknown) {
  // A dropped connection mid-mutation may still have applied it; never resend on the user's behalf.
  if (error instanceof RpcError && error.outcomeUnknown) toast(`${action} may have completed. Check before trying again.`, "danger");
  else toast(`${action} failed: ${errorText(error)}`, "danger");
}

// ---------------------------------------------------------------------------
// Agent questions and approvals
// ---------------------------------------------------------------------------

export interface InputAnswer {
  questionId: string;
  labels: string[];
  /** The files given with it, by their paths on the chat's computer. */
  attachments?: string[];
}

/** Requests answered from this tab, hidden until the engine resolves the part. */
const [answered, setAnswered] = createStore<Record<string, true>>({});
export const isAnswered = (requestId: string) => !!answered[requestId];

/** Answers lost with a dropped connection: hidden only until the next connection's history says whether they landed. */
const unsure = new Map<string, { chatId: string; epoch: number }>();

createRoot(() => {
  createEffect(() => [state.epoch, state.transcript?.chatId, state.transcript?.syncedEpoch] as const, ([epoch, chatId, syncedEpoch]) => {
    for (const [requestId, at] of unsure) {
      if (epoch <= at.epoch) continue;
      // The open chat's fresh reset decides; any other chat reloads its history before showing a card anyway.
      if (chatId === at.chatId && syncedEpoch !== epoch) continue;
      unsure.delete(requestId);
      setAnswered(draft => { delete draft[requestId]; });
    }
  });
});

/** Whether the answer was taken. */
async function answer(chatId: string, requestId: string, action: string, send: () => Promise<unknown>) {
  setAnswered(draft => { draft[requestId] = true; });
  try {
    await send();
    return true;
  } catch (error) {
    if (error instanceof RpcError && error.outcomeUnknown) unsure.set(requestId, { chatId, epoch: state.epoch });
    else setAnswered(draft => { delete draft[requestId]; });
    failure(action, error);
    return false;
  }
}

/** Sends the answers once the `files` of each are on the chat's computer. The files stay staged when that fails. */
export async function respondInput(chatId: string, requestId: string, answers: InputAnswer[]) {
  const slots = answers.map((_, page) => questionSlot(chatId, requestId, page));
  const files = slots.map(takeAttachments);
  const taken = await answer(chatId, requestId, "Answer", async () => {
    const deviceId = state.chats[chatId]?.deviceId ?? "";
    const placed = await Promise.all(files.map(list => placeFiles(list, deviceId)));
    const named = answers.map((said, page) => (placed[page]!.length ? { ...said, attachments: placed[page]! } : said));
    await rpc.call(M.QUEUE_COMMAND, chatRequest(chatId, { command: { kind: "respondInput", requestId, answers: named } }));
  });
  if (!taken) slots.forEach((slot, page) => { if (files[page]!.length) restoreAttachments(slot, files[page]!); });
  return taken;
}

/** Resolves to what is wrong with a 1Password reference: its card stays open until the engine has read it. */
export async function submitSecret(chatId: string, requestId: string, secretId: string, value: string, decline: boolean): Promise<string | null> {
  const send = () => rpc.call(M.SUBMIT_PRIVATE_SECRET, chatRequest(chatId, { requestId, secretId, decline, value: decline ? "" : value }));
  if (decline || !holdsReference(value)) {
    await answer(chatId, requestId, "Secret", send);
    return null;
  }
  try {
    await send();
    setAnswered(draft => { draft[requestId] = true; });
    return null;
  } catch (error) {
    return errorText(error);
  }
}

// ---------------------------------------------------------------------------
// Fork
// ---------------------------------------------------------------------------

export type ForkTarget = "conversation" | "thread";

export interface ForkMenuOption {
  target: ForkTarget;
  label: string;
  detail: string;
}

export const LOCAL_FORK_MENU: ForkMenuOption[] = [
  { target: "conversation", label: "Fork in same worktree", detail: "Continue from here in a new tab on these same files" },
  { target: "thread", label: "Fork in new worktree", detail: "Continue from here in a new thread with its own isolated worktree" },
];

export const CLOUD_FORK_MENU: ForkMenuOption[] = [
  { target: "conversation", label: "Fork in same machine", detail: "Continue from here in a new tab inside this cloud machine" },
  { target: "thread", label: "Fork in new machine", detail: "Continue from here in a fresh cloud machine" },
];

export function forkMenu(isCloud: boolean): ForkMenuOption[] {
  return isCloud ? CLOUD_FORK_MENU : LOCAL_FORK_MENU;
}

let forking = false;

/** Fork `chatId` through its latest completed response and open the copy (desktop `fork_chat`). */
export async function forkChat(chatId: string, target: ForkTarget) {
  const source = state.chats[chatId];
  if (!source || forking) return;
  forking = true;
  try {
    let placement: Record<string, unknown> = { kind: target };
    const space = target === "thread" && source.spaceId ? state.spaces[source.spaceId] : undefined;
    if (space?.gitDetected && space.deviceId === source.deviceId) {
      // The outcome flattens the worktree's fields (`CreateWorktreeOutcome`).
      let worktree: { path: string; branch: string; checkoutId?: string | null };
      try {
        worktree = await rpc.call(M.CREATE_WORKTREE, {
          repoPath: space.path,
          branch: source.branch?.trim() || "HEAD",
          spaceId: space.id,
          targetDeviceId: source.deviceId,
        });
      } catch (error) {
        return failure("Creating a worktree for the fork", error);
      }
      placement = { kind: "thread", cwd: worktree.path, branch: worktree.branch, checkoutId: worktree.checkoutId ?? null };
    }
    const chat = await rpc.call<Chat>(M.FORK_SIDE_CHAT, {
      chatId: crypto.randomUUID(),
      sourceChatId: chatId,
      placement,
      targetDeviceId: source.deviceId,
    });
    if (chat?.id) openChat(chat.id);
  } catch (error) {
    failure("Fork", error);
  } finally {
    forking = false;
  }
}

// ---------------------------------------------------------------------------
// Conversation tabs (desktop `thread_conversation_tabs`)
// ---------------------------------------------------------------------------

const CLOSED = "zuse.web.closedConversations.v1";
const [closed, setClosed] = createStore<Record<string, string[]>>(load());

function load(): Record<string, string[]> {
  try {
    return JSON.parse(localStorage.getItem(CLOSED) ?? "{}") as Record<string, string[]>;
  } catch {
    return {};
  }
}
function save() {
  try {
    localStorage.setItem(CLOSED, JSON.stringify(closed));
  } catch {
    // Private windows may refuse storage; closed tabs then last for the session.
  }
}

// A cloud chat's computer also lists the chat itself, which holds its conversations and has no messages of its own.
const cloudChat = (() => { try { return !!readCloudTarget(); } catch { return false; } })();
export const threadOf = (chat: Chat) => chat.threadId ?? chat.id;
const lastActive = (chat: Chat) => Date.parse(chat.lastMessageAt ?? chat.createdAt) || 0;

/** The selected thread's open tabs, closed conversations (newest first) and the open chat's side chats. An open
 *  side chat shows its parent's strip with its own tab active, so the way back stays one click away. */
export function conversationTabs() {
  const selected = view.selectedChatId ? state.chats[view.selectedChatId] : undefined;
  if (!selected) return null;
  const parent = selected.parentChatId ? state.chats[selected.parentChatId] : undefined;
  const anchor = parent && !parent.parentChatId ? parent : selected;
  const root = threadOf(anchor);
  const rows = Object.values(state.chats)
    .filter((chat) => threadOf(chat) === root && !chat.parentChatId && !chat.archived && !(cloudChat && chat.id === root && chat !== anchor))
    .sort((a, b) => Number(a.id !== root) - Number(b.id !== root) || Date.parse(a.createdAt) - Date.parse(b.createdAt));
  const hiddenIds = closed[root] ?? [];
  const open = rows.filter((chat) => chat.id === anchor.id || !hiddenIds.includes(chat.id));
  if (!open.includes(anchor)) open.unshift(anchor);
  const hidden = rows.filter((chat) => !open.includes(chat)).sort((a, b) => lastActive(b) - lastActive(a));
  const side = Object.values(state.chats)
    .filter((chat) => chat.parentChatId === anchor.id && (!chat.archived || chat.id === selected.id))
    .sort((a, b) => Date.parse(a.createdAt) - Date.parse(b.createdAt));
  return { root, open, hidden, side, selected, anchor };
}

/** Close a tab; the conversation stays in the thread's history. The last open tab never closes. */
export function closeConversation(chatId: string) {
  const tabs = conversationTabs();
  if (!tabs || tabs.open.length <= 1) return;
  const ids = tabs.open.map((chat) => chat.id);
  const at = ids.indexOf(chatId);
  if (at < 0) return;
  const neighbour = ids[at + 1] ?? ids[at - 1];
  setClosed(draft => { draft[tabs.root] = ((list = []) => (list.includes(chatId) ? list : [...list, chatId]))(draft[tabs.root]); });
  save();
  if (view.selectedChatId === chatId && neighbour) openChat(neighbour);
}

export function restoreConversation(chatId: string) {
  const tabs = conversationTabs();
  if (tabs) {
    setClosed(draft => { draft[tabs.root] = ((list = []) => list.filter((id) => id !== chatId))(draft[tabs.root]); });
    save();
  }
  openChat(chatId);
}

let creating = false;

/** The strip's `+`: a new conversation in this thread, sharing its checkout. */
export async function addConversation() {
  const tabs = conversationTabs();
  if (!tabs || tabs.anchor.archived || creating) return;
  creating = true;
  try {
    const chat = await rpc.call<Chat>(M.CREATE_THREAD_SESSION, {
      chatId: crypto.randomUUID(),
      threadId: tabs.root,
      targetDeviceId: tabs.anchor.deviceId,
    });
    if (chat?.id) openChat(chat.id);
  } catch (error) {
    failure("New conversation", error);
  } finally {
    creating = false;
  }
}
