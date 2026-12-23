// An Intern's automations on its Overview: what wakes it, what it asked to add, and how the last run went
// (crates/ui/src/shell/automations/intern.rs).
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { LimitField } from "@/features/budgets/LimitField";
import { readStatus } from "@/features/budgets/model";
import { errorText, uuid } from "@/core/util";
import type { Intern } from "@/core/intern-types";
import { Button, toast, Toggle, Tooltip } from "@/ui/primitives";
import { createEffect, createSignal, createStore, For, reconcile, Show } from "solid-js";
import { inCloudComputer } from "./cloud";
import { checkIn, describeTriggers, friendlyError, hasCheckIns, inOrder, lastRun, shortTriggers, type AutomationRun, type InternAutomation, withLimit } from "./automations-model";

const REFRESH = 15_000;

export function Automations(props: { intern: Intern }) {
  const [list, setList] = createStore({ rows: null as InternAutomation[] | null, error: null as string | null, pending: {} as Record<string, boolean>, daily: undefined as number | null | undefined });
  const [open, setOpen] = createSignal<string | null>(null);
  const [sure, setSure] = createSignal<string | null>(null);
  let live = "";
  let timer: ReturnType<typeof setTimeout> | undefined;

  const call = (id: string, home: string, params: Record<string, unknown>) => rpc.call<unknown>(M.CONTROL_INTERN_AUTOMATIONS, { ...params, internId: id, targetDeviceId: home });
  const takeDaily = (id: string, value: unknown) => {
    const status = readStatus(value);
    if (status && live === id) setList(draft => { draft.daily = status.interns.find(row => row.id === id)?.limitMicros ?? null; });
  };
  const saveDaily = async (perDayMicros: number | null) => {
    const { id, config } = props.intern;
    try { takeDaily(id, await rpc.call(M.INTERN_BUDGET_UPDATE, { internId: id, perDayMicros, targetDeviceId: config.homeDeviceId })); }
    catch (error) { toast(`Could not save the limit. ${friendlyError(errorText(error))}`, "danger"); }
  };
  const load = async (id: string, home: string) => {
    clearTimeout(timer);
    try {
      const rows = await call(id, home, { action: "list" });
      if (live !== id) return;
      if (!Array.isArray(rows)) throw new Error("Automations are unavailable.");
      setList(draft => {
        if (draft.rows) reconcile(rows as InternAutomation[], "id")(draft.rows);
        else draft.rows = rows as InternAutomation[];
        draft.error = null;
      });
    } catch (error) {
      // Keep the last good list; the next read tries again.
      if (live === id) setList(draft => { draft.error = friendlyError(errorText(error)); });
    }
    // Reading a cloud computer keeps it awake, so only a visit or an action reads it again.
    if (live === id && !inCloudComputer()) { clearTimeout(timer); timer = setTimeout(() => void load(id, home), REFRESH); }
  };
  createEffect(() => [props.intern.id, props.intern.config.homeDeviceId] as const, ([id, home]) => {
    live = id;
    setList(draft => { draft.rows = null; draft.error = null; draft.pending = {}; draft.daily = undefined; });
    setOpen(null);
    setSure(null);
    void load(id, home);
    // An older computer has no limits; the field stays away.
    rpc.call(M.BUDGETS, { targetDeviceId: home }).then(value => takeDaily(id, value), () => {});
    return () => { live = ""; clearTimeout(timer); };
  });
  const change = async (key: string, params: Record<string, unknown>, failure: string) => {
    if (list.pending[key]) return;
    const { id, config } = props.intern;
    setList(draft => { draft.pending[key] = true; });
    try { await call(id, config.homeDeviceId, params); }
    catch (error) { toast(`${failure}. ${friendlyError(errorText(error))}`, "danger"); }
    if (live === id) await load(id, config.homeDeviceId);
    setList(draft => { delete draft.pending[key]; });
  };
  const setEnabled = (row: InternAutomation, enabled: boolean) =>
    void change(row.id, { action: "setEnabled", id: row.id, expectedRevision: row.revision, enabled }, enabled ? "Could not turn on the automation" : "Could not pause the automation");
  const setLimit = (row: InternAutomation, amount: Parameters<typeof withLimit>[1]) =>
    void change(row.id, { action: "setSpendLimit", id: row.id, expectedRevision: row.revision, spendLimit: withLimit(row.config.spendLimit, amount) }, "Could not save the limit");
  // Why it went off is in its latest runs.
  const [runs, setRuns] = createSignal<AutomationRun[]>([]);
  createEffect(() => { const row = list.rows?.find(r => r.id === open()); return row && !row.config.enabled && row.pausedReason ? row.id : null; }, automation => {
    setRuns([]);
    if (!automation) return;
    const { id, config } = props.intern;
    let current = true;
    call(id, config.homeDeviceId, { action: "runs", id: automation }).then(rows => { if (current && Array.isArray(rows)) setRuns((rows as AutomationRun[]).slice(0, 3)); }, () => {});
    return () => { current = false; };
  });
  const toggle = (id: string) => { setSure(null); setOpen(current => (current === id ? null : id)); };
  const remove = (row: InternAutomation) => {
    if (sure() !== row.id) return void setSure(row.id);
    setSure(null);
    void change(row.id, { action: "delete", id: row.id }, "Could not delete the automation");
  };

  return (
    <section class="zp-auto" aria-label="Automations">
      <h3>Automations</h3>
      <Show when={list.rows} fallback={<p class="zp-auto-note">{list.error ?? "Loading…"}</p>}>
        {rows => (
          <>
            <Show when={!hasCheckIns(rows())}>
              <div class="zp-auto-line">
                <Tooltip content="Looks at Slack and open issues twice a day. Skips when nothing is new."><span class="zp-auto-name">Check-ins</span></Tooltip>
                <Toggle label="Check-ins" checked={!!list.pending["check-in"]} onChange={() => void change("check-in", { action: "save", automation: checkIn() }, "Could not turn on check-ins")} />
              </div>
            </Show>
            <For each={inOrder(rows())}>
              {row => {
                const shown = () => open() === row.id;
                const busy = () => !!list.pending[row.id];
                const paused = () => (!row.config.enabled && row.pausedReason) || null;
                const when = () => describeTriggers(row.config.triggers) + (row.lastRun && !paused() ? ` · ${lastRun(row.lastRun)}` : "");
                return (
                  <div class="zp-auto-row" data-open={shown() ? "true" : undefined}>
                    <div class="zp-auto-line">
                      <button type="button" class="zp-auto-head" aria-expanded={shown() ? "true" : "false"} onClick={() => toggle(row.id)}>
                        <span class="zp-auto-name">{row.config.name}</span>
                        <Show when={!row.needsApproval && !shown()}><small data-danger={paused() ? "true" : undefined}>{paused() ? "Paused" : shortTriggers(row.config.triggers)}</small></Show>
                      </button>
                      {/* What it would do has to be read before it can be turned on. */}
                      <Show when={row.needsApproval} fallback={<Toggle label={row.config.name} checked={row.config.enabled !== busy()} onChange={() => setEnabled(row, !row.config.enabled)} />}>
                        <Show when={!shown()}><Button size="sm" onClick={() => toggle(row.id)}>Review</Button></Show>
                      </Show>
                    </div>
                    <Show when={shown()}>
                      <p class="zp-auto-prompt">{row.config.prompt}</p>
                      <p class="zp-auto-note">{when()}</p>
                      <Show when={paused()}>{reason => <p class="zp-auto-note" data-danger="true">{reason()}</p>}</Show>
                      <Show when={paused() && runs().length}>
                        <ul class="zp-auto-runs" aria-label="Recent runs"><For each={runs()}>{run => <li class="zp-auto-note">{lastRun(run)}</li>}</For></ul>
                      </Show>
                      <div class="zp-limits">
                        <span class="zp-auto-note">Spend limit</span>
                        <LimitField label="A run" name="Spend limit a run" value={row.config.spendLimit?.perRunMicros} busy={busy()} onSave={perRunMicros => setLimit(row, { perRunMicros })} />
                        <LimitField label="A day" name="Spend limit a day" value={row.config.spendLimit?.perDayMicros} busy={busy()} onSave={perDayMicros => setLimit(row, { perDayMicros })} />
                      </div>
                      <div class="zp-auto-actions">
                        <Show when={row.needsApproval}><Button size="sm" variant="primary" disabled={busy()} onClick={() => setEnabled(row, true)}>Turn on</Button></Show>
                        <Show when={row.config.enabled}><Button size="sm" disabled={busy()} onClick={() => void change(row.id, { action: "run", id: row.id, requestId: uuid() }, "Could not start the run")}>Run now</Button></Show>
                        <Button size="sm" variant={sure() === row.id ? "danger" : undefined} disabled={busy()} onClick={() => remove(row)}>{sure() === row.id ? "Delete for good" : "Delete"}</Button>
                      </div>
                    </Show>
                  </div>
                );
              }}
            </For>
            <Show when={list.daily !== undefined}>
              <div class="zp-auto-line">
                <LimitField
                  label="Daily spend limit" name="Daily spend limit" value={list.daily} onSave={micros => void saveDaily(micros)}
                  hint="Estimated from tokens at published prices, for everything this Intern does. When it's reached, new work waits until tomorrow."
                />
              </div>
            </Show>
          </>
        )}
      </Show>
    </section>
  );
}
