import { deviceOnline } from "@/core/util";
// The Activity sidebar's live inputs (crates/ui shell/activity.rs): which conversations it lists,
// what each is doing, and the per-scope tracker that keeps Working and return order. The pure
// rules live in core/activity-model.ts.
import { coordinatorShaped } from "@/core/attention-model";
import { hiddenInternChat } from "@/core/interns";
import type { Chat } from "@/core/protocol";
import { state } from "@/core/store";
import { ActivityTracker, activitySignals, type Observation, type Signal, type SignalChat, type SignalSession } from "@/core/activity-model";
import { listedUnder, runGroups } from "@/features/run-groups/store";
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

/** Regular thread roots, including quiet threads; Interns retain their own section. */
export function activityCandidates(): Chat[] {
  return selectActivityCandidates(Object.values(state.chats), attentionView(), id => !!state.spaces[id], isArchived)
    .filter(chat => !listedUnder(chat.id) && !hiddenInternChat(chat.id) && (state.internsReady || !coordinatorShaped(chat.id)));
}

/** The chats as thread rows count them: a run group's other candidates report to its row. */
export function rowChats(): Record<string, Chat> {
  if (!runGroups.rows.some(group => group.state === "open")) return state.chats;
  return Object.fromEntries(Object.values(state.chats).map(chat => {
    const lead = listedUnder(chat.id);
    return [chat.id, lead ? { ...chat, parentChatId: lead } : chat];
  }));
}

/** Shared reactive snapshot for list, row status and footer. */
export const activitySignalsSnapshot = createMemo(() => {
  if (sidebarLayout() !== "activity") return new Map<string, Signal>();
  const at = now();
  return activitySignals(rowChats() as Record<string, SignalChat>, state.sessions as Record<string, SignalSession>, at, id => deviceOnline(id, at));
});

/** Record every candidate's already-classified signal (filtered or not), forgetting the rest. */
export function observeAll(roots: Chat[], signals: ReadonlyMap<string, Signal>, at: number, ready: boolean, prune = true): Map<string, Observation> {
  epoch();
  return tracker.observeAll(ready ? roots.map((root) => root.id) : null, signals, at, prune);
}

/** The nearest grace end: the one time a finished thread must leave Working without new data. */
export const nextActivityWake = (at: number) => tracker.nextWake(at);
