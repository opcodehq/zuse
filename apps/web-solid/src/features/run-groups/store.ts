// The engine's run groups, which one the chat pane compares, and choosing from it.
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import type { Chat } from "@/core/protocol";
import { state } from "@/core/store";
import { errorText } from "@/core/util";
import { openChat, view } from "@/core/view";
import { modelList } from "@/features/composer/catalog";
import { overlayArchived } from "@/features/sidebar/overlay";
import { preferencesToken } from "@/features/sidebar/pins";
import { clearSidebarUndo, rememberSidebarUndo } from "@/features/sidebar/undo";
import { chatProvider } from "@/ui/harness";
import { toast } from "@/ui/primitives";
import { createEffect, createRoot, createSignal, createStore, reconcile } from "solid-js";
import { memberOf, openGroupOf, type RunGroup } from "./model";

interface RunGroups {
  /** The engine answered the watch, so it can start groups. */
  ready: boolean;
  rows: RunGroup[];
  /** The group whose choice is being carried out. */
  choosing: string | null;
}
export const [runGroups, setRunGroups] = createStore<RunGroups>({ ready: false, rows: [], choosing: null });

onConnected(() => {
  setRunGroups(draft => { draft.ready = false; });
  // An engine without run groups refuses the method; the picker then offers one model, as before.
  return rpc.subscribe<RunGroup[]>(M.WATCH_RUN_GROUPS, {}, rows => setRunGroups(draft => { reconcile(rows, "id")(draft.rows); draft.ready = true; }), () => {});
});

/** The candidate opened from the comparison, while it is the selected chat. */
const [opened, setOpened] = createSignal<string | null>(null);
createRoot(() => {
  createEffect(() => view.selectedChatId, id => { setOpened(current => (current === id ? current : null)); });
});

export const groupOf = (chatId: string | null | undefined) => openGroupOf(runGroups.rows, chatId);

/** The group the chat pane shows: its thread row is selected and no candidate was opened from it. */
export function comparedGroup(): RunGroup | undefined {
  const id = view.selectedChatId;
  const group = groupOf(id);
  return group && group.lead === id && opened() !== id ? group : undefined;
}

export function openComparison(group: RunGroup) {
  setOpened(null);
  openChat(group.lead);
}

export function openCandidate(chatId: string) {
  setOpened(chatId);
  openChat(chatId);
}

/** The model a candidate runs, as the picker names it. */
export function candidateName(config: Chat["config"]): string {
  const provider = chatProvider(config);
  const models = provider ? modelList(null, provider) : undefined;
  const label = models?.status === "ready" ? models.value.find(model => model.id === config?.model)?.label : undefined;
  return label ?? config?.model ?? provider ?? "Agent";
}

/** The model a chat ran in a run group, open or chosen from. */
export function candidateModel(chatId: string): string | undefined {
  const member = memberOf(runGroups.rows, chatId);
  return member && candidateName(member.config);
}

/** The chat whose row stands for `chatId` in thread lists while its group is open, when that is another one. */
export function listedUnder(chatId: string): string | undefined {
  const lead = groupOf(chatId)?.lead;
  return lead && lead !== chatId && state.chats[lead] ? lead : undefined;
}

/** A restored candidate shares its title with the one that was kept, so its model leads its row. */
export function restoredModel(chat: Chat): string | undefined {
  const group = runGroups.rows.find(row => row.state !== "open" && row.winner !== chat.id && row.members.some(member => member.chatId === chat.id));
  const same = group?.members.some(member => member.chatId !== chat.id && state.chats[member.chatId]?.title === chat.title);
  return same ? candidateModel(chat.id) : undefined;
}

/** Panels belong to one chat: opening one from the comparison goes to the first candidate's chat. True when it left. */
export function leaveComparison(): boolean {
  const group = comparedGroup();
  if (group) openCandidate(group.lead);
  return !!group;
}

/** Keep one candidate, or none, and archive the rest. Stopping their agents takes a moment, so what is kept opens at once. */
export async function choose(group: RunGroup, winner: string | null) {
  if (runGroups.choosing) return;
  setRunGroups(draft => { draft.choosing = group.id; });
  const others = group.members.map(member => member.chatId).filter(id => id !== winner && state.chats[id] && !state.chats[id]!.archived);
  for (const id of others) overlayArchived(id, true);
  if (winner) openCandidate(winner);
  else if (group.members.some(member => member.chatId === view.selectedChatId)) openChat(null);
  const pending = rpc.call<{ notArchived?: { chatId: string; error: string }[] }>(M.RESOLVE_RUN_GROUP, { groupId: group.id, winner });
  const token = preferencesToken();
  if (others.length) rememberSidebarUndo(others.length === 1 ? "Thread archived" : `${others.length} threads archived`, () => {
    void pending.then(() => reopen(group, others), () => {});
  }, () => token === preferencesToken());
  try {
    const left = (await pending).notArchived ?? [];
    for (const { chatId } of left) overlayArchived(chatId, undefined);
    if (left.length) toast(`Couldn't archive ${left.length === 1 ? "1 thread" : `${left.length} threads`}: ${left[0]!.error}`, "danger");
  } catch (error) {
    clearSidebarUndo();
    for (const id of others) overlayArchived(id, undefined);
    const member = group.members.find(member => member.chatId === winner);
    toast(`Couldn't ${member ? `keep ${candidateName(member.config)}` : "archive these threads"}: ${errorText(error, "the engine didn't answer.")}`, "danger");
  } finally {
    setRunGroups(draft => { draft.choosing = null; });
  }
}

/** Undo a choice: its chats come back and can be compared again. */
async function reopen(group: RunGroup, others: string[]) {
  for (const id of others) overlayArchived(id, false);
  try {
    openComparison(await rpc.call<RunGroup>(M.REOPEN_RUN_GROUP, { groupId: group.id }));
  } catch (error) {
    for (const id of others) overlayArchived(id, undefined);
    toast(`Couldn't undo: ${errorText(error, "the engine didn't answer.")}`, "danger");
  }
}
