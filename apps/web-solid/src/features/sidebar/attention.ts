// Snooze, Settle and Reopen for the browser (crates/ui/src/shell/attention.rs). Choices show at once,
// the engine accepts them only against the stored version, and Undo is itself conditional on the
// version it wrote. Undecided changes live in a ChangeQueue: a later choice waits for the earlier
// one's base, and a lost reply stays pending until an authoritative snapshot decides it. Expiry is
// derived from the clock: one bounded timer redraws at the nearest deadline and never writes.
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { RpcError } from "@/core/rpc";
import {
  ATTENTION_CAPABILITY, ATTENTION_CONFLICT, ChangeQueue, alertGate, alerts, label, nextDeadline, policyIn, quietSource, sidebarRow,
  snoozeError, stateOf, targetFor, timerDelay, tomorrowMorning,
  type AlertGate, type AttentionChange, type AttentionEntry, type AttentionPolicy, type AttentionRequest, type AttentionTarget,
  type AttentionView, type Next, type Outcome, type WorkerSidebarMode,
} from "@/core/attention-model";
import { createEffect, createRoot, createSignal } from "solid-js";
import { toast } from "@/ui/primitives";
import { acceptPreferences, attentionPreferences, attentionReady, onPreferences, onScopeSwitch, preferencesToken } from "./pins";
import { now, refreshClock } from "./util";

export { tomorrowMorning };

interface Meta { previous: AttentionRequest; undo: boolean }

const queue = new ChangeQueue<Meta>();
// Bumped whenever the queue changes, so readers of the overlay re-run.
const [version, setVersion] = createSignal(0);
const bump = () => setVersion(n => n + 1);
// Bumped on every connection and scope switch: Undo offers, the custom-snooze dialog and worker
// mode replies belong to the attachment and scope they came from.
let epoch = 0;

onConnected(() => {
  epoch++;
  setSnoozeTarget(null);
});

// Snapshots of the current attachment and scope only (pins.ts gates them): a lost change is
// confirmed or re-sent; a same-scope reconnect keeps undecided changes and queued choices.
onPreferences(value => {
  const decided = queue.reconcile(value.attention);
  if (decided.length) bump();
  for (const next of decided) handle(next, null);
});

// An account/organization switch (in place or across a reconnect) voids everything undecided.
onScopeSwitch(() => {
  queue.reset();
  epoch++;
  setSnoozeTarget(null);
  bump();
});

export const workerSidebarMode = (): WorkerSidebarMode => attentionPreferences()?.workerSidebarMode ?? "captainOnly";
/** Capability of the engine this page writes through; older engines can't store attention. */
export const attentionSupported = () =>
  !!state.devices[state.localDeviceId ?? ""]?.capabilities?.includes(ATTENTION_CAPABILITY);

const storedEntries = (): AttentionEntry[] => attentionPreferences()?.attention ?? [];
/** Stored policies with undecided choices applied: what every attention query reads. */
export function attentionEntries(): AttentionEntry[] {
  version();
  const entries = [...storedEntries()];
  for (const pending of queue.overlay()) {
    const index = entries.findIndex(e => policyIn([e], pending.target) !== undefined);
    if (index >= 0) entries[index] = pending; else entries.push(pending);
  }
  return entries;
}
export const policyFor = (target: AttentionTarget): AttentionPolicy | undefined => policyIn(attentionEntries(), target);

export const attentionView = (): AttentionView => ({
  chats: state.chats,
  zappers: state.zappers,
  entries: attentionEntries(),
  bindings: attentionPreferences()?.zapperBindings ?? [],
  workerMode: workerSidebarMode(),
});
export const chatTarget = (id: string) => targetFor(attentionView(), id);
export const chatQuiet = (id: string, at = now()) => quietSource(attentionView(), id, at) !== null;
/** Whether a chat may take a row in sidebar routes (captain-only hides worker threads). */
export const chatSidebarRow = (id: string, at = now()) => sidebarRow(attentionView(), id, at);
export const cloudQuiet = (workspaceId: string, at = now()) => stateOf(policyFor({ kind: "cloudWorkspace", workspaceId }), at).mode !== "active";

/** "Settled" / "Snoozed until …" for the open conversation and search rows. */
export function quietLabel(id: string, at = now()): string | null {
  const view = attentionView();
  const source = quietSource(view, id, at);
  return source ? label(stateOf(policyIn(view.entries, source), at), at) : null;
}
export const quietTarget = (id: string, at = now()) => quietSource(attentionView(), id, at);
/** The effective (own, captain's or parent's) state, for search filters. */
export function chatAttentionState(id: string, at = now()) {
  const view = attentionView();
  const source = quietSource(view, id, at);
  return source ? stateOf(policyIn(view.entries, source), at) : { mode: "active" as const };
}

/**
 * The alert gate for sounds, banners and badges, with the fingerprint baselines reseed on. Silent
 * until this connection's attention state arrived; baselines keep advancing regardless.
 */
export function notificationGate(id: string, at: number): AlertGate {
  const view = attentionView();
  if (attentionSupported() && !attentionReady()) return { allowed: false, generation: "loading", policies: "loading", since: null };
  if (!attentionSupported()) return { allowed: alerts({ ...view, entries: [] }, id, at), generation: "", policies: "", since: null };
  return alertGate(view, id, at);
}

function confirmation(request: AttentionRequest, at: number) {
  return request.mode === "active" ? "Back in your sidebar" : label(stateOf(request, at), at) ?? "Settled";
}

/** Why a write can't start now, or null. */
function blocked(): string | null {
  if (!rpc.connected) return "Not connected. Nothing was changed.";
  if (!attentionSupported()) return "This computer's Zuse can't snooze or settle threads yet. Update it to use them.";
  if (!attentionReady()) return "Still loading your sidebar. Try again in a moment.";
  return null;
}

const newId = () => crypto.randomUUID().replaceAll("-", "");

/** Apply now, confirm with the engine against the stored version (rebased if an earlier change is pending). */
export function changeAttention(target: AttentionTarget, request: AttentionRequest) {
  const reason = blocked();
  if (reason) { toast(reason, "danger"); return; }
  if (request.mode === "snoozed") {
    const error = snoozeError(Date.parse(request.until), Date.now());
    if (error) { toast(error, "danger"); return; }
  }
  const current = policyFor(target);
  const previous: AttentionRequest = !current || stateOf(current, Date.now()).mode === "active"
    ? { mode: "active" }
    : current.mode === "snoozed" ? { mode: "snoozed", until: current.until } : { mode: "settled" };
  const change = queue.begin(target, { ...request, changeId: newId() } as AttentionPolicy, { previous, undo: false }, storedEntries());
  bump();
  if (change) send(change);
}

function send(change: AttentionChange) {
  const id = change.policy.changeId;
  // The attachment and scope this request belongs to.
  const token = preferencesToken();
  rpc.call<{ sidebarPreferences: unknown }>(M.MUTATE, { op: "changeAttention", change }).then(
    reply => finish(id, token, "applied", reply.sidebarPreferences, null),
    (error: unknown) => {
      const message = error instanceof Error ? error.message : String(error);
      if (error instanceof RpcError && error.outcomeUnknown) finish(id, token, "lost", undefined, null);
      else if (message.includes(ATTENTION_CONFLICT)) finish(id, token, "conflict", undefined, null);
      else finish(id, token, "rejected", undefined, message);
    },
  );
}

function finish(changeId: string, token: number, outcome: Outcome, reply: unknown, error: string | null) {
  if (token !== preferencesToken()) {
    // A reply from an older attachment or scope never touches current preferences. After a scope
    // switch the queue no longer tracks it; after a same-scope reconnect its outcome counts as
    // unknown, so the new attachment's snapshot confirms it or sends it again.
    queue.resolve(changeId, "lost");
    return;
  }
  // Resolve before the reply's snapshot is accepted, so the decision is reported here (with
  // its error) rather than by reconciliation. Untracked ids (already decided) are idle.
  const next = queue.resolve(changeId, outcome);
  bump();
  if (reply !== undefined) acceptPreferences(reply, token);
  if (outcome === "lost")
    toast("Couldn't confirm the change yet. The sidebar shows it until the engine answers.");
  handle(next, error);
}

function handle(next: Next<Meta>, error: string | null) {
  if (next.kind === "resend") { send(next.change); return; }
  if (next.kind !== "resolved") return;
  const { change, meta, outcome, dropped, send: queued } = next;
  if (queued) send(queued.change);
  switch (outcome) {
    case "applied":
      if (!meta.undo && !queued) offerUndo(change, meta.previous);
      return;
    case "conflict":
      toast(meta.undo ? "This thread changed on another device, so Undo was skipped."
        : dropped ? "This thread changed on another device, so your latest choices weren't applied."
        : "This thread changed on another device. Showing its latest state.");
      return;
    default:
      if (error) toast(`Couldn't change this thread: ${error}`, "danger");
      else toast("The connection dropped before the change was saved. Showing the thread's current state.");
  }
}

function offerUndo(change: AttentionChange, previous: AttentionRequest) {
  const offered = epoch;
  toast(confirmation(change.policy, Date.now()), "default", {
    label: "Undo",
    run: () => undoAttention(change.target, previous, change.policy.changeId, offered),
  });
}

/** Undo exactly the version written, checked before anything is sent. */
export function undoAttention(target: AttentionTarget, previous: AttentionRequest, written: string, offered: number) {
  if (offered !== epoch) { toast("Reconnected or switched accounts since, so Undo was skipped."); return; }
  const reason = blocked();
  if (reason) { toast(reason, "danger"); return; }
  // A snooze that expired meanwhile restores as Active.
  const request = previous.mode === "snoozed" && Date.parse(previous.until) <= Date.now() ? { mode: "active" as const } : previous;
  const result = queue.beginUndo(target, { ...request, changeId: newId() } as AttentionPolicy, { previous: request, undo: true }, written, storedEntries());
  if (result === "pending") { toast("A newer change to this thread is still being saved, so Undo was skipped."); return; }
  if (result === "superseded") { toast("This thread changed since, so Undo was skipped."); return; }
  bump();
  send(result);
}

export function setChatAttention(id: string, request: AttentionRequest) {
  const target = chatTarget(id);
  if (target) changeAttention(target, request);
}
export const reopenChat = (id: string) => {
  const target = quietTarget(id);
  if (target) changeAttention(target, { mode: "active" });
};

export async function setWorkerSidebarMode(mode: WorkerSidebarMode) {
  const reason = blocked();
  if (reason) { toast(reason, "danger"); return; }
  const token = preferencesToken();
  try {
    const reply = await rpc.call<{ sidebarPreferences: unknown }>(M.MUTATE, { op: "setWorkerSidebarMode", mode });
    acceptPreferences(reply.sidebarPreferences, token);
  } catch (error) {
    if (token === preferencesToken()) toast(`Couldn't change how threads show: ${error instanceof Error ? error.message : String(error)}`, "danger");
  }
}

// Custom "Snooze until…": one dialog, opened from any menu, bound to the connection it opened on.
const [snoozeTarget, setSnoozeTarget] = createSignal<{ target: AttentionTarget; epoch: number } | null>(null);
export const snoozeDialog = snoozeTarget;
export const openSnoozeDialog = (target: AttentionTarget | null) => setSnoozeTarget(target ? { target, epoch } : null);
export const closeSnoozeDialog = () => setSnoozeTarget(null);
export const snoozeChatCustom = (id: string) => openSnoozeDialog(chatTarget(id));
/** Submit the dialog; a dialog from an earlier connection never writes. */
export function submitSnoozeDialog(until: number) {
  const dialog = snoozeTarget();
  setSnoozeTarget(null);
  if (!dialog || dialog.epoch !== epoch) return;
  changeAttention(dialog.target, { mode: "snoozed", until: new Date(until).toISOString() });
}

// One bounded timer for the nearest deadline (long snoozes re-arm). Focus, wake and reconnect
// also refresh (see util.ts).
if (typeof window !== "undefined") {
  createRoot(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    createEffect(
      () => nextDeadline(attentionEntries(), now()),
      (deadline) => {
        clearTimeout(timer);
        if (deadline !== null) timer = setTimeout(refreshClock, timerDelay(deadline, Date.now()) + 50);
      },
    );
  });
}
