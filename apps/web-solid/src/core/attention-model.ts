// Personal attention (Snooze/Settle), mirroring crates/protocol/src/attention.rs (resolver),
// attention/changes.rs (change queue) and notifications.rs (alert baselines). One atomic policy per
// stable target, expiry derived from the clock, and the same resolver for sidebar rows and alerts.
// Pure: no store access, so it is shared by the sidebar, alerts and tests.
import type { Chat } from "./protocol";
import type { Zapper } from "./zapper-types";

export const ATTENTION_CAPABILITY = "thread-attention.v1";
export const ATTENTION_CONFLICT = "attention.conflict";
const MAX_HOPS = 128;
/** Longest single timer: far deadlines re-arm on wake (setTimeout overflows past 2^31-1 ms). */
export const MAX_TIMER_DELAY_MS = 24 * 60 * 60 * 1000;

export type AttentionTarget =
  | { kind: "thread"; threadId: string }
  | { kind: "zapper"; homeDeviceId: string; zapperId: string }
  | { kind: "cloudWorkspace"; workspaceId: string };
export type AttentionRequest = { mode: "active" } | { mode: "settled" } | { mode: "snoozed"; until: string };
/**
 * Snoozes only. `seenUrgent`: per session host, the latest urgent marker the chooser had seen there
 * (`null`: that host's rows, no marker); an unseen marker wakes the snooze. `since`: legacy client-clock
 * choice time, consulted only when `seenUrgent` is absent.
 */
export type AttentionPolicy = AttentionRequest & { changeId: string; since?: string | null; seenUrgent?: Record<string, string | null> | null };

/** Upper bound on `seenUrgent` hosts (crates/protocol MAX_SEEN_URGENT_HOSTS). */
export const MAX_SEEN_URGENT_HOSTS = 256;
const validId = (id: string) => /^[A-Za-z0-9_.:@/-]{1,256}$/.test(id);

/**
 * The urgent markers a snooze chosen now records (crates/protocol seen_urgent): per host the latest
 * `lastUrgentAt` seen there at millisecond precision, `null` for a host without one. Invalid host ids
 * and, over the cap, the hosts with the oldest (or no) marker are left out; a left-out host is unseen.
 */
export function seenUrgent(sessions: Record<string, UrgentSession | undefined>): Record<string, string | null> {
  const seen = new Map<string, number | null>();
  for (const session of Object.values(sessions)) {
    const host = session?.deviceId;
    if (typeof host !== "string" || !validId(host)) continue;
    const at = session?.lastUrgentAt ? Date.parse(session.lastUrgentAt) : NaN;
    const marker = Number.isFinite(at) ? at : null;
    const prev = seen.get(host) ?? null;
    seen.set(host, prev === null ? marker : marker === null ? prev : Math.max(prev, marker));
  }
  let hosts = [...seen];
  if (hosts.length > MAX_SEEN_URGENT_HOSTS)
    hosts = hosts.sort((a, b) => (b[1] ?? -Infinity) - (a[1] ?? -Infinity) || (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0)).slice(0, MAX_SEEN_URGENT_HOSTS);
  return Object.fromEntries(hosts.map(([host, at]) => [host, at === null ? null : new Date(at).toISOString()]));
}

/**
 * The stored policy for a request chosen with `sessions` in view (crates/protocol
 * AttentionRequest::into_policy). Every new choice, including an Undo restoring a snooze, captures the
 * markers anew; the change queue then carries the policy unchanged.
 */
export const toPolicy = (request: AttentionRequest, changeId: string, sessions: Record<string, UrgentSession | undefined>): AttentionPolicy =>
  request.mode === "snoozed" ? { ...request, seenUrgent: seenUrgent(sessions), changeId } : { ...request, changeId };
export interface AttentionEntry { target: AttentionTarget; policy: AttentionPolicy }
export type AttentionState = { mode: "active" } | { mode: "settled" } | { mode: "snoozed"; until: number };
/** Trusted conversation→Zapper link synced by the engines holding the authoritative records. */
export interface ZapperBinding { chatId: string; homeDeviceId: string; zapperId: string; role: "captain" | "worker" }
export interface AttentionChange { target: AttentionTarget; policy: AttentionPolicy; expectedChangeId: string | null }

/** Same identity as the Rust target (field order fixed by kind). */
export const targetKey = (t: AttentionTarget) =>
  t.kind === "thread" ? JSON.stringify([t.kind, t.threadId])
    : t.kind === "zapper" ? JSON.stringify([t.kind, t.homeDeviceId, t.zapperId])
    : JSON.stringify([t.kind, t.workspaceId]);

export function stateOf(policy: AttentionPolicy | AttentionRequest | null | undefined, now: number): AttentionState {
  if (policy?.mode === "settled") return { mode: "settled" };
  if (policy?.mode === "snoozed") {
    const until = Date.parse(policy.until);
    if (until > now) return { mode: "snoozed", until };
  }
  return { mode: "active" };
}
export const isQuiet = (policy: AttentionPolicy | AttentionRequest | null | undefined, now: number) => stateOf(policy, now).mode !== "active";

/** Validation the engine repeats: a real, future deadline. No arbitrary maximum. */
export function snoozeError(until: number, now: number): string | null {
  if (!Number.isFinite(until) || Number.isNaN(new Date(until).getTime())) return "Choose a valid date and time.";
  if (until <= now) return "Choose a time in the future.";
  return null;
}

/** Tomorrow at 9:00 local time. */
export function tomorrowMorning(now: Date = new Date()): string {
  const date = new Date(now);
  date.setDate(date.getDate() + 1);
  date.setHours(9, 0, 0, 0);
  return date.toISOString();
}

/** Earliest snooze deadline still ahead: the one moment clients must recompute. */
export function nextDeadline(entries: AttentionEntry[], now: number): number | null {
  let next: number | null = null;
  for (const { policy } of entries) {
    const state = stateOf(policy, now);
    if (state.mode === "snoozed" && (next === null || state.until < next)) next = state.until;
  }
  return next;
}

/** How long to wait before re-reading the clock for `deadline`: never negative, never past the cap. */
export const timerDelay = (deadline: number, now: number) => Math.min(Math.max(0, deadline - now), MAX_TIMER_DELAY_MS);

/** Follow `threadId` (conversation tabs) to the root. Parents are a different relation. */
export function threadRoot(id: string, chats: Record<string, Chat>): string | null {
  const seen = new Set<string>();
  for (let n = 0; n < MAX_HOPS; n++) {
    if (seen.has(id)) return null;
    seen.add(id);
    const chat = chats[id];
    if (!chat) return null;
    if (!chat.threadId || chat.threadId === id) return id;
    id = chat.threadId;
  }
  return null;
}

const isZapperChatId = (id: string) => id.startsWith("zapper-") || id.startsWith("zot-");
const isZapperThreadId = (id: string) => id.startsWith("zapper-worker-") || id.startsWith("zot-worker-");
/** A coordinator-shaped id: belongs to a captain, never a thread target. */
export const coordinatorShaped = (id: string) => isZapperChatId(id) && !isZapperThreadId(id);
const isOrchestrator = (id: string) => id.startsWith("voice-orchestrator-");

export const captainOf = (root: string, zappers: Zapper[]) =>
  zappers.find(z => z.coordinatorChatId === root || z.previousCoordinatorChats.includes(root));
export const workerZapper = (root: string, zappers: Zapper[]) =>
  zappers.find(z => z.workers.some(w => w.chatId === root) || z.issues.some(i => i.threads.includes(root)));
export const zapperTarget = (z: Zapper): AttentionTarget => ({ kind: "zapper", homeDeviceId: z.config.homeDeviceId, zapperId: z.id });
const bindingTarget = (b: ZapperBinding): AttentionTarget => ({ kind: "zapper", homeDeviceId: b.homeDeviceId, zapperId: b.zapperId });

/** A remote captain conversation's stored policy target: `zapper-<id>-<n>` on its home device. */
export function storedCaptainTarget(root: Chat, entries: AttentionEntry[]): AttentionTarget | null {
  if (isZapperThreadId(root.id)) return null;
  const rest = root.id.startsWith("zapper-") ? root.id.slice(7) : root.id.startsWith("zot-") ? root.id.slice(4) : null;
  if (rest === null) return null;
  for (const { target } of entries) {
    if (target.kind !== "zapper" || target.homeDeviceId !== root.deviceId) continue;
    if (!rest.startsWith(`${target.zapperId}-`)) continue;
    const n = rest.slice(target.zapperId.length + 1);
    if (/^\d+$/.test(n)) return target;
  }
  return null;
}

/** The session fields wake decisions read (crates/protocol Session.last_urgent_at, device_id). */
export interface UrgentSession { lastUrgentAt?: string | null; deviceId?: string }

export interface AttentionView {
  chats: Record<string, Chat>;
  zappers: Zapper[];
  /** Stored policies with pending choices applied. */
  entries: AttentionEntry[];
  bindings: ZapperBinding[];
  /** Session rows by chat id; absent means snoozes end only at their deadline. */
  sessions?: Record<string, UrgentSession | undefined>;
}

export const policyIn = (entries: AttentionEntry[], target: AttentionTarget) => {
  const key = targetKey(target);
  return entries.find(e => targetKey(e.target) === key)?.policy;
};
const quietTarget = (view: AttentionView, t: AttentionTarget, now: number) => {
  const policy = policyIn(view.entries, t);
  return !!policy && policyState(view, t, policy, now).mode !== "active";
};

/** Live catalog, else trusted binding, else the stored captain policy (home offline). */
export function captainTarget(view: AttentionView, root: string): AttentionTarget | null {
  const z = captainOf(root, view.zappers);
  if (z) return zapperTarget(z);
  const b = view.bindings.find(b => b.chatId === root);
  if (b?.role === "captain") return bindingTarget(b);
  const chat = view.chats[root];
  return chat ? storedCaptainTarget(chat, view.entries) : null;
}
export function workerCaptain(view: AttentionView, root: string): AttentionTarget | null {
  const z = workerZapper(root, view.zappers);
  if (z) return zapperTarget(z);
  const b = view.bindings.find(b => b.chatId === root);
  return b?.role === "worker" ? bindingTarget(b) : null;
}

/** The stable target Snooze/Settle/Reopen acts on; `null` for a broken graph or unidentifiable captain. */
export function targetFor(view: AttentionView, id: string): AttentionTarget | null {
  const root = threadRoot(id, view.chats);
  if (!root) return null;
  const captain = captainTarget(view, root);
  if (captain) return captain;
  return coordinatorShaped(root) ? null : { kind: "thread", threadId: root };
}

export function isZapperWorker(view: AttentionView, id: string): boolean {
  const root = threadRoot(id, view.chats) ?? id;
  return !!workerCaptain(view, root) || isZapperThreadId(root);
}

function memberOf(view: AttentionView, id: string, target: AttentionTarget): boolean {
  const root = threadRoot(id, view.chats) ?? id;
  if (target.kind === "thread") return root === target.threadId && !captainTarget(view, root);
  if (target.kind !== "zapper") return false;
  const key = targetKey(target);
  const own = captainTarget(view, root);
  const worker = workerCaptain(view, root);
  return (!!own && targetKey(own) === key) || (!!worker && targetKey(worker) === key);
}

/**
 * When the first question, approval or failure `policy` (a snooze for `target`) had not seen reached
 * one of `target`'s conversations (crates/protocol AttentionView::woken). With `seenUrgent`, each marker
 * is compared only with the chooser's marker for its own host (ms precision), and a host absent from it
 * is unseen; only a legacy snooze without it compares with its client-clock `since`. A session keeps
 * only its latest marker, so a later event on it replaces the earlier wake time returned here.
 */
export function woken(view: AttentionView, target: AttentionTarget, policy: AttentionPolicy): number | null {
  if (policy.mode !== "snoozed") return null;
  const seen = policy.seenUrgent ?? null;
  const since = policy.since ? Date.parse(policy.since) : NaN;
  if (seen === null && !Number.isFinite(since)) return null;
  let first: number | null = null;
  for (const [id, session] of Object.entries(view.sessions ?? {})) {
    const at = session?.lastUrgentAt ? Date.parse(session.lastUrgentAt) : NaN;
    if (!Number.isFinite(at)) continue;
    let unseen: boolean;
    if (seen !== null) {
      const host = session?.deviceId;
      const mark = typeof host === "string" && Object.hasOwn(seen, host) ? seen[host] : undefined;
      unseen = mark === undefined || mark === null || at > Date.parse(mark);
    } else unseen = at > since;
    if (!unseen || !memberOf(view, id, target)) continue;
    if (first === null || at < first) first = at;
  }
  return first;
}

/** A policy's displayed state: the clock's, except a snooze woken by an unseen urgent event is Active. */
export function policyState(view: AttentionView, target: AttentionTarget, policy: AttentionPolicy, now: number): AttentionState {
  const state = stateOf(policy, now);
  if (state.mode === "snoozed" && woken(view, target, policy) !== null) return { mode: "active" };
  return state;
}

/** What Undo restores: the state the user saw, so a snooze an urgent event already woke is Active. */
export function undoRequest(view: AttentionView, target: AttentionTarget, policy: AttentionPolicy | undefined, now: number): AttentionRequest {
  if (!policy || policyState(view, target, policy, now).mode === "active") return { mode: "active" };
  return policy.mode === "snoozed" ? { mode: "snoozed", until: policy.until } : { mode: "settled" };
}

/** Every target whose policy can silence `id`, in resolver order (own, worker captain, parents). */
function consultedTargets(view: AttentionView, id: string): AttentionTarget[] {
  const out: AttentionTarget[] = [];
  const stack = [id];
  const seen = new Set<string>();
  while (stack.length) {
    const current = stack.pop()!;
    if (seen.size >= MAX_HOPS || seen.has(current)) continue;
    seen.add(current);
    const root = threadRoot(current, view.chats) ?? current;
    out.push(captainTarget(view, root) ?? { kind: "thread", threadId: root });
    const captain = workerCaptain(view, root);
    if (captain) out.push(captain);
    for (const chat of [current, root]) {
      const parent = view.chats[chat]?.parentChatId;
      if (parent) stack.push(parent);
    }
  }
  return out;
}

/** The explicit target that silences `id`: its thread or captain, a worker's captain, or a parent. */
export function quietSource(view: AttentionView, id: string, now: number): AttentionTarget | null {
  return consultedTargets(view, id).find(t => quietTarget(view, t, now)) ?? null;
}

export const quiet = (view: AttentionView, id: string, now: number) => quietSource(view, id, now) !== null;

/** Sidebar routes only; search, details and Zapper views ignore this. */
export function sidebarRow(view: AttentionView, id: string, now: number): boolean {
  return !quiet(view, id, now);
}

/** The single human-alert gate. Callers advance their baselines either way. */
export function alerts(view: AttentionView, id: string, now: number): boolean {
  const chat = view.chats[id];
  if (!chat || chat.archived || chat.parentChatId || isOrchestrator(id)) return false;
  const root = threadRoot(id, view.chats);
  if (root && view.chats[root]?.archived) return false;
  return !quiet(view, id, now);
}

/**
 * `policies`: consulted targets' policy identities and membership (no clock).
 * `generation`: the same plus each policy's time-derived quiet state. `since`: when the consulted
 * snoozes stopped silencing the chat (each one's earlier of just-before-its-wake and passed deadline;
 * the latest across them), a boundary only for a pure expiry or wake (unchanged `policies`).
 */
export interface AlertGate { allowed: boolean; generation: string; policies: string; since: number | null }

export function alertGate(view: AttentionView, id: string, now: number): AlertGate {
  const policies: string[] = [];
  const flags: boolean[] = [];
  let since: number | null = null;
  for (const target of consultedTargets(view, id)) {
    const policy = policyIn(view.entries, target);
    policies.push(targetKey(target), policy?.changeId ?? "-");
    if (!policy) continue;
    const state = policyState(view, target, policy, now);
    flags.push(state.mode !== "active");
    if (policy.mode === "snoozed") {
      const until = Date.parse(policy.until);
      // Per snooze, the earlier of just before its wake (the waking event itself may cue) and its passed
      // deadline; an urgent event after the deadline is not a wake.
      const wake = woken(view, target, policy);
      const woke = wake !== null && wake < until ? wake - 1 : null;
      const expired = until <= now ? until : null;
      const bound = woke !== null && expired !== null ? Math.min(woke, expired) : woke ?? expired;
      if (bound !== null && (since === null || bound > since)) since = bound;
    }
  }
  const allowed = alerts(view, id, now);
  const key = policies.join("|");
  return { allowed, policies: key, generation: `${key}#${flags.join(",")}`, since: allowed ? since : null };
}

// ---- notification baselines (crates/protocol/src/notifications.rs) ----

export type Indicator = "working" | "awaitingInput" | "errored" | "none";
export type Cue = "attention" | "request" | "done";
export interface Baseline {
  indicator: Indicator;
  lastCompletedTurn: string | null;
  fresh: boolean;
  automatic: boolean;
  /** When the marker's turn completed (host clock), if the engine says. */
  completedAt: number | null;
  /** When the session last entered a question or failure (host clock), if the engine says. */
  urgentAt: number | null;
  /** Upper bound for when every field of the row was last set. */
  updatedAt: number;
}

export function cueSince(next: Baseline, prev: Baseline, sendPending = false): Cue | null {
  if (next.indicator === "errored" && prev.indicator !== "errored") return "attention";
  if (next.indicator === "awaitingInput" && prev.indicator !== "awaitingInput") return "request";
  if (!next.automatic && !sendPending && next.fresh && next.lastCompletedTurn && next.lastCompletedTurn !== prev.lastCompletedTurn) return "done";
  return null;
}

/** A completion by its turn's time, a question/failure by its urgent-event time; else (older engines) the row time. */
const happenedBefore = (row: Baseline, cue: Cue, barrier: number) =>
  ((cue === "done" ? row.completedAt : row.urgentAt) ?? row.updatedAt) < barrier;

/** Same decision from the same inputs. `since` is left out: a later urgent event moves it under an open gate. */
const sameGate = (a: AlertGate, b: AlertGate) =>
  a.allowed === b.allowed && a.generation === b.generation && a.policies === b.policies;

/**
 * Per-conversation baselines. Always advance; a first sighting, a suppressed observation or a gate
 * change seeds silently and sets a barrier, so a quiet-period event never cues, even when its frame
 * arrives after the Reopen/expiry frame. Later genuine events cue.
 */
export class NotificationBaselines {
  private entries = new Map<string, { row: Baseline; gate: AlertGate; barrier: number }>();

  observe(chatId: string, row: Baseline, gate: AlertGate, now: number, sendPending = false): Cue | null {
    const prev = this.entries.get(chatId);
    // The cutoff never moves backwards.
    this.entries.set(chatId, { row, gate, barrier: Math.max(now, prev?.barrier ?? now) });
    if (!prev || !gate.allowed) return null;
    let barrier: number;
    if (sameGate(prev.gate, gate)) barrier = prev.barrier;
    // A pure expiry nobody observed at the moment: same policies, quiet at the last observation.
    else if (gate.since !== null && !prev.gate.allowed && prev.gate.policies === gate.policies && gate.since >= prev.barrier && gate.since <= now)
      barrier = gate.since;
    else return null;
    this.entries.get(chatId)!.barrier = barrier;
    const cue = cueSince(row, prev.row, sendPending);
    return cue && !happenedBefore(row, cue, barrier) ? cue : null;
  }

  retain(keep: (chatId: string) => boolean) {
    for (const id of [...this.entries.keys()]) if (!keep(id)) this.entries.delete(id);
  }

  clear() { this.entries.clear(); }
}

// ---- change queue (crates/protocol/src/attention/changes.rs) ----

export type Outcome = "applied" | "conflict" | "rejected" | "lost";
export type Next<M> =
  | { kind: "idle" }
  /** A lost change a snapshot couldn't decide: send it again, unchanged (conditional, idempotent). */
  | { kind: "resend"; change: AttentionChange }
  | { kind: "resolved"; change: AttentionChange; meta: M; outcome: Outcome; dropped: boolean; send: { change: AttentionChange; meta: M } | null };
interface Slot<M> { target: AttentionTarget; change: AttentionChange; meta: M; lostAt: number | null; queued: { policy: AttentionPolicy; meta: M } | null }
export type UndoRefused = "pending" | "superseded";

/**
 * One change per target on the wire; a later choice waits as the single queued intent and is sent
 * against the version the earlier one leaves. Lost replies stay pending (still shown) until an
 * authoritative snapshot decides them. Nothing is retried blindly.
 */
export class ChangeQueue<M> {
  private slots: Slot<M>[] = [];
  private snapshots = 0;

  overlay(): AttentionEntry[] {
    return this.slots.map(s => ({ target: s.target, policy: s.queued?.policy ?? s.change.policy }));
  }
  pending(target: AttentionTarget) { return this.slots.some(s => targetKey(s.target) === targetKey(target)); }
  get empty() { return this.slots.length === 0; }

  begin(target: AttentionTarget, policy: AttentionPolicy, meta: M, stored: AttentionEntry[]): AttentionChange | null {
    const slot = this.slots.find(s => targetKey(s.target) === targetKey(target));
    if (slot) { slot.queued = { policy, meta }; return null; }
    const change: AttentionChange = { target, policy, expectedChangeId: policyIn(stored, target)?.changeId ?? null };
    this.slots.push({ target, change, meta, lostAt: null, queued: null });
    return change;
  }

  beginUndo(target: AttentionTarget, policy: AttentionPolicy, meta: M, written: string, stored: AttentionEntry[]): AttentionChange | UndoRefused {
    if (this.pending(target)) return "pending";
    if (policyIn(stored, target)?.changeId !== written) return "superseded";
    const change: AttentionChange = { target, policy, expectedChangeId: written };
    this.slots.push({ target, change, meta, lostAt: null, queued: null });
    return change;
  }

  resolve(changeId: string, outcome: Outcome): Next<M> {
    const index = this.slots.findIndex(s => s.change.policy.changeId === changeId);
    if (index < 0) return { kind: "idle" };
    if (outcome === "lost") { this.slots[index]!.lostAt = this.snapshots; return { kind: "idle" }; }
    return this.decide(index, outcome);
  }

  /**
   * A snapshot of stored policies (same scope): its id stored proves applied. Nothing else proves
   * anything (the request may still run; the snapshot may be buffered or older than the change's
   * base), so a lost change is sent again, unchanged, and the engine's conditional, idempotent reply
   * decides it. Snapshot ordering therefore doesn't matter.
   */
  reconcile(stored: AttentionEntry[]): Next<M>[] {
    this.snapshots++;
    const out: Next<M>[] = [];
    for (const slot of [...this.slots]) {
      const index = this.slots.indexOf(slot);
      if (index < 0) continue;
      if (policyIn(stored, slot.target)?.changeId === slot.change.policy.changeId) out.push(this.decide(index, "applied"));
      else if (slot.lostAt !== null && slot.lostAt < this.snapshots) { slot.lostAt = null; out.push({ kind: "resend", change: slot.change }); }
    }
    return out;
  }

  private decide(index: number, outcome: Outcome): Next<M> {
    const [slot] = this.slots.splice(index, 1) as [Slot<M>];
    const base = outcome === "applied" ? slot.change.policy.changeId : outcome === "rejected" ? slot.change.expectedChangeId : undefined;
    let send: { change: AttentionChange; meta: M } | null = null;
    let dropped = false;
    if (slot.queued && base !== undefined) {
      const change: AttentionChange = { target: slot.target, policy: slot.queued.policy, expectedChangeId: base };
      this.slots.splice(index, 0, { target: slot.target, change, meta: slot.queued.meta, lostAt: null, queued: null });
      send = { change, meta: slot.queued.meta };
    } else if (slot.queued) dropped = true;
    return { kind: "resolved", change: slot.change, meta: slot.meta, outcome, dropped, send };
  }

  reset() { this.slots = []; this.snapshots = 0; }
}

// ---- labels and search ----

export function label(state: AttentionState, now: number): string | null {
  if (state.mode === "settled") return "Settled";
  if (state.mode !== "snoozed") return null;
  const until = new Date(state.until);
  const today = new Date(now);
  const tomorrow = new Date(now);
  tomorrow.setDate(tomorrow.getDate() + 1);
  const time = until.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
  if (until.toDateString() === today.toDateString()) return `Snoozed until ${time}`;
  if (until.toDateString() === tomorrow.toDateString()) return `Snoozed until tomorrow ${time}`;
  return `Snoozed until ${until.toLocaleString(undefined, { weekday: "short", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" })}`;
}

/** Concise wake time for a compact parked row; full labels remain available to accessibility. */
export function compactDeadline(until: number, now: number): string {
  const date = new Date(until);
  const clock = date.toLocaleTimeString(undefined, { hour: "numeric", ...(date.getMinutes() ? { minute: "2-digit" as const } : {}) });
  if (date.toDateString() === new Date(now).toDateString()) return clock;
  return `${date.toLocaleDateString(undefined, { month: "short", day: "numeric" })}, ${clock}`;
}

/** Thread-management filters typed into search; the last one wins. */
export type SearchFilter = "settled" | "snoozed" | "quiet" | "active" | "archived";
export function takeSearchFilter(terms: string[]): { filter: SearchFilter | null; terms: string[] } {
  let filter: SearchFilter | null = null;
  const rest = terms.filter(term => {
    const match = /^is:(settled|snoozed|quiet|active|archived)$/.exec(term);
    if (match) filter = match[1] as SearchFilter;
    return !match;
  });
  return { filter, terms: rest };
}
export function matchesFilter(filter: SearchFilter, state: AttentionState, archived: boolean): boolean {
  switch (filter) {
    case "archived": return archived;
    case "active": return !archived && state.mode === "active";
    case "quiet": return state.mode !== "active";
    default: return state.mode === filter;
  }
}
