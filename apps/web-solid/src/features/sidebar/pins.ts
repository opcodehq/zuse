// Pins and custom sections. The engine's WatchSidebarPreferences row is the truth; queued
// intents are an overlay projected onto it until the engine acknowledges them, in order.
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { RpcError, type Subscription } from "@/core/rpc";
import { state } from "@/core/store";
import { PreferencesScope } from "./preferences-scope";
import { rememberSidebarUndo, clearSidebarUndo } from "./undo";
import { toast } from "@/ui/primitives";
import type { AttentionEntry, InternBinding } from "@/core/attention-model";
import { preferencesFromWire } from "@/core/intern-legacy";
import { projectThreadGroupChange, type ThreadGroup, type ThreadGroupChange } from "@/core/thread-groups";
import { createEffect, createRoot, createSignal, createStore, reconcile } from "solid-js";

export interface SidebarSection {
  id: string;
  name: string;
  sessionIds: string[];
  collapsed: boolean;
}

export interface PreferencesState {
  /** Personal Snooze/Settle policies; absent targets are active. */
  attention: AttentionEntry[];
  /** Trusted conversation→Intern links, so captain inheritance works with the captain's home offline. */
  internBindings: InternBinding[];
  revision: number;
  synced: boolean;
  initialized: boolean;
  pinnedSessionIds: string[];
  sections: SidebarSection[];
  threadGroups: ThreadGroup[];
}

export type SectionChange =
  | { action: "create"; id: string; name: string }
  | { action: "rename"; id: string; name: string }
  | { action: "collapse"; id: string; collapsed: boolean }
  | { action: "delete"; id: string }
  | { action: "assign"; sessionId: string; sectionId: string | null; after?: string | null; before?: string | null };

export type PinChange =
  | { action: "pin"; sessionId: string; after: string | null; before: string | null }
  | { action: "move"; sessionId: string; after: string | null; before: string | null }
  | { action: "unpin"; sessionId: string }
  | { action: "section"; change: SectionChange }
  | { action: "group"; change: ThreadGroupChange };

const [store, setStore] = createStore<{ confirmed: PreferencesState | null; queue: PinChange[] }>({ confirmed: null, queue: [] });
// The queue is also a plain array: a store write is visible to readers only on the next flush, so `pump`
// reading `store.queue` right after `changePins` wrote it saw an empty queue and sent nothing until the
// next change. `store.queue` stays for display (`pinnedIds`, `sections`).
let queue: PinChange[] = [];
function setQueue(next: PinChange[]) {
  queue = next;
  setStore(draft => { draft["queue"] = next; });
}
// Whether this connection delivered its preferences yet (the alert gate stays silent until then).
const [received, setReceived] = createSignal(false);
let sending = false;
// Confirmed preferences belong to one attachment and account/organization scope (see preferences-scope.ts).
const gate = new PreferencesScope<PreferencesState>();

function normalize(value: unknown): PreferencesState | null {
  if (!value || typeof value !== "object") return null;
  const raw = preferencesFromWire(value) as Partial<PreferencesState>;
  return {
    attention: Array.isArray(raw.attention)
      ? raw.attention.filter((entry): entry is AttentionEntry => !!entry?.target && typeof entry.policy?.changeId === "string")
      : [],
    internBindings: Array.isArray(raw.internBindings)
      ? raw.internBindings.filter((b): b is InternBinding =>
        typeof b?.chatId === "string" && typeof b.homeDeviceId === "string" && typeof b.internId === "string" && (b.role === "captain" || b.role === "worker"))
      : [],
    revision: typeof raw.revision === "number" ? raw.revision : 0,
    synced: !!raw.synced,
    initialized: !!raw.initialized,
    pinnedSessionIds: Array.isArray(raw.pinnedSessionIds) ? raw.pinnedSessionIds.filter((id) => typeof id === "string") : [],
    // Sections serialize their members as `session_ids` (crates/protocol SidebarSection).
    sections: Array.isArray(raw.sections)
      ? (raw.sections as (SidebarSection & { session_ids?: string[] })[]).map((s) => ({
          id: s.id,
          name: s.name,
          sessionIds: s.sessionIds ?? s.session_ids ?? [],
          collapsed: !!s.collapsed,
        }))
      : [],
    threadGroups: Array.isArray(raw.threadGroups)
      ? (raw.threadGroups as (ThreadGroup & { session_ids?: string[] })[]).map((g) => ({
          id: g.id,
          name: g.name,
          icon: g.icon ?? null,
          color: g.color ?? null,
          sessionIds: g.sessionIds ?? g.session_ids ?? [],
        }))
      : [],
  };
}

/**
 * The account/organization scope of this connection: transport target plus signed-in owner, known
 * once this attachment reported its account (which can also change in place).
 */
export function attentionScope(): string | null {
  if (state.accountEpoch !== state.epoch) return null;
  const account = state.account as { user?: { id?: unknown }; orgId?: unknown } | null;
  return JSON.stringify([state.transportGeneration, account?.user?.id ?? null, account?.orgId ?? null]);
}

/** The token replies must carry to be accepted: the current attachment and scope binding. */
export const preferencesToken = () => gate.token;

/**
 * Watch frames and mutation replies share one ordered revision; older frames never win, and frames
 * or replies started under another attachment or scope are ignored entirely.
 */
export function acceptPreferences(value: unknown, token: number) {
  const next = normalize(value);
  if (!next || !gate.accept(next, token)) return;
  setStore(draft => { if (draft.confirmed) reconcile(next)(draft.confirmed); else draft.confirmed = next; });
  setReceived(true);
  for (const listener of listeners) listener(next);
}

const listeners = new Set<(value: PreferencesState) => void>();
/** Every accepted snapshot (watch frame or mutation reply) of the current scope, in order. */
export function onPreferences(listener: (value: PreferencesState) => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}
const scopeListeners = new Set<() => void>();
/** The account/organization changed (in place or across a reconnect). */
export function onScopeSwitch(listener: () => void) {
  scopeListeners.add(listener);
  return () => scopeListeners.delete(listener);
}

function forget() {
  sending = false;
  // Nothing confirmed carries over, and writes wait for the new binding's snapshot so they never
  // build on stale or empty state.
  setQueue([]);
  setStore(draft => { draft.confirmed = null; });
  setReceived(false);
}

let watch: Subscription | null = null;
onConnected(() => {
  gate.detach();
  forget();
  return { cancel() { watch?.cancel(); watch = null; } };
});

// Subscribe only once the scope is known, and again whenever it changes in place: the new
// subscription's first frame is the new scope's state.
if (typeof window !== "undefined") {
  createRoot(() => createEffect(
    () => ({ epoch: state.epoch, scope: attentionScope(), connected: state.connection.kind === "connected" }),
    ({ epoch, scope, connected }) => {
      if (!connected || scope === null) return;
      const binding = gate.bind(epoch, scope);
      if (binding === "same") return;
      forget();
      watch?.cancel();
      const token = gate.token;
      watch = rpc.subscribe(M.WATCH_SIDEBAR_PREFERENCES, {}, (value) => acceptPreferences(value, token));
      if (binding === "switched") for (const listener of scopeListeners) listener();
    },
  ));
}

function insertIndex(ids: string[], after?: string | null, before?: string | null) {
  const b = before ? ids.indexOf(before) : -1;
  if (b >= 0) return b;
  const a = after ? ids.indexOf(after) : -1;
  return a >= 0 ? a + 1 : ids.length;
}

/** Port of SidebarPinChange::project: rebase a pending intent on the latest confirmed list. */
function projectPins(change: PinChange, ids: string[]) {
  if (change.action === "group") return ids;
  if (change.action === "section") {
    if (change.change.action === "assign") {
      const id = change.change.sessionId;
      return ids.filter((v) => v !== id);
    }
    return ids;
  }
  const id = change.sessionId;
  if (change.action === "move" && !ids.includes(id)) return ids;
  const rest = ids.filter((v) => v !== id);
  if (change.action === "unpin") return rest;
  rest.splice(insertIndex(rest, change.after, change.before), 0, id);
  return rest;
}

function projectSections(change: PinChange, sections: SidebarSection[]): SidebarSection[] {
  if (change.action === "pin") return sections.map((s) => ({ ...s, sessionIds: s.sessionIds.filter((id) => id !== change.sessionId) }));
  if (change.action !== "section") return sections;
  const c = change.change;
  switch (c.action) {
    case "create":
      return sections.some((s) => s.id === c.id) ? sections : [...sections, { id: c.id, name: c.name, sessionIds: [], collapsed: false }];
    case "rename":
      return sections.map((s) => (s.id === c.id ? { ...s, name: c.name } : s));
    case "collapse":
      return sections.map((s) => (s.id === c.id ? { ...s, collapsed: c.collapsed } : s));
    case "delete":
      return sections.filter((s) => s.id !== c.id);
    case "assign":
      return sections.map((s) => {
        const ids = s.sessionIds.filter((id) => id !== c.sessionId);
        if (s.id !== c.sectionId) return { ...s, sessionIds: ids };
        ids.splice(insertIndex(ids, c.after, c.before), 0, c.sessionId);
        return { ...s, sessionIds: ids, collapsed: false };
      });
  }
}

/** Pinned chat ids as the user sees them: confirmed state plus queued intents. */
export function pinnedIds(): string[] {
  let ids = store.confirmed?.pinnedSessionIds ?? [];
  for (const change of store.queue) ids = projectPins(change, ids);
  return ids;
}

export function sections(): SidebarSection[] {
  let list = store.confirmed?.sections ?? [];
  for (const change of store.queue) list = projectSections(change, list);
  // Pins win over section membership, matching the registry.
  const pins = new Set(pinnedIds());
  return list.map((s) => ({ ...s, sessionIds: s.sessionIds.filter((id) => !pins.has(id)) }));
}

export function threadGroups(): ThreadGroup[] {
  let list = store.confirmed?.threadGroups ?? [];
  for (const change of store.queue) {
    if (change.action === "group") list = projectThreadGroupChange(change.change, list);
  }
  return list;
}

export function threadGroupFor(sessionId: string): ThreadGroup | undefined {
  return threadGroups().find((g) => g.sessionIds.includes(sessionId));
}

export const preferencesLoaded = () => store.confirmed !== null;

function pump() {
  if (sending) return;
  const next = queue[0];
  if (!next) return;
  sending = true;
  const started = gate.token;
  rpc
    .call<{ sidebarPreferences?: unknown }>(M.MUTATE, { op: "changeSidebarPin", change: next })
    .then(
      (reply) => {
        if (started !== gate.token) return;
        (() => {
          acceptPreferences(reply?.sidebarPreferences, started);
          setQueue(queue.slice(1));
        })();
      },
      (error: unknown) => {
        if (started !== gate.token) return;
        if (error instanceof RpcError && error.outcomeUnknown) {
          // Its order relative to later intents is unknown; drop them rather than guess.
          setQueue([]);
          toast("Couldn't confirm sidebar changes. Queued edits were cancelled.", "danger");
        } else {
          setQueue(queue.slice(1));
          toast(`Couldn't save sidebar changes: ${error instanceof Error ? error.message : String(error)}`, "danger");
        }
      },
    )
    .finally(() => {
      if (started !== gate.token) return;
      sending = false;
      pump();
    });
}

export function changePins(change: PinChange) {
  if (!rpc.connected) {
    toast("Engine not connected. Sidebar was not changed.", "danger");
    return;
  }
  if (!received()) {
    toast("Still loading your sidebar. Try again in a moment.");
    return;
  }
  setQueue([...queue, change]);
  pump();
}

export function setPinned(chatId: string, pinned: boolean, undoable = true) {
  const pins = pinnedIds();
  if (pinned === pins.includes(chatId)) return;
  if (!rpc.connected || !received()) { changePins(pinned ? { action: "pin", sessionId: chatId, after: null, before: pins[0] ?? null } : { action: "unpin", sessionId: chatId }); return; }
  const token = preferencesToken();
  changePins(pinned ? { action: "pin", sessionId: chatId, after: null, before: pins[0] ?? null } : { action: "unpin", sessionId: chatId });
  // eslint-disable-next-line solid/reactivity -- Undo invokes this callback as a later user action.
  if (undoable) rememberSidebarUndo(pinned ? "Thread pinned" : "Thread unpinned", () => {
    if (pinnedIds().includes(chatId) !== pinned) return;
    const index = pins.indexOf(chatId);
    changePins(pinned ? { action: "unpin", sessionId: chatId } : { action: "pin", sessionId: chatId, after: pins[index - 1] ?? null, before: pins[index + 1] ?? null });
  }, () => token === preferencesToken());
}

/** Place `chatId` among the pins: before `before`, else after `after`. */
export function placePin(chatId: string, after: string | null, before: string | null) {
  const pinned = pinnedIds().includes(chatId);
  if (after === chatId || before === chatId) return;
  changePins({ action: pinned ? "move" : "pin", sessionId: chatId, after, before });
}

export function changeSection(change: SectionChange) {
  changePins({ action: "section", change });
}

export function changeThreadGroup(change: ThreadGroupChange) {
  changePins({ action: "group", change });
}


/** Attention entries and bindings from the engine's confirmed preferences. */
export const attentionPreferences = () => store.confirmed;
export const attentionReady = received;

onScopeSwitch(clearSidebarUndo);
