// What the sidebar shows, derived from the store: row status, grouping, ordering and layout.
// Mirrors crates/ui (state.rs sidebar_chats, spaces.rs render_active_rows) and crates/protocol view.rs.
import { listedUnder } from "@/features/run-groups/store";
import { cloudActivityEntries, type CloudActivityEntry } from "./cloud-activity";
import { createEffect, createRoot, createSignal } from "solid-js";
import type { Chat, Session, Space } from "@/core/protocol";
import { state } from "@/core/store";
import { isArchived, titleOf } from "./overlay";
import { onScopeSwitch, pinnedIds, sections, threadGroups, type SidebarSection } from "./pins";
import { isCollapsed, isThreadGroupCollapsed, option, organization, shelfCollapsed, sidebarLayout } from "./prefs";
import { clusterGroupedMembers, collapsedGroupIndicator, type ThreadGroup } from "@/core/thread-groups";
import { basename, time } from "./util";
import { deviceOnline } from "@/core/util";
import { isInternChat } from "@/core/interns";
import { captainTarget, coordinatorShaped, isInternWorker, matchesFilter, takeSearchFilter } from "@/core/attention-model";
import { attentionView, chatAttentionState, chatSidebarRow } from "./attention";
import { threadRoot } from "@/core/attention-model";
import { SHELF_EMPTY, SHELF_LABEL, activitySignals, activeRank, quietShelf, shelfFor, type Shelf } from "@/core/activity-model";
import { activityCandidates, observeAll, activitySignalsSnapshot, rowChats } from "./activity";
import { view as uiView } from "@/core/view";
import { chatProvider } from "@/ui/harness";
import { cloudAvailable } from "@/features/connection/cloud-availability";
import { cloud, isArchived as cloudArchived, isDeleting as cloudDeleting, workspaceLabel } from "@/features/plugins-cloud/cloud/state";
import type { Workspace } from "@/features/plugins-cloud/cloud/types";
import { cloudAttention, cloudQuiet } from "./attention";

export type Indicator = "working" | "awaitingInput" | "errored" | "completed" | "idle";

/** A working or waiting session nobody refreshed inside this window belongs to a dead engine. */
const STALE_MS = 45_000;

export function unseen(chat: Chat) {
  const message = time(chat.lastMessageAt);
  if (!message) return false;
  const seen = time(chat.lastSeenAt);
  return !seen || message > seen;
}

function liveStatus(session: Session | undefined, at: number) {
  const status = session?.status;
  if (status === "errored" || status === "error") return "errored";
  if (status !== "working" && status !== "awaitingInput") return null;
  const updated = time(session?.updatedAt as string | undefined);
  return updated && at - updated > STALE_MS ? null : status;
}

export function indicatorFor(chat: Chat, at: number): Indicator {
  const live = liveStatus(state.sessions[chat.id], at);
  if (live === "working" || live === "awaitingInput") return live;
  if (live === "errored" && unseen(chat)) return "errored";
  return unseen(chat) ? "completed" : "idle";
}

const loudness: Record<Indicator, number> = { awaitingInput: 4, working: 3, errored: 2, completed: 1, idle: 0 };
const louder = (a: Indicator | undefined, b: Indicator) => (a === undefined || loudness[b] > loudness[a] ? b : a);

export type AwaitingKind = "question" | "permission" | "plan";
export const awaitingKind = (chatId: string) => (state.sessions[chatId]?.awaitingInput as AwaitingKind | undefined) ?? null;

/** Threads with a live working session, as the footer's agent count shows them. */
export function workingThreads(at: number) {
  if (sidebarLayout() === "activity") {
    const signals = activitySignalsSnapshot();
    return activityCandidates().filter(chat => {
      const signal = signals.get(chat.id) ?? { running: false, urgent: false };
      return signal.running && !signal.urgent;
    }).length;
  }
  const roots = new Set<string>();
  for (const chat of Object.values(state.chats)) {
    if (chat.parentChatId || isArchived(chat) || isInternChat(chat.id)) continue;
    if (liveStatus(state.sessions[chat.id], at) === "working") roots.add(listedUnder(chat.id) ?? chat.threadId ?? chat.id);
  }
  return roots.size;
}

// ---- spaces and projects ----

export const projectKey = (space: Space) => (space.repositoryId ? `repo:${space.repositoryId}` : space.id);
export const spaceName = (space: Space) => space.name?.trim() || basename(space.path);

/** The oldest member speaks for a repository's project, so it looks alike on every device. */
export function representative(space: Space) {
  if (!space.repositoryId) return space;
  let best = space;
  for (const other of Object.values(state.spaces)) {
    if (other.repositoryId !== space.repositoryId) continue;
    const a = time(other.createdAt);
    const b = time(best.createdAt);
    if (a < b || (a === b && other.id < best.id)) best = other;
  }
  return best;
}

/** Checkouts of one project, this device's first. */
export function projectMembers(key: string) {
  const local = state.localDeviceId;
  return Object.values(state.spaces)
    .filter((space) => projectKey(space) === key)
    .sort((a, b) => Number(b.deviceId === local) - Number(a.deviceId === local) || time(a.createdAt) - time(b.createdAt) || a.id.localeCompare(b.id));
}

export const spaceOf = (chat: Chat) => (chat.spaceId ? state.spaces[chat.spaceId] : undefined);
export const deviceName = (deviceId: string) => state.devices[deviceId]?.name;
export const isRemote = (chat: Chat) => !!state.localDeviceId && chat.deviceId !== state.localDeviceId;

export function projectGroup(chat: Chat): { key: string; name: string } {
  const space = spaceOf(chat);
  if (space) return { key: projectKey(space), name: spaceName(representative(space)) };
  if (chat.spaceId) return { key: chat.spaceId, name: "?" };
  return { key: `home:${chat.deviceId}`, name: "No project" };
}

/** Row sub-line: "project", "project @ device" for another machine, or the device alone. */
export function locationLabel(chat: Chat) {
  const space = spaceOf(chat);
  const project = space ? spaceName(space) : chat.spaceId ? "?" : null;
  const device = deviceName(chat.deviceId);
  if (project && device) return chat.deviceId === state.localDeviceId ? project : `${project} @ ${device}`;
  return project ?? device ?? "";
}

export function branchOf(chat: Chat) {
  const source = chat.sourceContext as { branch?: string } | null | undefined;
  return (source?.branch ?? chat.branch ?? "").trim();
}

export const harnessOf = (chat: Chat) => chatProvider(chat.config);

export function inProjectFilter(chat: Chat, filter: string | null) {
  if (!filter) return true;
  if (filter.startsWith("cloud-project:")) return false;
  if (chat.spaceId === filter) return true;
  const target = state.spaces[filter];
  const own = spaceOf(chat);
  return !!target && !!own && projectKey(own) === projectKey(target);
}

const activityAt = (chat: Chat) => time(chat.lastMessageAt) || time(chat.createdAt);

function compare(sort: "updated" | "created") {
  return (a: Chat, b: Chat) => {
    const primary = sort === "created" ? time(b.createdAt) - time(a.createdAt) : activityAt(b) - activityAt(a);
    return primary || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
  };
}

// ---- search (crates/ui shell/thread_search.rs) ----

function fieldScore(haystack: string, term: string, weight: number) {
  let best: number | null = null;
  for (let at = haystack.indexOf(term); at >= 0; at = haystack.indexOf(term, at + 1)) {
    const previous = haystack[at - 1];
    if (previous === undefined || !/[\p{L}\p{N}]/u.test(previous)) return weight + weight / 2;
    best = weight;
  }
  return best;
}

function scoreChat(chat: Chat, terms: string[]) {
  const space = spaceOf(chat);
  const fields: [string, number][] = [
    [titleOf(chat).toLowerCase(), 100],
    [(space ? spaceName(space) : "No project").toLowerCase(), 40],
    [branchOf(chat).toLowerCase(), 30],
    [(deviceName(chat.deviceId) ?? "").toLowerCase(), 20],
  ];
  let total = 0;
  for (const term of terms) {
    let best: number | null = null;
    for (const [haystack, weight] of fields) {
      const score = fieldScore(haystack, term, weight);
      if (score !== null && (best === null || score > best)) best = score;
    }
    if (best === null) return null;
    total += best;
  }
  return isArchived(chat) ? total / 2 : total;
}

// ---- layout ----

export type Zone =
  | { kind: "pinned"; groupId?: string }
  | { kind: "section"; id: string }
  | { kind: "regular" }
  | { kind: "shelf"; shelf: Shelf; groupId?: string };

interface Placed {
  key: string;
  /** Space above the item's content, so the virtualizer can use exact sizes. */
  top: number;
  size: number;
}

export type Item =
  | (Placed & { kind: "pinned"; open: boolean; count: number })
  | (Placed & { kind: "section"; section: SidebarSection; count: number })
  | (Placed & { kind: "shelf"; shelf: Shelf; open: boolean; collapsible: boolean; count: number })
  | (Placed & { kind: "threadGroup"; shelf: Shelf; group: ThreadGroup; count: number; open: boolean; hasVisibleMembers: boolean; active: boolean; collapsedIndicator: Indicator | null })
  /** Fills spare height so the lower Activity shelves sit at the bottom; List sizes it. */
  | (Placed & { kind: "spacer" })
  | (Placed & { kind: "more" })
  | (Placed & { kind: "cloud"; entry: CloudActivityEntry; groupId?: string; groupColor?: string | null; lastInGroup?: boolean; groupActive?: boolean })
  | (Placed & { kind: "group"; groupKey: string; label: string; project: boolean; spaceId: string | null; cloud?: { projectId: string; repository: string }; open: boolean; count: number })
  | (Placed & { kind: "row"; chatId: string; indicator: Indicator; nested: boolean; twoLine: boolean; zone: Zone; showQuiet?: boolean; shelf?: Shelf; groupId?: string; groupColor?: string | null; lastInGroup?: boolean; groupActive?: boolean })
  | (Placed & { kind: "note"; text: string; zone: Zone | null })
  | (Placed & { kind: "cloudThread"; workspaceId: string; title: string; indicator: Indicator; label: string | null; at: number; nested: boolean; pending: boolean });

export type RowItem = Extract<Item, { kind: "row" }>;

const HEADER = 28;
const ROW_ONE = 28;
const ROW_TWO = 50;
const BODY_INSET = 4;
const LIST_GAP = 2;
const SECTION_GAP = 12;
const PROJECT_GAP = 2;
const THREADS_GAP = 10;

export interface Layout {
  items: Item[];
  working: number;
  mode: "list" | "search" | "activity";
  total: number;
}

export interface LayoutInput {
  at: number;
  query: string;
  dragging: boolean;
}

/**
 * Search and its `is:` recovery filters see every thread, including quiet threads that
 * sidebar routes omit (Intern captains and workers too): one row per thread root, side chats and
 * voice orchestrators aside.
 */
export function searchCandidates(chats: Record<string, Chat> = state.chats): Chat[] {
  const roots = new Map<string, Chat>();
  for (const chat of Object.values(chats)) {
    if (chat.parentChatId || listedUnder(chat.id) || chat.id.startsWith("voice-orchestrator-")) continue;
    const root = chats[threadRoot(chat.id, chats) ?? chat.id];
    if (root && !root.parentChatId && !roots.has(root.id)) roots.set(root.id, root);
  }
  return [...roots.values()];
}

/** A run group is one row: a candidate working or waiting for an answer lights it. */
function rollUpCandidates(chats: Chat[], status: Map<string, Indicator>, at: number) {
  for (const chat of chats) {
    const lead = isArchived(chat) ? undefined : listedUnder(chat.id);
    const own = lead ? indicatorFor(chat, at) : "idle";
    if (lead && (own === "working" || own === "awaitingInput")) status.set(lead, louder(status.get(lead), own));
  }
}

export function layout(input: LayoutInput): Layout {
  const at = input.at;
  const org = organization();
  const filter = option("spaceFilter");
  const ownership = attentionView();
  const all = Object.values(state.chats).filter(chat => {
    const root = threadRoot(chat.id, state.chats) ?? chat.id;
    return (state.internsReady || !coordinatorShaped(root)) && !isInternChat(chat.id) && !captainTarget(ownership, root) && !isInternWorker(ownership, root);
  });
  const topLevel = all.filter((chat) => !chat.parentChatId && !listedUnder(chat.id));

  // A row stands for its whole thread: a sibling conversation working lights the row too.
  const live = topLevel.filter((chat) => !isArchived(chat) && (!chat.spaceId || !!state.spaces[chat.spaceId]));
  const status = new Map<string, Indicator>();
  for (const chat of live) {
    const root = chat.threadId ?? chat.id;
    status.set(root, louder(status.get(root), indicatorFor(chat, at)));
  }
  rollUpCandidates(all, status, at);
  // Snoozed and settled threads leave every sidebar route; pins and sections keep their placement.
  const roots = live.filter((chat) => !chat.threadId && chatSidebarRow(chat.id, at));
  let working = 0;
  for (const chat of roots) if (status.get(chat.id) === "working") working++;

  const items: Item[] = [];
  const row = (chat: Chat, top: number, twoLine: boolean, nested: boolean, zone: Zone) =>
    items.push({
      kind: "row",
      key: `c:${chat.id}`,
      top,
      size: top + (twoLine ? ROW_TWO : ROW_ONE),
      chatId: chat.id,
      indicator: status.get(chat.id) ?? indicatorFor(chat, at),
      nested,
      twoLine,
      zone,
    });

  const query = input.query.trim();
  if (query) {
    // Search covers quiet threads too; `is:settled`, `is:snoozed`, `is:quiet`, `is:active` and
    // `is:archived` narrow it.
    const { filter: kind, terms } = takeSearchFilter(query.toLowerCase().split(/\s+/).filter(Boolean));
    const scored = searchCandidates()
      .filter((chat) => inProjectFilter(chat, filter))
      .filter((chat) => !kind || matchesFilter(kind, chatAttentionState(chat.id, at), isArchived(chat)))
      .map((chat) => ({ chat, score: terms.length ? scoreChat(chat, terms) : 1 }))
      .filter((entry): entry is { chat: Chat; score: number } => entry.score !== null)
      .sort((a, b) => b.score - a.score || activityAt(b.chat) - activityAt(a.chat))
      .slice(0, 100);
    scored.forEach(({ chat }, index) => row(chat, index ? LIST_GAP : 0, true, false, { kind: "regular" }));
    const clouds = filter ? [] : cloudMatches(terms, kind, at).slice(0, 100);
    clouds.forEach((entry, index) => items.push(cloudItem(entry, index || scored.length ? LIST_GAP : 0, false)));
    if (!scored.length && !clouds.length) items.push({ kind: "note", key: "empty", top: 0, size: 40, text: "No matching threads", zone: null });
    return { items, working, mode: "search", total: scored.length + clouds.length };
  }

  if (sidebarLayout() === "activity") return { ...activityLayout(input), working };

  const shown = roots.filter((chat) => inProjectFilter(chat, filter)).sort(compare(option("sort")));
  const compact = option("compact") && org !== "threads";
  const showLabel = option("showLocation") || org === "threads";
  const twoLine = (nested: boolean) => !(compact || nested || !showLabel);

  const byId = new Map(shown.map((chat) => [chat.id, chat]));
  const pins = [...new Set(pinnedIds())].filter((id) => byId.has(id));
  const pinned = new Set(pins);
  const custom = sections();
  const inSection = new Set<string>();
  for (const section of custom) for (const id of section.sessionIds) if (byId.has(id) && !pinned.has(id)) inSection.add(id);
  const regular = shown.filter((chat) => !pinned.has(chat.id) && !inSection.has(chat.id));

  if (pins.length || input.dragging) {
    const open = option("pinnedOpen");
    items.push({ kind: "pinned", key: "pinned", top: 0, size: HEADER, open, count: pins.length });
    if (open) pins.forEach((id, index) => row(byId.get(id)!, index ? LIST_GAP : BODY_INSET, twoLine(false), false, { kind: "pinned" }));
    // An empty Pinned shows only while a chat is dragged, so it needs a visible place to drop, as an empty section has.
    if (open && !pins.length) items.push({ kind: "note", key: "pinned:empty", top: BODY_INSET, size: BODY_INSET + (twoLine(false) ? ROW_TWO : ROW_ONE), text: "Drop sessions here", zone: { kind: "pinned" } });
  }

  for (const section of custom) {
    const members = section.sessionIds.filter((id) => byId.has(id) && !pinned.has(id));
    // Emptied only by snoozed/settled members: hide the heading, keep membership and order.
    if (!members.length && !input.dragging && section.sessionIds.some((id) => state.chats[id] && !chatSidebarRow(id, at))) continue;
    items.push({ kind: "section", key: `s:${section.id}`, top: SECTION_GAP, size: SECTION_GAP + HEADER, section, count: members.length });
    if (section.collapsed) continue;
    const zone: Zone = { kind: "section", id: section.id };
    if (!members.length) items.push({ kind: "note", key: `s:${section.id}:empty`, top: BODY_INSET, size: BODY_INSET + (twoLine(false) ? ROW_TWO : ROW_ONE), text: "Drop sessions here", zone });
    members.forEach((id, index) => row(byId.get(id)!, index ? LIST_GAP : BODY_INSET, twoLine(false), false, zone));
  }

  const regularZone: Zone = { kind: "regular" };
  if (org === "threads") {
    const lead = items.length ? THREADS_GAP : 0;
    regular.forEach((chat, index) => row(chat, index ? LIST_GAP : lead, twoLine(false), false, regularZone));
    if (!regular.length && input.dragging && items.length)
      items.push({ kind: "note", key: "unpin", top: lead, size: lead + 48, text: "Drop here to unpin", zone: regularZone });
  } else {
    const groups: { key: string; label: string; chats: Chat[] }[] = [];
    for (const chat of regular) {
      const group =
        org === "projects"
          ? projectGroup(chat)
          : { key: `device:${chat.deviceId}`, name: deviceName(chat.deviceId) ?? "Unknown device" };
      const existing = groups.find((g) => g.key === group.key);
      if (existing) existing.chats.push(chat);
      else groups.push({ key: group.key, label: group.name, chats: [chat] });
    }
    if (org === "projects" && filter && state.spaces[filter]) {
      // The filtered project keeps its heading, so the filter reads as active.
      const space = state.spaces[filter]!;
      const key = projectKey(space);
      if (!groups.some((g) => g.key === key)) groups.push({ key, label: spaceName(representative(space)), chats: [] });
    }
    if (org === "devices" && state.localDeviceId) {
      const local = groups.findIndex((g) => g.key === `device:${state.localDeviceId}`);
      if (local > 0) groups.unshift(...groups.splice(local, 1));
    }
    const project = org === "projects";
    for (const group of groups) {
      const open = !isCollapsed(group.key);
      const gap = project ? PROJECT_GAP : SECTION_GAP;
      const first = group.chats[0];
      const spaceId = project
        ? (first?.spaceId && state.spaces[first.spaceId] ? first.spaceId : projectMembers(group.key)[0]?.id ?? null)
        : null;
      items.push({ kind: "group", key: `g:${group.key}`, top: gap, size: gap + HEADER, groupKey: group.key, label: group.label, project, spaceId, open, count: group.chats.length });
      if (!open) continue;
      if (!group.chats.length)
        items.push({ kind: "note", key: `g:${group.key}:empty`, top: BODY_INSET, size: BODY_INSET + 28, text: "No threads in this project", zone: regularZone });
      group.chats.forEach((chat, index) => row(chat, index ? LIST_GAP : BODY_INSET, twoLine(project), project, regularZone));
    }
  }

  appendCloud(items, org, at);

  if (!items.length) {
    const text = !state.workspaceSynced ? "Loading threads…"
      : filter ? "No threads in this project"
      : Object.keys(state.chats).length ? "No active threads" : "No sessions yet";
    items.push({ kind: "note", key: "empty", top: 0, size: 40, text, zone: null });
  }
  return { items, working, mode: "list", total: shown.length };
}

// ---- Cloud chats (crates/ui shell/cloud_sidebar.rs) ----

/** A cloud chat's row: the account's workspace, never a synthetic local chat. */
function cloudRow(state: string): { indicator: Indicator; label: string | null } {
  if (["starting", "provisioning", "creating"].includes(state)) return { indicator: "working", label: "Starting" };
  if (state === "pausing") return { indicator: "working", label: "Pausing" };
  if (state === "failed" || state === "blocked") return { indicator: "errored", label: state === "failed" ? "Failed" : "Blocked" };
  if (state === "paused") return { indicator: "idle", label: "Paused" };
  return { indicator: "idle", label: null };
}

interface CloudEntry { id: string; projectId: string | undefined; title: string; indicator: Indicator; label: string | null; pending: boolean; row: Workspace | null }

const excerpt = (text: string) => {
  const line = text.split("\n")[0]?.trim() ?? "";
  return line.length > 80 ? `${line.slice(0, 79).trimEnd()}…` : line;
};

/** The account's cloud chats, then new chats from this tab still being created, as desktop shows a pending
 *  launch until the account's list has it. `all` keeps quiet and archived chats, for search. */
function cloudEntries(at: number, all = false): CloudEntry[] {
  if (!cloudAvailable()) return [];
  const rows = cloud.workspaces.rows.filter(row => row.state !== "deleted" && (all || (!cloudArchived(row) && !cloudDeleting(row) && !cloudQuiet(row.workspaceId, at))));
  const entries: CloudEntry[] = rows.map(row => ({ id: row.workspaceId, projectId: row.projectId, title: workspaceLabel(row), pending: false, row, ...cloudRow(row.state) }));
  for (const launch of cloud.launches) {
    if (launch.workspaceId && cloud.workspaces.rows.some(row => row.workspaceId === launch.workspaceId)) continue;
    const failed = launch.state === "failed" || launch.state === "uncertain";
    entries.push({ id: launch.workspaceId ?? `launch:${launch.key}`, projectId: launch.projectId, title: excerpt(launch.text), indicator: failed ? "errored" : "working", label: failed ? "Didn't start" : "Starting", pending: !launch.workspaceId, row: null });
  }
  return entries;
}

const cloudItem = (entry: CloudEntry, top: number, nested: boolean): Item =>
  ({ kind: "cloudThread", key: `w:${entry.id}`, top, size: top + ROW_ONE, workspaceId: entry.id, title: entry.title, indicator: entry.indicator, label: entry.label, at: entry.row?.updatedAt ?? entry.row?.createdAt ?? 0, nested, pending: entry.pending });

const cloudProject = (projectId: string | undefined) =>
  cloud.context.projects.find(p => p.projectId === projectId) ?? cloud.repos.projects.find(p => p.projectId === projectId);
const cloudProjectName = (projectId: string | undefined) => {
  const known = cloudProject(projectId);
  return known?.displayName ?? (known as { name?: string } | undefined)?.name ?? "Cloud";
};

/** Cloud chats share the project headings local checkouts use: one heading per repository in Projects, a Cloud
 *  heading in Devices, flat in Threads. A local project filter hides them, as it hides other projects. */
function appendCloud(items: Item[], org: string, at: number) {
  if (option("spaceFilter")) return;
  const entries = cloudEntries(at);
  if (!entries.length) return;
  if (org === "threads") {
    entries.forEach((entry, index) => items.push(cloudItem(entry, index ? LIST_GAP : items.length ? THREADS_GAP : 0, false)));
    return;
  }
  const groups: { key: string; label: string; entries: CloudEntry[] }[] = [];
  for (const entry of entries) {
    const key = org === "projects" ? `cloud:${entry.projectId ?? "unknown"}` : "cloud";
    const existing = groups.find(group => group.key === key);
    if (existing) existing.entries.push(entry);
    else groups.push({ key, label: org === "projects" ? cloudProjectName(entry.projectId) : "Cloud", entries: [entry] });
  }
  const project = org === "projects";
  for (const group of groups) {
    const open = !isCollapsed(group.key);
    const gap = project ? PROJECT_GAP : SECTION_GAP;
    const known = project ? cloudProject(group.entries[0]?.projectId) : undefined;
    items.push({ kind: "group", key: `g:${group.key}`, top: gap, size: gap + HEADER, groupKey: group.key, label: group.label, project, spaceId: null,
      cloud: known && { projectId: known.projectId, repository: String(known.repositoryIdentity ?? "") }, open, count: group.entries.length });
    if (open) group.entries.forEach((entry, index) => items.push(cloudItem(entry, index ? LIST_GAP : BODY_INSET, project)));
  }
}

/** Search matches cloud chat titles and repositories too; `is:` filters read their attention state. */
function cloudMatches(terms: string[], kind: ReturnType<typeof takeSearchFilter>["filter"], at: number): CloudEntry[] {
  return cloudEntries(at, true).filter(entry => {
    const haystack = `${entry.title} ${cloudProjectName(entry.projectId)}`.toLowerCase();
    if (!terms.every(term => haystack.includes(term))) return false;
    return !kind || matchesFilter(kind, cloudAttention(entry.id, at), !!entry.row && (cloudArchived(entry.row) || cloudDeleting(entry.row)));
  });
}

// ---- Activity layout (crates/ui shell/activity.rs, crates/protocol activity.rs) ----

/**
 * The optional unified list: Pinned and Active as two-line cards, then the collapsible Working,
 * Snoozed and Settled shelves (only parked rows are compact). Child work counts toward its
 * regular thread root. Interns keep their own section. The open thread stays reachable when
 * its shelf is collapsed.
 */
export function activityBuckets(at: number, filter: string | null = option("spaceFilter"), showWorking = option("showWorking")) {
  const candidates = state.workspaceSynced ? activityCandidates() : [];
  const listed = candidates.filter((chat) => inProjectFilter(chat, filter));
  // Every candidate is tracked, even ones the project filter hides: a thread that finishes while
  // hidden keeps its Working grace and return order.
  const signals = sidebarLayout() === "activity" ? activitySignalsSnapshot() : activitySignals(rowChats(), state.sessions, at, id => deviceOnline(id, at));
  const observed = observeAll(candidates, signals, at, state.workspaceSynced, state.internsReady);
  const pins = [...new Set(pinnedIds())];
  const pinRank = new Map(pins.map((id, index) => [id, index]));
  const groups = threadGroups();
  const groupOf = new Map<string, { groupId: string; order: number }>();
  for (const g of groups) g.sessionIds.forEach((sid, order) => { if (!groupOf.has(sid)) groupOf.set(sid, { groupId: g.id, order }); });
  const status = new Map<string, Indicator>();
  for (const chat of Object.values(state.chats)) {
    if (chat.parentChatId || isArchived(chat) || listedUnder(chat.id)) continue;
    const root = chat.threadId ?? chat.id;
    status.set(root, louder(status.get(root), indicatorFor(chat, at)));
  }
  rollUpCandidates(Object.values(state.chats), status, at);
  const buckets: Record<Shelf, { chat: Chat; rank: number }[]> = { pinned: [], active: [], working: [], snoozed: [], settled: [] };
  for (const chat of listed) {
    const signal = signals.get(chat.id) ?? { running: false, urgent: false };
    if (signal.running && !signal.urgent) status.set(chat.id, "working");
    else if (signal.urgent && status.get(chat.id) !== "errored") status.set(chat.id, "awaitingInput");
    else if (!signal.running && !signal.urgent && status.get(chat.id) === "working") status.set(chat.id, unseen(chat) ? "completed" : "idle");
    const seen = observed.get(chat.id)!;
    const attention = chatAttentionState(chat.id, at);
    const inGroup = groupOf.has(chat.id);
    const shelf = shelfFor(attention, pinRank.has(chat.id), seen.working && showWorking && !inGroup);
    const rank =
      shelf === "pinned" ? -(pinRank.get(chat.id) ?? 0)
        : shelf === "active" ? activeRank(activityAt(chat), seen.returnedAt)
          : shelf === "snoozed" && attention.mode === "snoozed" ? -attention.until
            : activityAt(chat);
    buckets[shelf].push({ chat, rank });
  }
  for (const list of Object.values(buckets)) list.sort((a, b) => b.rank - a.rank || (a.chat.id < b.chat.id ? -1 : 1));

  return { buckets, status, total: listed.length };
}

/** Groups a thread can join: unsettled, non-archived groups, sorted alphabetically. */
export function listedThreadGroups(at: number): ThreadGroup[] {
  return threadGroups()
    .filter((group) =>
      group.sessionIds.length === 0 ||
      group.sessionIds.some((sid) => {
        if (sid.startsWith("cloud:")) return true;
        const chat = state.chats[sid];
        return !!chat && !isArchived(chat) && chatAttentionState(sid, at).mode !== "settled";
      }),
    )
    .sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }));
}

export const [settledLimit, setSettledLimit] = createSignal(10);
onScopeSwitch(() => setSettledLimit(10));
createRoot(() => createEffect(() => option("spaceFilter"), () => { setSettledLimit(10); }));
export function activityLayout(input: LayoutInput): Omit<Layout, "working"> {
  const at = input.at;
  const { buckets, status, total } = activityBuckets(at);
  const groups = threadGroups();
  const groupById = new Map(groups.map((g) => [g.id, g]));
  const groupOf = new Map<string, { groupId: string; order: number }>();
  for (const g of groups) g.sessionIds.forEach((sid, order) => { if (!groupOf.has(sid)) groupOf.set(sid, { groupId: g.id, order }); });

  const items: Item[] = [];
  const selected = uiView.selectedChatId;
  const selectedRoot = selected ? state.chats[selected]?.threadId ?? selected : null;
  const row = (chat: Chat, top: number, twoLine: boolean, zone: Zone, showQuiet = false, group?: ThreadGroup, lastInGroup?: boolean, groupActive?: boolean) =>
    items.push({
      kind: "row", key: `c:${chat.id}`, top, size: top + (twoLine ? ROW_TWO : ROW_ONE), chatId: chat.id,
      indicator: status.get(chat.id) ?? indicatorFor(chat, at), nested: !!group, twoLine, zone, showQuiet,
      shelf: zone.kind === "shelf" ? zone.shelf : "pinned",
      groupId: group?.id,
      groupColor: group?.color ?? null,
      lastInGroup,
      groupActive,
    });
  const filter = option("spaceFilter");
  const space = filter ? state.spaces[filter] : undefined;
  const filterKey = space ? space.repositoryId ? `repo:${space.repositoryId}` : space.remoteRepository ? `remote:${space.remoteRepository}` : `project:${space.id}` : filter?.startsWith("cloud-project:") ? filter : null;
  const clouds = cloudActivityEntries(at).filter(row => !filter || (!!filterKey && row.projectKey === filterKey));

  // Build per-shelf member lists, promoting grouped Active members into Pinned when any member is Pinned.
  type Member = { id: string; rank: number; chat?: Chat; cloud?: CloudActivityEntry; indicator: Indicator };
  const byShelf: Record<Shelf, Member[]> = { pinned: [], active: [], working: [], snoozed: [], settled: [] };
  for (const shelf of ["pinned", "active", "working", "snoozed", "settled"] as Shelf[]) {
    byShelf[shelf] = [
      ...buckets[shelf].map(value => ({ ...value, id: value.chat.id, indicator: status.get(value.chat.id) ?? indicatorFor(value.chat, at) })),
      ...clouds
        .filter(entry => {
          const effectiveShelf = entry.shelf === "working" && groupOf.has(entry.id) ? "active" : entry.shelf;
          return effectiveShelf === shelf;
        })
        .map(entry => ({ id: entry.id, rank: entry.rank, cloud: entry, indicator: entry.status })),
    ].sort((a, b) => b.rank - a.rank || a.id.localeCompare(b.id));
  }
  const pinnedGroups = new Set<string>();
  for (const m of byShelf.pinned) {
    const info = groupOf.get(m.id);
    if (info) pinnedGroups.add(info.groupId);
  }
  if (pinnedGroups.size) {
    const stayActive: Member[] = [];
    for (const m of byShelf.active) {
      const info = groupOf.get(m.id);
      if (info && pinnedGroups.has(info.groupId)) byShelf.pinned.push(m);
      else stayActive.push(m);
    }
    byShelf.active = stayActive;
  }

  for (const shelf of ["pinned", "active", "working", "snoozed", "settled"] as Shelf[]) {
    const members = clusterGroupedMembers(byShelf[shelf], groupOf, shelf === "active");
    if ((!members.length && (shelf === "working" || shelf === "snoozed")) || (shelf === "pinned" && !members.length && !input.dragging)) continue;
    // The lower shelves rest at the bottom when the list is short.
    if (quietShelf(shelf) && !items.some(item => item.kind === "spacer")) items.push({ kind: "spacer", key: "activity-spacer", top: 0, size: 0 });
    const collapsible = quietShelf(shelf);
    const open = !(collapsible && shelfCollapsed(shelf));
    const gap = items.length ? SECTION_GAP : 0;
    if (collapsible || input.dragging) items.push({ kind: "shelf", key: `shelf:${shelf}`, top: gap, size: gap + HEADER, shelf, open, collapsible, count: members.length });
    const baseZone: Zone = shelf === "pinned" ? { kind: "pinned" } : { kind: "shelf", shelf };
    // Pinned, Active and Working are cards; parked Snoozed and Settled rows are compact.
    const twoLine = shelf !== "snoozed" && shelf !== "settled";
    const addRow = (member: Member, top: number, group?: ThreadGroup, lastInGroup?: boolean, groupActive?: boolean) => {
      const zone: Zone = group
        ? (shelf === "pinned" ? { kind: "pinned", groupId: group.id } : { kind: "shelf", shelf, groupId: group.id })
        : baseZone;
      if (member.chat) row(member.chat, top, twoLine, zone, shelf === "snoozed", group, lastInGroup, groupActive);
      else if (member.cloud) items.push({ kind: "cloud", key: member.id, top, size: top + (twoLine ? ROW_TWO : ROW_ONE), entry: member.cloud, groupId: group?.id, groupColor: group?.color ?? null, lastInGroup, groupActive });
    };
    if (!open) {
      // A collapsed shelf still shows the open thread, so it never disappears from view.
      const current = members.find(member => member.id === selectedRoot);
      if (current) addRow(current, BODY_INSET);
      continue;
    }
    if (!members.length) {
      items.push({ kind: "note", key: `shelf:${shelf}:empty`, top: BODY_INSET, size: BODY_INSET + (twoLine ? ROW_TWO : ROW_ONE), text: SHELF_EMPTY[shelf], zone: baseZone });
      continue;
    }
    const visibleMembers = members.filter((member, index) => shelf !== "settled" || index < settledLimit() || member.id === selectedRoot);
    let firstInShelf = true;
    let prevWasGroup = false;
    for (let i = 0; i < visibleMembers.length; ) {
      const info = groupOf.get(visibleMembers[i]!.id);
      const group = info ? groupById.get(info.groupId) : undefined;
      if (group) {
        const start = i;
        while (i < visibleMembers.length && groupOf.get(visibleMembers[i]!.id)?.groupId === group.id) i++;
        const slice = visibleMembers.slice(start, i);
        const groupCollapsed = isThreadGroupCollapsed(shelf, group.id);
        const collapsedIndicator = groupCollapsed ? collapsedGroupIndicator(slice.map((m) => m.indicator)) : null;
        const groupActive = selectedRoot !== null && slice.some((m) => m.id === selectedRoot);
        const shownSlice = slice.filter((member) => !groupCollapsed || member.id === selectedRoot);
        const headTop = firstInShelf ? BODY_INSET : 8;
        firstInShelf = false;
        prevWasGroup = true;
        items.push({
          kind: "threadGroup",
          key: `tg:${shelf}:${group.id}`,
          top: headTop,
          size: headTop + 30,
          shelf,
          group,
          count: slice.length,
          open: !groupCollapsed,
          hasVisibleMembers: shownSlice.length > 0,
          active: groupActive,
          collapsedIndicator,
        });
        shownSlice.forEach((member, idx) => {
          addRow(member, 0, group, idx === shownSlice.length - 1, groupActive);
        });
      } else {
        const top = firstInShelf ? BODY_INSET : prevWasGroup ? 8 : LIST_GAP;
        addRow(visibleMembers[i]!, top);
        firstInShelf = false;
        prevWasGroup = false;
        i++;
      }
    }
    if (shelf === "settled" && members.length > settledLimit()) items.push({ kind: "more", key: "settled:more", top: LIST_GAP, size: LIST_GAP + HEADER });
  }
  return { items, mode: "activity", total: total + clouds.length };
}

export const shelfLabel = (shelf: Shelf) => SHELF_LABEL[shelf];

/** Every project once, named by its representative, for the project filter. */
export function projectList() {
  const seen = new Map<string, Space>();
  for (const space of Object.values(state.spaces)) {
    const key = projectKey(space);
    if (!seen.has(key)) seen.set(key, representative(space));
  }
  const projects = [...seen.entries()]
    .map(([key, space]) => ({ key, spaceId: projectMembers(key)[0]?.id ?? space.id, name: spaceName(space) }));
  if (sidebarLayout() === "activity") for (const row of cloudActivityEntries(Date.now())) {
    if (row.localSpaceId && projects.some(project => project.spaceId === row.localSpaceId)) continue;
    if (!projects.some(project => project.key === row.projectKey)) projects.push({ key: row.projectKey, spaceId: row.projectKey, name: row.project });
  }
  return projects.sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }) || a.key.localeCompare(b.key));
}

/** Remotes that can name a project's GitHub owner, from every checkout. */
export function projectRemotes(space: Space) {
  return projectMembers(projectKey(space)).flatMap((member) => [member.remoteRepository, member.repositoryId]);
}

/** The space whose project a row's avatar shows. */
export const avatarSpace = (chat: Chat) => {
  const space = spaceOf(chat);
  return space ? representative(space) : undefined;
};

export { deviceOnline };

export const projectOffline = (space: Space, at: number) => !projectMembers(projectKey(space)).some((m) => deviceOnline(m.deviceId, at));
