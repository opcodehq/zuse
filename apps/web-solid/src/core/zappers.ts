// Ownership is shared by navigation, the sidebar, search, and Zapper controls.
import { state } from "./store";
import { isZapperChatId } from "./attention-model";
import { zappersEnabled } from "./experiments";

function findOwner(chatId: string | null | undefined, includeReserved: boolean) {
  const visited = new Set<string>();
  const pending = chatId ? [chatId] : [];
  while (pending.length) {
    const id = pending.pop()!;
    if (visited.has(id)) continue;
    visited.add(id);
    if (includeReserved && isZapperChatId(id)) return { owner: undefined };
    const owner = state.zappers.find(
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

export function zapperForChat(chatId: string | null | undefined) {
  if (!zappersEnabled()) return undefined;
  return findOwner(chatId, false)?.owner;
}

export const isZapperChat = (chatId: string) => !!findOwner(chatId, !zappersEnabled());
export const hiddenZapperChat = (chatId: string | null) => !!chatId && !zappersEnabled() && isZapperChat(chatId);
