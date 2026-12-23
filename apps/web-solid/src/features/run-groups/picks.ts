// The models a new chat's first message goes to, when it is more than one.
import { state } from "@/core/store";
import { ACCOUNT_OPTION, changeConfig, draftSpace, resolve, selectedChat } from "@/features/composer/catalog";
import { cloudTarget, openCloud } from "@/features/composer/cloudCatalog";
import { createSignal } from "solid-js";
import { type Pick, samePick, togglePick } from "./model";
import { runGroups } from "./store";

const [picks, setPicks] = createSignal<Pick[] | null>(null);

/** A run needs a worktree per model, so a Git project on the connected computer. */
export function canCompare() {
  const space = selectedChat() ? undefined : draftSpace();
  return runGroups.ready && !openCloud && !cloudTarget() && !!space?.gitDetected && space.deviceId === state.localDeviceId;
}

/** The picks while the picker compares models, else null. */
export const comparedPicks = () => (canCompare() ? picks() : null);
/** The picks the next message goes to; one is an ordinary chat. */
export const groupPicks = () => { const list = comparedPicks(); return list && list.length > 1 ? list : null; };

export function setComparing(on: boolean) {
  const r = resolve();
  setPicks(on && r.harness && r.modelId ? [{ harness: r.harness, model: r.modelId, accountId: r.options[ACCOUNT_OPTION] }] : null);
}
export const isPicked = (pick: Pick) => !!comparedPicks()?.some(other => samePick(other, pick));
export const flipPick = (pick: Pick) => { setPicks(list => list && togglePick(list, pick)); };
export const clearPicks = () => { setPicks(null); };

/** The picker closed: one pick left is the chat's model. */
export function settlePicks() {
  const list = picks();
  if (!list || list.length > 1) return;
  setPicks(null);
  const pick = list[0];
  if (pick) void changeConfig({ harness: pick.harness, model: pick.model, accountId: pick.accountId ?? null }).catch(() => {});
}
