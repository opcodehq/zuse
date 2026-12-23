// Budgets and this month's spend, as the computer enforcing them sees it. The hosted app has no engine of its own, so
// it reads the workspace's budgets from the cloud.
import { hostedBrowser } from "@/core/auth";
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { errorText } from "@/core/util";
import { bound, boundReply, owner, ownerKey } from "@/features/plugins-cloud/account";
import { createEffect, createRoot, createStore } from "solid-js";
import { type BudgetsUpdate, type BudgetStatus, readStatus } from "./model";

const HOSTED_REFRESH = 60_000;
const [budgets, setBudgets] = createStore({ status: null as BudgetStatus | null, busy: false, error: null as string | null, dismissed: [] as string[] });
export { budgets };

const hosted = () => hostedBrowser() && !location.hash.startsWith("#cloud=");
const take = (value: unknown) => {
  const status = readStatus(value);
  if (status) setBudgets(draft => { draft.status = status; });
  return !!status;
};

async function cloud(method: string, params: Record<string, unknown> = {}) {
  const who = owner();
  if (!who?.organizationId) return setBudgets(draft => { draft.status = null; });
  const reply = await rpc.call<unknown>(method, bound(who, params));
  if (ownerKey(owner()) === ownerKey(who) && boundReply(reply, who)) take((reply as { data: unknown }).data);
}
/** Reads the spend of this moment; a failed read keeps the last one. */
export async function refreshBudgets() {
  try {
    if (hosted()) await cloud(M.CLOUD_BUDGETS);
    else take(await rpc.call(M.BUDGETS));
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
    setBudgets(draft => { draft.error = null; if (hosted()) draft.status = null; });
    void refreshBudgets();
  }, { defer: true });
});

export async function saveBudgets(update: BudgetsUpdate): Promise<boolean> {
  if (budgets.busy) return false;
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
export function dismissNotice(id: string) {
  setBudgets(draft => { draft.dismissed = [...draft.dismissed, id]; });
  if (!hosted()) void rpc.call(M.BUDGET_NOTICE_DISMISS, { id }).then(take, () => {});
}
