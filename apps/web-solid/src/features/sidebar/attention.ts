// Snooze, Settle and Reopen for the browser (crates/ui/src/shell/attention.rs). Choices show at once,
// the engine accepts them only against the stored version, and a per-target optimistic overlay holds
// each undecided choice until the engine confirms it or an authoritative snapshot reconciles it.
// Expiry is derived from the clock: one bounded timer redraws at the nearest deadline and never writes.
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { RpcError } from "@/core/rpc";
import { targetToWire } from "@/core/intern-legacy";
import {
  ATTENTION_CAPABILITY, ATTENTION_CONFLICT, alertGate, alerts, label, nextDeadline, policyIn, policyState, quietSource, sidebarRow,
  snoozeError, stateOf, targetFor, targetKey, timerDelay, toPolicy, tomorrowMorning,
  type AlertGate, type AttentionChange, type AttentionEntry, type AttentionPolicy, type AttentionRequest, type AttentionTarget,
  type AttentionView,
} from "@/core/attention-model";
import { createEffect, createRoot, createSignal } from "solid-js";
import { toast } from "@/ui/primitives";
import { acceptPreferences, attentionPreferences, attentionReady, onPreferences, onScopeSwitch, preferencesToken } from "./pins";
import { rememberSidebarUndo, clearSidebarUndo } from "./undo";
import { now, refreshClock } from "./util";

export { tomorrowMorning };

/** One optimistic choice per target, shown until the engine confirms it or a snapshot reconciles it. */
interface Overlay { target: AttentionTarget; changeId: string; expected: string | null; policy: AttentionPolicy }
const overlay = new Map<string, Overlay>();
// Bumped whenever the overlay changes, so readers of it re-run.
const [version, setVersion] = createSignal(0);
const bump = () => setVersion(n => n + 1);
// Bumped on every connection and scope switch: the custom-snooze dialog belongs to the attachment
// and scope it opened on.
let epoch = 0;

onConnected(() => {
  epoch++;
  setSnoozeTarget(null);
});

// A snapshot of the current attachment and scope (pins.ts gates them) reconciles the overlay.
onPreferences(value => reconcile(value.attention));

// An account/organization switch (in place or across a reconnect) voids everything undecided.
onScopeSwitch(() => {
  clearSidebarUndo();
  overlay.clear();
  epoch++;
  setSnoozeTarget(null);
  bump();
});

/**
 * Drop every overlay entry whose base changed: the choice was confirmed (its target now stores the new
 * id), rejected by the snapshot, or diverged on another device. An entry survives only while the stored
 * version it was written against is unchanged, so a lost reply keeps showing until a snapshot decides it.
 */
function reconcile(stored: AttentionEntry[]) {
  let changed = false;
  for (const [key, entry] of [...overlay]) {
    if ((policyIn(stored, entry.target)?.changeId ?? null) !== entry.expected) {
      overlay.delete(key);
      changed = true;
    }
  }
  if (changed) bump();
}

/** Capability of the engine this page writes through; older engines can't store attention. */
export const attentionSupported = () =>
  !!state.devices[state.localDeviceId ?? ""]?.capabilities?.includes(ATTENTION_CAPABILITY);

const storedEntries = (): AttentionEntry[] => attentionPreferences()?.attention ?? [];
/** Stored policies with undecided choices overlaid: what every attention query reads. */
export function attentionEntries(): AttentionEntry[] {
  version();
  const entries = [...storedEntries()];
  for (const { target, policy } of overlay.values()) {
    const key = targetKey(target);
    const index = entries.findIndex(e => targetKey(e.target) === key);
    if (index >= 0) entries[index] = { target, policy }; else entries.push({ target, policy });
  }
  return entries;
}
export const policyFor = (target: AttentionTarget): AttentionPolicy | undefined => policyIn(attentionEntries(), target);

const sessionsInView = () => state.sessions as NonNullable<AttentionView["sessions"]>;
export const attentionView = (): AttentionView => ({
  chats: state.chats,
  interns: state.interns,
  entries: attentionEntries(),
  bindings: attentionPreferences()?.internBindings ?? [],
  sessions: sessionsInView(),
});
export const chatTarget = (id: string) => targetFor(attentionView(), id);
export const chatQuiet = (id: string, at = now()) => quietSource(attentionView(), id, at) !== null;
/** Whether a chat may take a row in sidebar routes (explicitly quiet chats don't). */
export const chatSidebarRow = (id: string, at = now()) => sidebarRow(attentionView(), id, at);
export const cloudAttention = (workspaceId: string, at = now()) => stateOf(policyFor({ kind: "cloudWorkspace", workspaceId }), at);
export const cloudQuiet = (workspaceId: string, at = now()) => cloudAttention(workspaceId, at).mode !== "active";

/** "Settled" / "Snoozed until …" for the open conversation and search rows. */
export function quietLabel(id: string, at = now()): string | null {
  const view = attentionView();
  const source = quietSource(view, id, at);
  const policy = source && policyIn(view.entries, source);
  return source && policy ? label(policyState(view, source, policy, at), at) : null;
}
export const quietTarget = (id: string, at = now()) => quietSource(attentionView(), id, at);
/** The effective (own, captain's or parent's) state, for search filters. */
export function chatAttentionState(id: string, at = now()) {
  const view = attentionView();
  const source = quietSource(view, id, at);
  const policy = source && policyIn(view.entries, source);
  return source && policy ? policyState(view, source, policy, at) : { mode: "active" as const };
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
type Outcome = "applied" | "conflict" | "rejected" | "lost";

/** Apply now, confirm with the engine against the stored version. */
export function changeAttention(target: AttentionTarget, request: AttentionRequest, undoable = true, restore?: AttentionPolicy) {
  const reason = blocked();
  if (reason) { toast(reason, "danger"); return; }
  if (request.mode === "snoozed") {
    const error = snoozeError(Date.parse(request.until), Date.now());
    if (error) { toast(error, "danger"); return; }
  }
  const current = policyFor(target);
  // Preference updates mutate the stored object. Copy it so Undo can restore its old value.
  const previous = current ? { ...current } : undefined;
  const token = preferencesToken();
  const expected = policyIn(storedEntries(), target)?.changeId ?? null;
  const policy = restore ? { ...restore, changeId: newId() } : toPolicy(request, newId(), Date.now());
  overlay.set(targetKey(target), { target, changeId: policy.changeId, expected, policy });
  bump();
  const pending = send({ target, policy, expectedChangeId: expected }, request);
  if (undoable) rememberSidebarUndo(confirmation(request, Date.now()), () => {
    void pending.then(async () => {
      // Wait for the preference store to apply the reply before checking the current policy.
      await new Promise(resolve => setTimeout(resolve, 0));
      if (token !== preferencesToken() || policyFor(target)?.changeId !== policy.changeId) return;
      const prior = previous?.mode === "snoozed" && Date.parse(previous.until) <= Date.now() ? { mode: "active" as const } : previous ?? { mode: "active" as const };
      changeAttention(target, prior, false, prior.mode === "snoozed" ? previous : undefined);
    });
  }, () => token === preferencesToken());
}

function send(change: AttentionChange, request: AttentionRequest) {
  const id = change.policy.changeId;
  // The attachment and scope this request belongs to.
  const token = preferencesToken();
  // Intern targets go out under their pre-rename names, which every engine reads.
  const wire = { ...change, target: targetToWire(change.target) };
  return rpc.call<{ sidebarPreferences: unknown }>(M.MUTATE, { op: "changeAttention", change: wire }).then(
    reply => finish(id, change.target, token, "applied", reply.sidebarPreferences, request, null),
    (error: unknown) => {
      const message = error instanceof Error ? error.message : String(error);
      if (error instanceof RpcError && error.outcomeUnknown) finish(id, change.target, token, "lost", undefined, request, null);
      else if (message.includes(ATTENTION_CONFLICT)) finish(id, change.target, token, "conflict", undefined, request, null);
      else finish(id, change.target, token, "rejected", undefined, request, message);
    },
  );
}

function finish(changeId: string, target: AttentionTarget, token: number, outcome: Outcome, reply: unknown, _request: AttentionRequest, error: string | null) {
  // A reply from an older attachment or scope never touches current preferences; a later snapshot
  // on the new attachment confirms or reverts anything still overlaid.
  if (token !== preferencesToken()) return;
  const key = targetKey(target);
  const entry = overlay.get(key);
  // A newer choice replaced this one, or a snapshot already reconciled it: ignore, but still adopt
  // any snapshot the reply carried.
  if (!entry || entry.changeId !== changeId) {
    if (reply !== undefined) acceptPreferences(reply, token);
    return;
  }
  // A lost reply stays overlaid (still shown) until an authoritative snapshot decides it.
  if (outcome === "lost") {
    toast("Couldn't confirm the change yet. The sidebar shows it until the engine answers.");
    return;
  }
  overlay.delete(key);
  bump();
  if (reply !== undefined) acceptPreferences(reply, token);
  switch (outcome) {
    case "applied":
      return;
    case "conflict":
      toast("This thread changed on another device. Showing its latest state.");
      return;
    default:
      toast(`Couldn't change this thread: ${error}`, "danger");
  }
}

export function setChatAttention(id: string, request: AttentionRequest) {
  const target = chatTarget(id);
  if (target) changeAttention(target, request);
}
export const reopenChat = (id: string) => {
  const target = quietTarget(id);
  if (target) changeAttention(target, { mode: "active" });
};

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
