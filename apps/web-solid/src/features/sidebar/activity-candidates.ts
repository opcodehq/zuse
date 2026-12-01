import type { Chat } from "@/core/protocol";
import { captainTarget, isZapperWorker, type AttentionView } from "@/core/attention-model";

/**
 * Quiet regular roots remain eligible; Zapper roles stay in the existing Zappers section. A
 * coordinator no loaded Zapper or binding claims is an orphan Standard lists in its project, so
 * Activity lists it among regular roots too (candidates wait for every Zapper list).
 */
export function selectActivityCandidates(
  chats: Chat[],
  view: AttentionView,
  hasSpace: (id: string) => boolean,
  archived: (chat: Chat) => boolean,
): Chat[] {
  return chats.filter(chat =>
    !chat.parentChatId && !chat.threadId && !archived(chat)
    && !chat.id.startsWith("voice-orchestrator-")
    && (!chat.spaceId || hasSpace(chat.spaceId))
    && !captainTarget(view, chat.id)
    && !isZapperWorker(view, chat.id));
}
