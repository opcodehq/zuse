import type { Chat } from "@/core/protocol";
import { captainTarget, coordinatorShaped, isZapperWorker, type AttentionView } from "@/core/attention-model";

/** Quiet regular roots remain eligible; Zapper roles stay in the existing Zappers section. */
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
    && !coordinatorShaped(chat.id)
    && !captainTarget(view, chat.id)
    && !isZapperWorker(view, chat.id));
}
