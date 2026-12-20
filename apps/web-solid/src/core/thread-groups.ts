// Pure thread-group types, projections and Activity-sidebar grouping helpers,
// mirroring crates/protocol/src/thread_groups.rs.
import type { Shelf } from "./activity-model";

export const MAX_THREAD_GROUP_NAME_CHARS = 80;
export const MAX_TOGGLED_THREAD_GROUPS = 200;

export const THREAD_GROUP_COLORS = [
  "blue",
  "purple",
  "pink",
  "red",
  "orange",
  "amber",
  "green",
  "teal",
  "cyan",
  "gray",
] as const;

export type ThreadGroupColor = (typeof THREAD_GROUP_COLORS)[number];

export const THREAD_GROUP_ICONS = [
  "folder-tree",
  "folder",
  "bookmark",
  "flag",
  "tag",
  "star",
  "globe",
  "cloud",
  "terminal",
  "file-code",
  "magic-stick-3",
  "action-build",
  "action-debug",
  "checklist",
  "widget",
  "bot",
] as const;

export interface ThreadGroup {
  id: string;
  name: string;
  icon?: string | null;
  color?: string | null;
  sessionIds: string[];
}

export type ThreadGroupChange =
  | { action: "create"; id: string; name: string; icon?: string | null; color?: string | null; sessionIds?: string[] }
  | { action: "update"; id: string; name: string; icon?: string | null; color?: string | null }
  | { action: "dissolve"; id: string }
  | { action: "assign"; sessionId: string; groupId: string | null; after?: string | null; before?: string | null };

export function normalizeThreadGroupName(raw: string): string | null {
  const cleaned = raw.replace(/\p{Cc}/gu, " ").trim();
  if (!cleaned) return null;
  const clamped = [...cleaned].slice(0, MAX_THREAD_GROUP_NAME_CHARS).join("").trim();
  return clamped || null;
}

function insertIndex(ids: string[], after?: string | null, before?: string | null) {
  const b = before ? ids.indexOf(before) : -1;
  if (b >= 0) return b;
  const a = after ? ids.indexOf(after) : -1;
  return a >= 0 ? a + 1 : ids.length;
}

export function projectThreadGroupChange(change: ThreadGroupChange, groups: ThreadGroup[]): ThreadGroup[] {
  switch (change.action) {
    case "create": {
      if (groups.some(g => g.id === change.id)) return groups;
      const name = normalizeThreadGroupName(change.name);
      if (!name) return groups;
      const unique = [...new Set(change.sessionIds ?? [])];
      const cleaned = groups.map(g => ({ ...g, sessionIds: g.sessionIds.filter(id => !unique.includes(id)) }));
      return [...cleaned, { id: change.id, name, icon: change.icon ?? null, color: change.color ?? null, sessionIds: unique }];
    }
    case "update": {
      const name = normalizeThreadGroupName(change.name);
      return groups.map(g =>
        g.id === change.id
          ? { ...g, name: name ?? g.name, icon: change.icon ?? null, color: change.color ?? null }
          : g,
      );
    }
    case "dissolve":
      return groups.filter(g => g.id !== change.id);
    case "assign":
      return groups.map(g => {
        const ids = g.sessionIds.filter(id => id !== change.sessionId);
        if (g.id !== change.groupId) return { ...g, sessionIds: ids };
        ids.splice(insertIndex(ids, change.after, change.before), 0, change.sessionId);
        return { ...g, sessionIds: ids };
      });
  }
}

export const threadGroupStartsCollapsed = (shelf: Shelf) => shelf === "snoozed" || shelf === "settled";

export const threadGroupCollapseKey = (shelf: Shelf, groupId: string) =>
  threadGroupStartsCollapsed(shelf) ? `${shelf}:${groupId}` : groupId;

export function threadGroupCollapsed(shelf: Shelf, groupId: string, toggled: readonly string[]): boolean {
  return toggled.includes(threadGroupCollapseKey(shelf, groupId)) !== threadGroupStartsCollapsed(shelf);
}

export function toggleThreadGroupCollapse(toggled: readonly string[], shelf: Shelf, groupId: string): string[] {
  const key = threadGroupCollapseKey(shelf, groupId);
  return toggled.includes(key)
    ? toggled.filter(k => k !== key)
    : [...toggled, key].slice(-MAX_TOGGLED_THREAD_GROUPS);
}

export type GroupIndicator = "working" | "awaitingInput" | "errored" | "completed" | "idle";
const URGENCY: Record<GroupIndicator, number> = { awaitingInput: 4, working: 3, errored: 2, completed: 1, idle: 0 };

export function collapsedGroupIndicator(indicators: Iterable<GroupIndicator>): GroupIndicator | null {
  let best: GroupIndicator | null = null;
  for (const ind of indicators) {
    if (ind === "idle") continue;
    if (best === null || URGENCY[ind] > URGENCY[best]) best = ind;
  }
  return best;
}

/**
 * Cluster grouped members adjacently within one shelf.
 * - Inside a group, members keep their `sessionIds` order.
 * - When `groupsFirst` is true (Active shelf), groups list above ungrouped items.
 * - Otherwise (Pinned, Snoozed, Settled), each group sits at its highest-ranked member's position.
 */
export function clusterGroupedMembers<T extends { id: string }>(
  members: readonly T[],
  groupOf: ReadonlyMap<string, { groupId: string; order: number }>,
  groupsFirst: boolean,
): T[] {
  if (!groupOf.size || !members.length) return [...members];
  const groupOrder: string[] = [];
  const grouped = new Map<string, T[]>();
  const ungrouped: T[] = [];
  const slots: (string | null)[] = [];
  for (const member of members) {
    const info = groupOf.get(member.id);
    if (info) {
      if (!grouped.has(info.groupId)) {
        groupOrder.push(info.groupId);
        grouped.set(info.groupId, []);
        slots.push(info.groupId);
      }
      grouped.get(info.groupId)!.push(member);
    } else {
      slots.push(null);
      ungrouped.push(member);
    }
  }
  for (const list of grouped.values()) {
    list.sort((a, b) => (groupOf.get(a.id)?.order ?? 0) - (groupOf.get(b.id)?.order ?? 0));
  }
  if (groupsFirst) {
    return [...groupOrder.flatMap(gid => grouped.get(gid) ?? []), ...ungrouped];
  }
  const out: T[] = [];
  let u = 0;
  for (const slot of slots) {
    if (slot === null) out.push(ungrouped[u++]!);
    else out.push(...(grouped.get(slot) ?? []));
  }
  return out;
}
