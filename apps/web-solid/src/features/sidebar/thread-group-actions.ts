// Actions on an Activity thread group: pin/unpin, settle/reopen, snooze/wake, new thread in group.
import type { Shelf } from "@/core/activity-model";
import { state } from "@/core/store";
import { view } from "@/core/view";
import { createEffect, createRoot } from "solid-js";
import { newChat } from "./actions";
import { changeAttention, chatTarget, reopenChat, setChatAttention } from "./attention";
import { activityBuckets, projectGroup } from "./model";
import { pendingNewThreadGroup, setPendingNewThreadGroup } from "./overlay";
import { changeThreadGroup, pinnedIds, setPinned, threadGroupFor, threadGroups } from "./pins";
import { now } from "./util";

function memberIdsInShelf(shelf: Shelf, groupId: string): string[] {
  const group = threadGroups().find((g) => g.id === groupId);
  if (!group) return [];
  const { buckets } = activityBuckets(now());
  const inShelf = new Set(buckets[shelf].map((entry) => entry.chat.id));
  // Pinned groups may hold promoted Active members too.
  if (shelf === "pinned") {
    const anyPinned = group.sessionIds.some((id) => inShelf.has(id));
    if (anyPinned) {
      for (const entry of buckets.active) inShelf.add(entry.chat.id);
    }
  }
  return group.sessionIds.filter((id) => inShelf.has(id));
}

export function pinThreadGroup(shelf: Shelf, groupId: string) {
  if (shelf === "pinned") {
    const pins = new Set(pinnedIds());
    const group = threadGroups().find((g) => g.id === groupId);
    if (!group) return;
    for (const id of group.sessionIds) {
      if (pins.has(id)) setPinned(id, false, false);
    }
  } else {
    for (const id of memberIdsInShelf(shelf, groupId)) setPinned(id, true, false);
  }
}

export function settleThreadGroup(shelf: Shelf, groupId: string) {
  for (const id of memberIdsInShelf(shelf, groupId)) {
    if (id.startsWith("cloud:")) {
      void changeAttention({ kind: "cloudWorkspace", workspaceId: id.slice(6) }, { mode: shelf === "settled" ? "active" : "settled" });
    } else if (shelf === "settled") {
      reopenChat(id);
    } else {
      setChatAttention(id, { mode: "settled" });
    }
  }
}

export function snoozeThreadGroup(shelf: Shelf, groupId: string, untilIso: string) {
  for (const id of memberIdsInShelf(shelf, groupId)) {
    if (id.startsWith("cloud:")) {
      void changeAttention({ kind: "cloudWorkspace", workspaceId: id.slice(6) }, { mode: "snoozed", until: untilIso });
    } else {
      const target = chatTarget(id);
      if (target) void changeAttention(target, { mode: "snoozed", until: untilIso });
    }
  }
}

export function wakeThreadGroup(groupId: string) {
  for (const id of memberIdsInShelf("snoozed", groupId)) {
    if (id.startsWith("cloud:")) {
      void changeAttention({ kind: "cloudWorkspace", workspaceId: id.slice(6) }, { mode: "active" });
    } else {
      reopenChat(id);
    }
  }
}

export function newThreadInGroup(groupId: string) {
  const group = threadGroups().find((g) => g.id === groupId);
  const firstChat = group?.sessionIds.map((id) => state.chats[id]).find((c): c is NonNullable<typeof c> => !!c);
  const projectKey = firstChat ? projectGroup(firstChat).key : undefined;
  setPendingNewThreadGroup(groupId);
  newChat(projectKey);
}

// Claim the next newly created chat after "New thread in group".
if (typeof window !== "undefined") {
  createRoot(() => {
    let lastSelected: string | null = null;
    createEffect(
      () => view.selectedChatId,
      (selected) => {
        const pending = pendingNewThreadGroup();
        if (pending && selected && selected !== lastSelected && state.chats[selected] && !threadGroupFor(selected)) {
          setPendingNewThreadGroup(null);
          changeThreadGroup({ action: "assign", sessionId: selected, groupId: pending });
        }
        lastSelected = selected;
      },
    );
  });
}
