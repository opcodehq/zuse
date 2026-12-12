// Sidebar sizes describe GitHub PR changes, independent of the checkout's dirty files.
import type { Chat } from "@/core/protocol";
import { linkedPullRequests, linkedPrCounts } from "@/features/workspace/store";

export function diffFor(chat: Chat): { additions: number; deletions: number } | null {
  return linkedPrCounts(linkedPullRequests(chat.id, chat.deviceId));
}
