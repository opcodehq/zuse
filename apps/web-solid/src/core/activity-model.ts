// The optional Activity sidebar, mirroring crates/protocol/src/activity.rs: Pinned, Active,
// Working, Snoozed and Settled shelves, an automatic Working classification separate from Snooze,
// and a short exit grace for ordinary completions. Pure and store-free, shared by the sidebar
// model and tests.
import type { AttentionState } from "./attention-model";

/** How long an ordinary completion keeps a thread in Working. */
export const EXIT_GRACE_MS = 2_000;

/** Device-local sidebar choice; Standard is the default. */
export type SidebarLayout = "standard" | "activity";

export type Shelf = "pinned" | "active" | "working" | "snoozed" | "settled";
export const SHELVES: Shelf[] = ["pinned", "active", "working", "snoozed", "settled"];
export const SHELF_LABEL: Record<Shelf, string> = { pinned: "Pinned", active: "Active", working: "Working", snoozed: "Snoozed", settled: "Settled" };
export const SHELF_EMPTY: Record<Shelf, string> = {
  pinned: "Nothing pinned",
  active: "Nothing needs you right now",
  working: "Nothing running",
  snoozed: "Nothing snoozed",
  settled: "Nothing settled",
};
/** The lower shelves: collapsible, compact rows. */
export const quietShelf = (shelf: Shelf) => shelf === "working" || shelf === "snoozed" || shelf === "settled";

/** Explicit Snooze/Settle win over a pin; a pin wins over automatic Working. */
export function shelfFor(attention: AttentionState, pinned: boolean, working: boolean): Shelf {
  if (attention.mode === "settled") return "settled";
  if (attention.mode === "snoozed") return "snoozed";
  if (pinned) return "pinned";
  return working ? "working" : "active";
}

/** A drop into Pinned wakes a quiet thread only when it newly pins it; reordering a pin never does. */
export const pinDropReopens = (pins: readonly string[], id: string, quiet: boolean) => quiet && !pins.includes(id);

export interface Signal {
  /** Its own turn, or work it waits on (child threads, subagents, monitors), runs. */
  running: boolean;
  /** It waits on the user (question, approval, plan) or failed. */
  urgent: boolean;
}
export interface Observation { working: boolean; returnedAt: number | null }
interface Track { running: boolean; exitAt: number | null; returnedAt: number | null }

/** Local Working/return state per scope: survives selection, read state and remounts; never synced. */
export class ActivityTracker {
  private tracks = new Map<string, Track>();

  /**
   * The exit grace starts at the first observation of an ordinary stop (however long ago work was
   * last seen) and keeps that deadline; resumed work cancels it, urgency bypasses it.
   */
  observe(id: string, signal: Signal, now: number): Observation {
    let track = this.tracks.get(id);
    if (!track) this.tracks.set(id, (track = { running: false, exitAt: null, returnedAt: null }));
    const inWorking = track.running || track.exitAt !== null;
    if (signal.urgent) {
      if (inWorking) track.returnedAt = now;
      track.running = false;
      track.exitAt = null;
    } else if (signal.running) {
      track.running = true;
      track.exitAt = null;
    } else if (track.running) {
      track.running = false;
      track.exitAt = now + EXIT_GRACE_MS;
    } else if (track.exitAt !== null && now >= track.exitAt) {
      track.returnedAt = track.exitAt;
      track.exitAt = null;
    }
    return { working: track.running || track.exitAt !== null, returnedAt: track.returnedAt };
  }

  /** The earliest pending exit deadline; running entries never schedule anything. */
  nextWake(now: number): number | null {
    let next: number | null = null;
    for (const { exitAt } of this.tracks.values()) if (exitAt !== null && exitAt > now && (next === null || exitAt < next)) next = exitAt;
    return next;
  }

  /**
   * Observe every candidate, including ones a project filter hides, and forget the rest: a thread
   * that finishes while hidden keeps its grace and return order. Missing signals are idle.
   */
  observeAll(ids: string[] | null, signals: ReadonlyMap<string, Signal>, now: number, prune = true): Map<string, Observation> {
    // An unknown catalog is not an authoritative empty candidate set.
    if (ids === null) return new Map();
    const keep = new Set(ids);
    if (prune) this.retain(id => keep.has(id));
    return new Map(ids.map(id => [id, this.observe(id, signals.get(id) ?? { running: false, urgent: false }, now)]));
  }

  retain(keep: (id: string) => boolean) {
    for (const id of [...this.tracks.keys()]) if (!keep(id)) this.tracks.delete(id);
  }

  /** Account or organization changed: nothing carries across. */
  reset() {
    this.tracks.clear();
  }
}

// ---- signals (crates/protocol activity_signal) ----

/** A session row older than this belongs to a dead engine (crates/protocol view.rs SESSION_STALE_MS). */
export const SESSION_STALE_MS = 45_000;
export interface SignalSession {
  deviceId?: string;
  status?: string;
  updatedAt?: string;
  awaitingInput?: string | null;
  runningSubagents?: number;
  backgroundTasks?: { endedAt?: string | null }[];
}
export interface SignalChat { id: string; threadId?: string | null; parentChatId?: string | null; archived?: boolean; lastMessageAt?: string | null; lastSeenAt?: string | null }

const fresh = (row: SignalSession | undefined, now: number) => {
  const updated = row?.updatedAt ? Date.parse(row.updatedAt) : NaN;
  return !!row && Number.isFinite(updated) && now - updated <= SESSION_STALE_MS;
};
function indicator(row: SignalSession | undefined, now: number): "working" | "awaitingInput" | "errored" | null {
  if (row?.status === "errored" || row?.status === "error") return "errored";
  if (row?.status !== "working" && row?.status !== "awaitingInput") return null;
  return fresh(row, now) ? row.status : null;
}
const unseen = (chat: SignalChat) => {
  const message = chat.lastMessageAt ? Date.parse(chat.lastMessageAt) : 0;
  const seen = chat.lastSeenAt ? Date.parse(chat.lastSeenAt) : 0;
  return !!message && (!seen || message > seen);
};
function rootOf(id: string, chats: Record<string, SignalChat | undefined>) {
  const seen = new Set<string>();
  let current = id;
  for (let n = 0; n < 128; n++) {
    if (seen.has(current)) return id;
    seen.add(current);
    const next = chats[current]?.threadId;
    if (!next || next === current) return current;
    current = next;
  }
  return id;
}

/** Live tabs and children contribute running work to regular thread roots. */
export function activitySignal(
  root: string,
  chats: Record<string, SignalChat | undefined>,
  sessions: Record<string, SignalSession | undefined>,
  now: number,
  online: (deviceId: string | undefined) => boolean = () => true,
): Signal {
  return activitySignals(chats, sessions, now, online).get(root) ?? { running: false, urgent: false };
}

/** Index membership once, then scatter each live row to its bounded ancestors. */
export function activitySignals(
  chats: Record<string, SignalChat | undefined>,
  sessions: Record<string, SignalSession | undefined>,
  now: number,
  online: (deviceId: string | undefined) => boolean = () => true,
): Map<string, Signal> {
  const roots = new Map<string, string>();
  for (const id of Object.keys(chats)) roots.set(id, rootOf(id, chats));
  const signals = new Map<string, Signal>();
  const get = (id: string) => {
    let signal = signals.get(id);
    if (!signal) signals.set(id, signal = { running: false, urgent: false });
    return signal;
  };
  for (const chat of Object.values(chats)) {
    if (!chat || chat.archived) continue;
    const own = roots.get(chat.id) ?? chat.id;
    const targets = new Set<string>([own]);
    const visited = new Set<string>();
    let parent = chat.parentChatId;
    for (let hops = 0; parent && hops < 16 && !visited.has(parent); hops++) {
      visited.add(parent);
      const root = roots.get(parent) ?? parent;
      targets.add(root);
      parent = chats[parent]?.parentChatId;
    }
    const row = sessions[chat.id];
    const state = indicator(row, now);
    const running = online(row?.deviceId) && (state === "working" || (fresh(row, now) && ((row?.runningSubagents ?? 0) > 0 || !!row?.backgroundTasks?.some(task => !task.endedAt))));
    for (const target of targets) {
      const signal = get(target);
      signal.running ||= running;
      signal.urgent ||= (state === "awaitingInput" && target === own) || (state === "errored" && target === own && unseen(chat));
    }
  }
  return signals;
}

/** Active order: the later of last activity and last return from Working, newest first. */
export const activeRank = (activityAt: number, returnedAt: number | null) => Math.max(activityAt, returnedAt ?? 0);
