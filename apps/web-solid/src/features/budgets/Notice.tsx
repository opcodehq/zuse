// The composer's budget notice, in the style of a provider's usage limit.
import { hostedBrowser } from "@/core/auth";
import { navigate, view } from "@/core/view";
import { cloudTarget } from "@/features/composer/cloudCatalog";
import { TrayPill } from "@/features/composer/Tray";
import { Icon } from "@/ui/Icon";
import { Show } from "solid-js";
import { amount, noticeCopy } from "./model";
import { budgets, covers, dismissNotice, hosted, internDay, notice } from "./state";

export function BudgetNotice() {
  const settings = () => navigate({ kind: "settings", section: hosted() ? "workspace" : "general", focus: "budget" });
  const cloud = () => hostedBrowser() || !!cloudTarget();
  const current = () => (covers(view.selectedChatId) && !(budgets.status?.local && cloud()) ? notice() : null);
  const copy = () => noticeCopy(budgets.status!, cloud());
  return (
    <Show when={current()} fallback={
      <Show when={internDay(view.selectedChatId)}>
        {day => <TrayPill tone="warning" icon="dashboard-speed" title={`${day().name} reached its daily limit`} subtitle={`${amount(day().limitMicros)} a day. New messages wait until tomorrow or a higher limit.`} />}
      </Show>
    }>
      {shown => (
        <TrayPill tone="warning" icon="dashboard-speed" title={copy()?.title ?? ""} subtitle={copy()?.subtitle}>
          <Show when={budgets.status!.canEdit}>
            <button type="button" class="cmp-text-action" onClick={settings}>{shown().paused ? "Raise budget" : "Settings"}</button>
          </Show>
          <Show when={!shown().paused}>
            <button type="button" class="cmp-icon-action" aria-label="Dismiss" title="Dismiss" onClick={() => dismissNotice(shown().id)}><Icon name="close" size={14} /></button>
          </Show>
        </TrayPill>
      )}
    </Show>
  );
}
