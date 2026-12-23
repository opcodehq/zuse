// The month's budget and what happens when it is used up: a group of its own on General for a computer, and one beside
// Member limits on the Workspace page. Only for people who may change budgets; everyone sees their own on Usage.
import { view } from "@/core/view";
import { Action, Group, Note, Row, Segmented } from "@/features/plugins-cloud/ui";
import * as settings from "@/features/settings/widgets";
import "@/features/team/workspace.css";
import { createEffect, createMemo, createStore, onSettled, Show } from "solid-js";
import { asText, type AtLimit, type BudgetStatus, parseAmount, spent, withWorkspace } from "./model";
import { budgets, refreshBudgets, saveBudgets } from "./state";

const TIP = "Counts cloud computers, models and what agents use on members' own computers, estimated at published prices. Resets on the first of each month.";
export const AT_LIMIT: { value: AtLimit; label: string }[] = [{ value: "notify", label: "Notify only" }, { value: "pause", label: "Pause new work" }];
export const INVALID = "Enter an amount in dollars, or leave it blank for no budget.";
const editable = () => (budgets.status?.canEdit ? budgets.status : null);

/** General → Monthly budget, on a computer. */
export function BudgetSettings() {
  onSettled(() => { void refreshBudgets(); });
  return <Show when={editable()}>{status => <ComputerBudget status={status()} />}</Show>;
}
/** Workspace → Workspace budget. */
export function WorkspaceBudget() {
  onSettled(() => { void refreshBudgets(); });
  return <Show when={editable()}>{status => <SharedBudget status={status()} />}</Show>;
}

function budgetForm(status: () => BudgetStatus) {
  const [draft, setDraft] = createStore({ typed: "", atLimit: "notify" as AtLimit, error: null as string | null });
  const saved = () => status().workspace;
  const reset = () => setDraft(d => { d.typed = asText(saved().limitMicros); d.atLimit = saved().atLimit; d.error = null; });
  // Spend moves all the time; only a changed budget starts the form over.
  const version = createMemo(() => `${saved().limitMicros} ${saved().atLimit}`);
  createEffect(version, () => reset());
  const typed = () => parseAmount(draft.typed);
  const dirty = () => typed() !== (saved().limitMicros ?? null) || (typed() !== null && draft.atLimit !== saved().atLimit);
  const save = async () => {
    const limit = typed();
    if (limit === undefined) return setDraft(d => { d.error = INVALID; });
    if (await saveBudgets(withWorkspace(status(), limit, limit === null ? "notify" : draft.atLimit))) reset();
  };
  return {
    draft, reset, save, typed, dirty,
    type: (text: string) => setDraft(d => { d.typed = text; d.error = null; }),
    choose: (value: AtLimit) => setDraft(d => { d.atLimit = value; }),
    enter: () => { if (dirty()) void save(); },
    error: () => draft.error ?? budgets.error,
    used: () => (typeof saved().limitMicros === "number" ? `${spent(saved().spentMicros)} used this month` : "Blank for no budget."),
    atLimit: () => (draft.atLimit === "pause" ? "Running turns finish. No new work until it's raised or the month ends." : "Work continues. You get a notice at 80% and 100%."),
  };
}
const focused = () => view.route.kind === "settings" && view.route.focus === "budget";

function ComputerBudget(props: { status: BudgetStatus }) {
  const form = budgetForm(() => props.status);
  const title = () => (props.status.local ? "Monthly budget" : "Workspace budget");
  return (
    <settings.Group title={title()} description={`Estimated spend ${props.status.local ? "on this computer" : "across the workspace"}. Resets on the first of each month.`}>
      <settings.Card>
        <settings.Row title="Budget" description={form.used()}>
          <AmountField label={title()} value={form.draft.typed} onInput={form.type} onEnter={form.enter} focus={focused()} />
        </settings.Row>
        <Show when={form.typed() !== null}>
          <settings.Row title="When it's used up" description={form.atLimit()}>
            <settings.Segmented label="When it's used up" options={AT_LIMIT} value={form.draft.atLimit} onChange={form.choose} />
          </settings.Row>
        </Show>
      </settings.Card>
      <Show when={form.error()}>{error => <settings.ErrorStrip>{error()}</settings.ErrorStrip>}</Show>
      <Show when={form.dirty()}>
        <div class="ws-save ws-save-group"><settings.ActionButton tone="quiet" disabled={budgets.busy} onClick={form.reset}>Reset</settings.ActionButton><settings.ActionButton tone="solid" disabled={budgets.busy} onClick={() => void form.save()}>Save</settings.ActionButton></div>
      </Show>
    </settings.Group>
  );
}

function SharedBudget(props: { status: BudgetStatus }) {
  const form = budgetForm(() => props.status);
  return (
    <Group title="Workspace budget" help={TIP}>
      <Row title="Monthly budget" description={form.used()} action={<AmountField label="Workspace budget" value={form.draft.typed} onInput={form.type} onEnter={form.enter} focus={focused()} />} />
      <Show when={form.typed() !== null}>
        <Row title="When it's used up" description={form.atLimit()} action={<Segmented class="ws-sharing" label="When it's used up" items={AT_LIMIT} value={form.draft.atLimit} disabled={budgets.busy} onChange={form.choose} />} />
      </Show>
      <Show when={form.error()}>{error => <Note error>{error()}</Note>}</Show>
      <Show when={form.dirty()}>
        <div class="pc-row-tail ws-save"><Action disabled={budgets.busy} onClick={form.reset}>Reset</Action><Action primary busy={budgets.busy} onClick={() => void form.save()}>Save</Action></div>
      </Show>
    </Group>
  );
}

export function AmountField(props: { label: string; value: string; onInput: (text: string) => void; onEnter: () => void; focus?: boolean }) {
  let input!: HTMLInputElement;
  // A menu that opened the field returns focus to its button first.
  onSettled(() => { if (props.focus) setTimeout(() => { input.focus({ preventScroll: true }); input.scrollIntoView({ block: "center" }); }, 0); });
  return (
    <label class="ws-minutes">
      <span>$</span>
      <input
        ref={input} inputmode="decimal" aria-label={props.label} value={props.value} disabled={budgets.busy}
        onInput={event => props.onInput(event.currentTarget.value)}
        onKeyDown={event => { if (event.key === "Enter") { event.preventDefault(); props.onEnter(); } }}
      />
      <span>/ mo</span>
    </label>
  );
}
