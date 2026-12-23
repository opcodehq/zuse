// The budgets on the Usage page: each level's month against its limit. Nothing without a budget.
import { state } from "@/core/store";
import { activeLocale, t } from "@/features/settings/i18n";
import { createMemo, For, onSettled, Show } from "solid-js";
import { type BudgetRow, fraction, nearLimit, reached, resetDay, spent, amount, usageRows } from "./model";
import { budgets, refreshBudgets } from "./state";

export function BudgetUsage() {
  onSettled(() => { void refreshBudgets(); });
  const locale = () => (activeLocale() === "en" ? "en-US" : activeLocale());
  const rows = createMemo(() => usageRows(budgets.status, id => state.interns.find(intern => intern.id === id)?.config.name, { locale: locale(), t }));
  const figure = (row: BudgetRow) => {
    const used = spent(row.spentMicros, locale());
    if (typeof row.limitMicros !== "number") return used;
    const args = { spent: used, limit: amount(row.limitMicros, locale()) };
    return row.scope === "intern" ? t("usage-usage_dashboard_budgets_used_today", "{ $spent } of { $limit } today", args) : t("usage-usage_dashboard_budgets_used", "{ $spent } of { $limit }", args);
  };
  return (
    <Show when={rows().length > 0}>
      <section class="us-frame" aria-labelledby="usage-budgets">
        <div class="us-frame-head">
          <h2 id="usage-budgets">{t("usage-usage_dashboard_budgets", "Budgets")}</h2>
          <span class="st-desc">{t("usage-usage_dashboard_budgets_resets", "Resets { $date }", { date: resetDay(budgets.status!, locale()) })}</span>
        </div>
        <div class="us-card us-budgets">
          <For each={rows()} keyed={row => row.key}>
            {row => (
              <div class="us-budget">
                <div class="us-budget-copy">
                  <span class="us-limit-name">{row().name}</span>
                  <span class="us-limit-sub">{row().detail}</span>
                </div>
                <div class="us-budget-spend">
                  <span>{figure(row().row)}</span>
                  <Show when={typeof row().row.limitMicros === "number"}>
                    <div class="us-budget-bar" data-state={reached(row().row) ? "reached" : nearLimit(row().row) ? "near" : undefined} role="meter" aria-label={`${row().name} budget`} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(fraction(row().row) * 100)}>
                      <i style={{ width: `${fraction(row().row) * 100}%` }} />
                    </div>
                  </Show>
                </div>
              </div>
            )}
          </For>
        </div>
        <p class="us-budget-note">{t("usage-usage_dashboard_budgets_estimated", "Estimated at published prices, subscription use included.")}{budgets.status!.partial ? ` ${t("usage-usage_dashboard_budgets_partial", "Models without a known price aren't counted.")}` : ""}</p>
      </section>
    </Show>
  );
}
