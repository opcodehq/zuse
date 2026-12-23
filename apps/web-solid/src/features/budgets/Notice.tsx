// The composer's budget notice, in the style of a provider's usage limit.
import { state } from "@/core/store";
import { navigate, view } from "@/core/view";
import { TrayPill } from "@/features/composer/Tray";
import { Icon } from "@/ui/Icon";
import { Show } from "solid-js";
import { amount, noticeCopy, paused } from "./model";
import { budgets, dismissNotice, notice } from "./state";

export function BudgetNotice() {
  const settings = () => navigate({ kind: "settings", section: "workspace" });
  const intern = () => {
    const chat = view.selectedChatId;
    const found = chat ? state.interns.find(row => row.coordinatorChatId === chat || row.workers?.some(worker => worker.chatId === chat)) : undefined;
    const row = found && budgets.status?.interns.find(limit => limit.id === found.id);
    return row && paused(row) ? { name: found.config.name, limit: amount(row.limitMicros!) } : null;
  };
  return (
    <Show when={notice()} fallback={
      <Show when={intern()}>
        {row => <TrayPill tone="warning" icon="dashboard-speed" title={`${row().name} reached its daily limit`} subtitle={`It spent ${row().limit} today. New messages wait until tomorrow, or until you raise the limit on its page.`} />}
      </Show>
    }>
      {current => (
        <TrayPill tone="warning" icon="dashboard-speed" title={noticeCopy(budgets.status!)?.title ?? ""} subtitle={noticeCopy(budgets.status!)?.subtitle}>
          <Show when={budgets.status!.canEdit}>
            <button type="button" class="cmp-text-action" onClick={settings}>{current().paused ? "Raise budget" : "Settings"}</button>
          </Show>
          <Show when={!current().paused}>
            <button type="button" class="cmp-icon-action" aria-label="Dismiss" title="Dismiss" onClick={() => dismissNotice(current().id)}><Icon name="close" size={14} /></button>
          </Show>
        </TrayPill>
      )}
    </Show>
  );
}
