// Ownership is shared by navigation, the sidebar, search, and Intern controls.
import { state } from "./store";
import { isInternChatId } from "./attention-model";
import { internsEnabled, leadEnabled } from "./experiments";

function findOwner(chatId: string | null | undefined, includeReserved: boolean) {
  const visited = new Set<string>();
  const pending = chatId ? [chatId] : [];
  while (pending.length) {
    const id = pending.pop()!;
    if (visited.has(id)) continue;
    visited.add(id);
    if (includeReserved && isInternChatId(id)) return { owner: undefined };
    const owner = state.interns.find(
      (z) =>
        z.coordinatorChatId === id ||
        z.previousCoordinatorChats.includes(id) ||
        z.workers.some((w) => w.chatId === id),
    );
    if (owner) return { owner };
    const chat = state.chats[id];
    if (chat?.threadId) pending.push(chat.threadId);
    if (chat?.parentChatId) pending.push(chat.parentChatId);
  }
  return undefined;
}

export function internForChat(chatId: string | null | undefined) {
  if (!internsEnabled()) return undefined;
  return findOwner(chatId, false)?.owner;
}

export const isInternChat = (chatId: string) => !!findOwner(chatId, !internsEnabled());
export const hiddenInternChat = (chatId: string | null) =>
  !!chatId && (internsEnabled() ? !leadEnabled() && !!internForChat(chatId)?.lead : isInternChat(chatId));
