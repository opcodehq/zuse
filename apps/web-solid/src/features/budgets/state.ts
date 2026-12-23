// Budgets and this month's spend, as the computer enforcing them sees it. The hosted app has no engine of its own, so
// it reads the workspace's budgets from the cloud.
import { hostedBrowser } from "@/core/auth";
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { errorText } from "@/core/util";
import { bound, boundReply, owner, ownerKey } from "@/features/plugins-cloud/account";
import { createEffect, createRoot, createStore } from "solid-js";
import { type BudgetsUpdate, type BudgetStatus, paused, readStatus } from "./model";

const HOSTED_REFRESH = 60_000;
const [budgets, setBudgets] = createStore({ status: null as BudgetStatus | null, busy: false, error: null as string | null, dismissed: [] as string[] });
export { budgets };

export const hosted = () => hostedBrowser() && !location.hash.startsWith("#cloud=");
const take = (value: unknown) => {
  const status = readStatus(value);
  if (status) setBudgets(draft => { draft.status = status; });
  return !!status;
};

// A read that a save overtook would bring back the old budget.
let saves = 0;
async function cloud(method: string, params: Record<string, unknown> = {}) {
  const who = owner(), before = saves;
  if (!who?.organizationId) return setBudgets(draft => { draft.status = null; });
  const reply = await rpc.call<unknown>(method, bound(who, params));
  if (before === saves && ownerKey(owner()) === ownerKey(who) && boundReply(reply, who)) take((reply as { data: unknown }).data);
}
/** Reads the spend of this moment; a failed read keeps the last one. */
export async function refreshBudgets() {
  const before = saves;
  try {
    if (hosted()) return await cloud(M.CLOUD_BUDGETS);
    const status = await rpc.call(M.BUDGETS);
    if (before === saves) take(status);
  } catch { /* An older engine has no budgets, and the watch brings the next change. */ }
}
onConnected(() => {
  if (!hosted()) return rpc.subscribe<unknown>(M.WATCH_BUDGETS, {}, value => void take(value), () => {});
  void refreshBudgets();
  const timer = setInterval(() => { if (!document.hidden) void refreshBudgets(); }, HOSTED_REFRESH);
  return { cancel: () => clearInterval(timer) };
});
createRoot(() => {
  createEffect(() => ownerKey(owner()), () => {
    setBudgets(draft => { draft.error = null; draft.dismissed = hosted() ? readDismissed() : []; if (hosted()) draft.status = null; });
    void refreshBudgets();
  });
});

// The hosted app has no engine to remember a dismissed notice. Its ID names the month, level and amount.
const dismissedKey = () => `zuse.web.budget-notices:${ownerKey(owner())}`;
const readDismissed = (): string[] => { try { const ids: unknown = JSON.parse(localStorage.getItem(dismissedKey()) ?? "[]"); return Array.isArray(ids) ? ids.filter(id => typeof id === "string") : []; } catch { return []; } };

export async function saveBudgets(update: BudgetsUpdate): Promise<boolean> {
  if (budgets.busy) return false;
  saves++;
  setBudgets(draft => { draft.busy = true; draft.error = null; });
  let saved = false;
  try {
    if (hosted()) await cloud(M.CLOUD_BUDGETS_UPDATE, { ...update });
    else take(await rpc.call(M.BUDGETS_UPDATE, { ...update }));
    saved = true;
  } catch (error) {
    setBudgets(draft => { draft.error = errorText(error).replace(/^([a-z_ ]+: )+/, ""); });
    await refreshBudgets();
  }
  setBudgets(draft => { draft.busy = false; });
  return saved;
}

/** The notice to show, once. One that explains a pause stays until work can start again. */
export const notice = () => {
  const current = budgets.status?.notice;
  return current && (current.paused || !budgets.dismissed.includes(current.id)) ? current : null;
};
/** The Intern this chat works for, once its day is used up. */
export function internDay(chatId: string | null) {
  const intern = chatId ? state.interns.find(row => row.coordinatorChatId === chatId || row.workers?.some(worker => worker.chatId === chatId)) : undefined;
  const row = intern && budgets.status?.interns.find(limit => limit.id === intern.id);
  return row && paused(row) ? { name: intern.config.name, limitMicros: row.limitMicros! } : null;
}
/** This computer's own budget says nothing about a chat on another one. */
export const covers = (chatId: string | null) => !budgets.status?.local || !chatId || !state.chats[chatId] || state.chats[chatId]!.deviceId === state.localDeviceId;
/** Whether a budget keeps this chat's next message waiting. */
export const heldByBudget = (chatId: string | null) => (!!notice()?.paused && covers(chatId)) || !!internDay(chatId);
export function dismissNotice(id: string) {
  const dismissed = [...budgets.dismissed, id].slice(-20);
  setBudgets(draft => { draft.dismissed = dismissed; });
  if (!hosted()) return void rpc.call(M.BUDGET_NOTICE_DISMISS, { id }).then(take, () => {});
  try { localStorage.setItem(dismissedKey(), JSON.stringify(dismissed)); } catch { /* Private windows keep it for this visit. */ }
}
