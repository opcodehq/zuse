import { deviceOnline } from "@/core/util";
// The Activity sidebar's live inputs (crates/ui shell/activity.rs): which conversations it lists,
// what each is doing, and the per-scope tracker that keeps Working and return order. The pure
// rules live in core/activity-model.ts.
import type { Chat } from "@/core/protocol";
import { state } from "@/core/store";
import { ActivityTracker, activitySignals, type Observation, type Signal, type SignalChat, type SignalSession } from "@/core/activity-model";
import { selectActivityCandidates } from "./activity-candidates";
import { createMemo, createSignal } from "solid-js";
import { now } from "./util";
import { sidebarLayout } from "./prefs";
import { attentionView } from "./attention";
import { isArchived } from "./overlay";
import { onScopeSwitch } from "./pins";

const tracker = new ActivityTracker();
// Bumped whenever the tracker forgets everything, so cached layouts re-run.
const [epoch, setEpoch] = createSignal(0);
onScopeSwitch(() => {
  tracker.reset();
  setEpoch((n) => n + 1);
});

/** Regular thread roots, including quiet threads; Zappers retain their own section. */
export function activityCandidates(): Chat[] {
  return selectActivityCandidates(Object.values(state.chats), attentionView(), id => !!state.spaces[id], isArchived);
}

/** Shared reactive snapshot for list, row status and footer. */
export const activitySignalsSnapshot = createMemo(() => {
  if (sidebarLayout() !== "activity") return new Map<string, Signal>();
  const at = now();
  return activitySignals(state.chats as Record<string, SignalChat>, state.sessions as Record<string, SignalSession>, state.zappers, at, id => deviceOnline(id, at));
});

/** Record the already-classified signal, without scanning the catalog. */
export function observe(root: Chat, signal: Signal, at: number): Observation {
  epoch();
  return tracker.observe(root.id, signal, at);
}

export function forgetOthers(keep: Set<string>) {
  tracker.retain((id) => keep.has(id));
}

/** The nearest grace end: the one time a finished thread must leave Working without new data. */
export const nextActivityWake = (at: number) => tracker.nextWake(at);
