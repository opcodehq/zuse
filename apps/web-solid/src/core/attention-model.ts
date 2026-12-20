// Personal attention (Snooze/Settle), mirroring crates/protocol/src/attention.rs (resolver) and
// notifications.rs (alert baselines). One atomic policy per stable target, expiry derived from the
// clock, and the same resolver for sidebar rows and alerts.
// Pure: no store access, so it is shared by the sidebar, alerts and tests.
import type { Chat } from "./protocol";
import type { Intern } from "./intern-types";

export const ATTENTION_CAPABILITY = "thread-attention.v1";
export const ATTENTION_CONFLICT = "attention.conflict";
const MAX_HOPS = 128;
/** Longest single timer: far deadlines re-arm on wake (setTimeout overflows past 2^31-1 ms). */
export const MAX_TIMER_DELAY_MS = 24 * 60 * 60 * 1000;

export type AttentionTarget =
  | { kind: "thread"; threadId: string }
  | { kind: "intern"; homeDeviceId: string; internId: string }
  | { kind: "cloudWorkspace"; workspaceId: string };
export type AttentionRequest = { mode: "active" } | { mode: "settled" } | { mode: "snoozed"; until: string };
/**
 * Snoozes only. `since` is the choice time on the choosing client's clock: an urgent event (question,
 * approval or failure) with a newer marker wakes the snooze before its deadline. A snooze without it
 * ends only at its deadline.
 */
export type AttentionPolicy = AttentionRequest & { changeId: string; since?: string | null };

/**
 * The stored policy for a request chosen at `now` (crates/protocol AttentionRequest::into_policy): a
 * snooze records `now` as its choice time, so only urgent events newer than that wake it early.
 */
export const toPolicy = (request: AttentionRequest, changeId: string, now: number): AttentionPolicy =>
  request.mode === "snoozed" ? { ...request, changeId, since: new Date(now).toISOString() } : { ...request, changeId };
export interface AttentionEntry { target: AttentionTarget; policy: AttentionPolicy }
export type AttentionState = { mode: "active" } | { mode: "settled" } | { mode: "snoozed"; until: number };
/** Trusted conversation→Intern link synced by the engines holding the authoritative records. */
export interface InternBinding { chatId: string; homeDeviceId: string; internId: string; role: "captain" | "worker" }
export interface AttentionChange { target: AttentionTarget; policy: AttentionPolicy; expectedChangeId: string | null }

/** Same identity as the Rust target (field order fixed by kind). */
export const targetKey = (t: AttentionTarget) =>
  t.kind === "thread" ? JSON.stringify([t.kind, t.threadId])
    : t.kind === "intern" ? JSON.stringify([t.kind, t.homeDeviceId, t.internId])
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

// `zapper-` and `zot-` ids were minted before the renames and are still in use.
export const isInternChatId = (id: string) => id.startsWith("intern-") || id.startsWith("zapper-") || id.startsWith("zot-");
const isInternThreadId = (id: string) =>
  id.startsWith("intern-worker-") || id.startsWith("zapper-worker-") || id.startsWith("zot-worker-");
/** A coordinator-shaped id: belongs to a captain, never a thread target. */
export const coordinatorShaped = (id: string) => isInternChatId(id) && !isInternThreadId(id);
const isOrchestrator = (id: string) => id.startsWith("voice-orchestrator-");

export const captainOf = (root: string, interns: Intern[]) =>
  interns.find(z => z.coordinatorChatId === root || z.previousCoordinatorChats.includes(root));
export const workerIntern = (root: string, interns: Intern[]) =>
  interns.find(z => z.workers.some(w => w.chatId === root) || z.issues.some(i => i.threads.includes(root)));
export const internTarget = (z: Intern): AttentionTarget => ({ kind: "intern", homeDeviceId: z.config.homeDeviceId, internId: z.id });
const bindingTarget = (b: InternBinding): AttentionTarget => ({ kind: "intern", homeDeviceId: b.homeDeviceId, internId: b.internId });

/** A remote captain conversation's stored policy target: `intern-<id>-<n>` on its home device. */
export function storedCaptainTarget(root: Chat, entries: AttentionEntry[]): AttentionTarget | null {
  if (isInternThreadId(root.id)) return null;
  const rest = root.id.startsWith("intern-") || root.id.startsWith("zapper-") ? root.id.slice(7) : root.id.startsWith("zot-") ? root.id.slice(4) : null;
  if (rest === null) return null;
  for (const { target } of entries) {
    if (target.kind !== "intern" || target.homeDeviceId !== root.deviceId) continue;
    if (!rest.startsWith(`${target.internId}-`)) continue;
    const n = rest.slice(target.internId.length + 1);
    if (/^\d+$/.test(n)) return target;
  }
  return null;
}

/** The session fields wake decisions read (crates/protocol Session.last_urgent_at, device_id). */
export interface UrgentSession { lastUrgentAt?: string | null; deviceId?: string }

export interface AttentionView {
  chats: Record<string, Chat>;
  interns: Intern[];
  /** Stored policies with pending choices applied. */
  entries: AttentionEntry[];
  bindings: InternBinding[];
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
  const z = captainOf(root, view.interns);
  if (z) return internTarget(z);
  const b = view.bindings.find(b => b.chatId === root);
  if (b?.role === "captain") return bindingTarget(b);
  const chat = view.chats[root];
  return chat ? storedCaptainTarget(chat, view.entries) : null;
}
export function workerCaptain(view: AttentionView, root: string): AttentionTarget | null {
  const z = workerIntern(root, view.interns);
  if (z) return internTarget(z);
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

export function isInternWorker(view: AttentionView, id: string): boolean {
  const root = threadRoot(id, view.chats) ?? id;
  return !!workerCaptain(view, root) || isInternThreadId(root);
}

function memberOf(view: AttentionView, id: string, target: AttentionTarget): boolean {
  const root = threadRoot(id, view.chats) ?? id;
  if (target.kind === "thread") return root === target.threadId && !captainTarget(view, root);
  if (target.kind !== "intern") return false;
  const key = targetKey(target);
  const own = captainTarget(view, root);
  const worker = workerCaptain(view, root);
  return (!!own && targetKey(own) === key) || (!!worker && targetKey(worker) === key);
}

/**
 * When the earliest urgent event (question, approval or failure) newer than the snooze's choice time
 * reached one of `target`'s conversations (crates/protocol AttentionView::woken). An event at or before
 * the choice time never counts; a snooze with no choice time only ends at its deadline. A session keeps
 * only its latest marker, so a later event on it replaces the earlier wake time returned here.
 */
export function woken(view: AttentionView, target: AttentionTarget, policy: AttentionPolicy): number | null {
  if (policy.mode !== "snoozed" || !policy.since) return null;
  const since = Date.parse(policy.since);
  if (!Number.isFinite(since)) return null;
  let first: number | null = null;
  for (const [id, session] of Object.entries(view.sessions ?? {})) {
    const at = session?.lastUrgentAt ? Date.parse(session.lastUrgentAt) : NaN;
    if (!Number.isFinite(at) || at <= since || !memberOf(view, id, target)) continue;
    if (first === null || at < first) first = at;
  }
  return first;
}

/** A policy's displayed state: the clock's, except a snooze woken by a newer urgent event is Active. */
export function policyState(view: AttentionView, target: AttentionTarget, policy: AttentionPolicy, now: number): AttentionState {
  const state = stateOf(policy, now);
  if (state.mode === "snoozed" && woken(view, target, policy) !== null) return { mode: "active" };
  return state;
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

/** Sidebar routes only; search, details and Intern views ignore this. */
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
 * `generation`: the same plus each policy's quiet state. `since` is the viewer-clock cutoff at which
 * the conversation last stopped being quiet (a snooze expiring or an urgent event waking it), set only
 * when the gate is open; it seeds the baseline so nothing quiet replays while the waking event can cue.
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
      const anyWake = woken(view, target, policy);
      // Inclusive cutoff at the waking event: a completion at or before it is
      // suppressed; the waking event itself still cues (happenedBefore is strict).
      const woke = anyWake !== null && anyWake < until ? anyWake : null;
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
  host?: string;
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

const newUrgent = (next: Baseline, prev: Baseline) => next.host === prev.host && next.urgentAt !== null && (prev.urgentAt === null || next.urgentAt > prev.urgentAt);

export function cueSince(next: Baseline, prev: Baseline, sendPending = false): Cue | null {
  const urgent = next.urgentAt === null || newUrgent(next, prev);
  if (urgent && next.indicator === "errored" && (prev.indicator !== "errored" || newUrgent(next, prev))) return "attention";
  if (urgent && next.indicator === "awaitingInput" && (prev.indicator !== "awaitingInput" || newUrgent(next, prev))) return "request";
  if (!next.automatic && !sendPending && next.fresh && next.lastCompletedTurn && next.lastCompletedTurn !== prev.lastCompletedTurn) return "done";
  return null;
}

/** Shared real session conversion; visual staleness does not erase the urgent event type. */
export function notificationState(session: Record<string, unknown>, now: number): Baseline {
  const millis = (value: unknown) => {
    const at = typeof value === "number" ? value : Date.parse(String(value ?? ""));
    return Number.isFinite(at) ? at : null;
  };
  const updated = millis(session.updatedAt);
  const age = updated === null ? Infinity : now - updated;
  const status = session.status;
  const indicator: Indicator = status === "errored" ? "errored" : status === "working" || status === "awaitingInput" ? (age > 45_000 ? "none" : status) : "none";
  return {
    indicator,
    host: typeof session.deviceId === "string" ? session.deviceId : undefined,
    automatic: session.lastCompletedTurnAutomatic === true,
    lastCompletedTurn: (session.lastCompletedTurn as string | null | undefined) ?? null,
    fresh: age <= 45_000, completedAt: millis(session.lastCompletedTurnAt),
    urgentAt: millis(session.lastUrgentAt), updatedAt: updated ?? 0,
  };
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
    // Seed the barrier before comparing: advance to `now` (never below a prior
    // one) while allowed, but a quiet observation keeps the existing floor, so a
    // heartbeat seen just after a wake event cannot push the barrier past the
    // wake cutoff and swallow the waking cue on reopen.
    const floor = prev?.barrier;
    this.entries.set(chatId, { row, gate, barrier: floor === undefined ? now : gate.allowed ? Math.max(now, floor) : floor });
    if (!prev || !gate.allowed || row.host !== prev.row.host) return null;
    const same = sameGate(prev.gate, gate);
    const unchanged = prev.gate.policies === gate.policies;
    // Same inputs keep the previous barrier; a reopen (same policies, gate just allowed) seeds at the
    // moment it reopened so the waking event cues but the quiet backlog does not; any other gate
    // change seeds silently at `now`.
    const barrier = same ? prev.barrier
      : !prev.gate.allowed && unchanged && gate.since !== null && gate.since >= prev.barrier && gate.since <= now ? gate.since
      : null;
    if (barrier !== null) this.entries.get(chatId)!.barrier = barrier;
    const cue = cueSince(row, prev.row, sendPending);
    return cue && barrier !== null && !happenedBefore(row, cue, barrier) ? cue : null;
  }

  retain(keep: (chatId: string) => boolean) {
    for (const id of [...this.entries.keys()]) if (!keep(id)) this.entries.delete(id);
  }

  clear() { this.entries.clear(); }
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
