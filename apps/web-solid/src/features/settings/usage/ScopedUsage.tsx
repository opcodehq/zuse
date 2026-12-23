import { Popover } from "@kobalte/core/popover";
import { createEffect, createSignal, For, onCleanup, Show, type Accessor } from "solid-js";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { internsEnabled } from "@/core/experiments";
import { openChat } from "@/core/view";
import { readCloudTarget } from "@/features/connection/cloud";
import { BudgetUsage } from "@/features/budgets/Usage";
import { DitherMeter } from "@/features/plugins-cloud/cloud/Dither";
import { Chart } from "./Chart";
import { DitherStack } from "./DitherStack";
import { tokens } from "./format";
import { total, type Summary, type UsageGroup } from "./state";

type Report = {
  generatedAt: string;
  summary: Summary;
  partial: boolean;
  byDay: UsageGroup[];
  byModel: UsageGroup[];
  byFunding?: UsageGroup[];
  byMachine: UsageGroup[];
  byChat: UsageGroup[];
  chatMachines: Record<string, string>;
  compute: { minutes: number; periodStart: number; periodEnd: number } | null;
};

type Scope = {
  chatId?: string;
  threadId?: string;
  machineId?: string;
  targetDeviceId?: string;
  internId?: string;
  cloud?: boolean;
  cloudOnly?: boolean;
  since?: string;
  until?: string;
};

const amount = (value: number | null) => value === null ? "Cost unavailable"
  : value > 0 && value < 0.01 ? "<$0.01"
  : new Intl.NumberFormat(undefined, { style: "currency", currency: "USD" }).format(value);

export const conversationUsage = (chatId: string, deviceId: string): Scope => {
  const cloud = readCloudTarget();
  if (cloud) return { cloud: true, machineId: cloud.workspaceId };
  if (deviceId.startsWith("cloud:")) return { cloud: true, machineId: deviceId.slice(6) };
  return { threadId: state.chats[chatId]?.threadId ?? chatId, targetDeviceId: deviceId };
};

function usageOwner() {
  const user = state.account?.user as { id?: string } | undefined;
  const organization = state.account?.orgId;
  return { accountId: user?.id, organizationId: typeof organization === "string" ? organization : null };
}

async function report(scope: Scope): Promise<Report> {
  const { cloud, ...params } = scope;
  if (cloud) {
    const bound = readCloudTarget() ?? usageOwner();
    const reply = await rpc.call<{ data: Report }>(M.CLOUD_AGENT_USAGE, {
      ...params,
      ...(bound.accountId ? { expectedAccountId: bound.accountId, expectedOrganizationId: bound.organizationId } : {}),
    });
    return reply.data;
  }
  return rpc.call<Report>(scope.internId ? M.INTERN_USAGE_SUMMARY : M.USAGE_SUMMARY, params);
}

function useReport(scope: Accessor<Scope | null>, activity?: Accessor<unknown>) {
  const [result, setResult] = createSignal<Report | null>(null);
  const [loading, setLoading] = createSignal(false);
  const ownerKey = () => JSON.stringify(usageOwner());
  createEffect(() => [scope(), state.epoch, ownerKey(), activity?.()] as const, ([next, epoch, account]) => {
    let active = true;
    onCleanup(() => { active = false; });
    setResult(null);
    if (!next) { setLoading(false); return; }
    setLoading(true);
    void report(next).then(value => {
      if (active && epoch === state.epoch && account === ownerKey()) setResult(value);
    }, () => {}).finally(() => {
      if (active) setLoading(false);
    });
  });
  return { result, loading };
}

/** One colour per ranked row, shared by its swatch, its meter and its run in the stacked bar. */
const COLORS = ["#5b9cf6", "#e3a948", "#e2789f", "#5fc488", "#b38af0", "#7f86f2", "#ec8462", "#a9c74f", "#4fc6d8"];
const color = (index: number) => COLORS[index] ?? "var(--text-muted)";
const spend = (value: number | null | undefined) => amount(value ?? 0);
const shortDate = (value: number) => new Date(value).toLocaleDateString(undefined, { month: "short", day: "numeric" });

type Line = { key: string; label: string; costUsd: number | null; tokens: number; current?: boolean };
const line = (group: UsageGroup, current?: string): Line => ({
  key: group.key,
  label: group.key === current ? "This chat" : group.label,
  costUsd: group.costUsd,
  tokens: total(group),
  current: group.key === current,
});

/** A quiet word switch — the active word is bright, the others muted — in place of a tab strip. */
function Switch<T extends string>(props: { label: string; value: T; options: readonly { id: T; label: string }[]; onChange: (value: T) => void }) {
  return <div class="au-switch" role="radiogroup" aria-label={props.label}>
    <For each={props.options}>{option => <button type="button" role="radio" aria-checked={props.value === option.id ? "true" : "false"} onClick={() => props.onChange(option.id)}>{option.label}</button>}</For>
  </div>;
}

export function UsageButton(props: { lazy?: boolean; scope: Scope; breakdown?: "chat" | "machine" | "intern"; activity?: unknown; billing?: () => void }) {
  const [view, setView] = createSignal<"chats" | "models">("chats");
  const [open, setOpen] = createSignal(false);
  const read = useReport(() => !props.lazy || open() ? props.scope : null, () => props.activity);
  // A cloud chat's card ranks it among every chat on its machine, so it also reads the machine report.
  const machineScope = (): Scope | null => props.scope.cloud && props.scope.chatId && props.scope.machineId
    ? { cloud: true, machineId: props.scope.machineId } : null;
  const machine = useReport(() => open() ? machineScope() : null, () => props.activity);
  const switchable = () => props.breakdown === "intern" || !!machineScope();
  const models = () => switchable() && view() === "models";
  const lines = (value: Report): Line[] => {
    if (models()) return [...value.byModel, ...(props.breakdown === "intern" ? value.byMachine : [])].map(group => line(group));
    if (machineScope()) {
      const rows = (machine.result()?.byChat ?? []).map(group => line(group, props.scope.chatId));
      return rows.sort((a, b) => Number(!!b.current) - Number(!!a.current));
    }
    if (props.breakdown === "machine" || props.breakdown === "intern") return value.byChat.map(group => line(group));
    return value.byModel.map(group => line(group));
  };
  const title = () => props.breakdown === "intern" ? "Intern cost" : props.breakdown === "machine" ? "Machine cost" : "Chat cost";
  return (
    <Popover placement="bottom-end" gutter={6} open={open()} onOpenChange={setOpen}>
      <Popover.Trigger class="au-trigger" data-empty={read.result() ? undefined : "true"} aria-label="Agent usage" title="Estimated model cost">
        {read.result() ? spend(read.result()!.summary.costUsd) : props.breakdown === "intern" ? "Usage" : "$—"}
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content class="ws-popover au-card" aria-label="Agent usage">
          <div class="au-frame-head">
            <span class="au-eyebrow"><i aria-hidden="true" />{title()}</span>
            <Show when={switchable()}>
              <Switch label="Breakdown" value={view()} onChange={setView}
                options={[{ id: "chats", label: "Chats" }, { id: "models", label: props.breakdown === "intern" ? "Models · machines" : "Models" }]} />
            </Show>
          </div>
          <div class="au-inner">
            <Show when={read.result()} fallback={<p class="au-note">{read.loading() ? "Loading usage…" : "Usage unavailable"}</p>}>
              {value => {
                const rows = () => lines(value());
                const top = () => Math.max(0.000001, ...rows().map(row => row.costUsd ?? 0));
                const sum = () => rows().reduce((acc, row) => acc + (row.costUsd ?? 0), 0);
                const context = () => machine.result()?.summary.costUsd ?? null;
                const share = () => context() ? (value().summary.costUsd ?? 0) / context()! : null;
                return <>
                  <div class="au-total">
                    <strong>{spend(value().summary.costUsd)}</strong>
                    <span>
                      <Show when={machineScope()} fallback={`${tokens(total(value().summary))} tokens`}>
                        {context() == null ? "of this machine" : `of ${spend(context())} on this machine`}
                      </Show>
                    </span>
                  </div>
                  <Show when={value().byFunding?.length || value().partial || value().summary.costStatus === "partial"}>
                    <p class="au-note au-funding">{value().partial || value().summary.costStatus === "partial" ? "Partial estimate" : value().byFunding!.map(row => `${row.label} ${amount(row.costUsd)}`).join(" · ")}</p>
                  </Show>
                  <DitherStack label={share() == null ? "Cost by row" : `This chat is ${Math.round(share()! * 100)}% of machine cost`}
                    segments={rows().map((row, index) => ({ fraction: sum() > 0 ? (row.costUsd ?? 0) / sum() : 0, color: color(index) }))} />
                  <div class="au-rows">
                    <Show when={rows().length} fallback={<p class="au-note au-row-empty">{machineScope() && !machine.result() && !models() ? "Loading…" : "No recorded usage yet"}</p>}>
                      <For each={rows()}>{(row, index) => {
                        const link = () => !row.current && !models() && (props.breakdown === "machine" || props.breakdown === "intern" || !!machineScope()) && !!state.chats[row.key];
                        return <div class="au-row" data-current={row.current ? "true" : undefined} data-link={link() ? "true" : undefined}
                          title={`${row.label} · ${tokens(row.tokens)} tokens`}
                          onClick={() => { if (link()) { setOpen(false); openChat(row.key); } }}>
                          <span class="au-row-label"><i style={{ background: color(index()) }} />{row.label}</span>
                          <DitherMeter class="au-row-meter" fraction={(row.costUsd ?? 0) / top()} tone={color(index())} height={6} label={row.label} valueText={amount(row.costUsd)} />
                          <span class="au-row-cost">{amount(row.costUsd)}</span>
                        </div>;
                      }}</For>
                    </Show>
                  </div>
                </>;
              }}
            </Show>
          </div>
          <Show when={read.result()}>{value => {
            const compute = () => machine.result()?.compute ?? value().compute;
            return <div class="au-frame-foot">
              <Show when={compute()} fallback={<span>Estimated at published model rates</span>}>
                {c => <span>{c().minutes.toLocaleString()} machine min · {shortDate(c().periodStart)} – {shortDate(c().periodEnd)}</span>}
              </Show>
              <Show when={props.billing}><button class="au-link" onClick={() => { setOpen(false); props.billing?.(); }}>Billing</button></Show>
            </div>;
          }}</Show>
        </Popover.Content>
      </Popover.Portal>
    </Popover>
  );
}

export function WorkerUsage(props: { summary?: UsageGroup }) {
  return <Show when={props.summary}>{summary => <span class="zp-muted au-worker" title="Estimated model cost">{amount(summary().costUsd)}</span>}</Show>;
}

const TABS = [
  { id: "chat", label: "Chats", column: "Chat" },
  { id: "machine", label: "Machines", column: "Machine" },
  { id: "model", label: "Models", column: "Model" },
  { id: "intern", label: "Interns", column: "Intern" },
] as const;
type Tab = (typeof TABS)[number]["id"];

export function CloudUsage(props: { days: number; range: { since: string; until: string } | null; refresh: number }) {
  const [tab, setTab] = createSignal<Tab>("chat");
  const [hover, setHover] = createSignal<number | null>(null);
  const [machine, setMachine] = createSignal<string | undefined>();
  const [chat, setChat] = createSignal<string | undefined>();
  const [day, setDay] = createSignal<string>();
  const names = new Map<string, string>();
  createEffect(() => [props.days, props.range], () => setDay(undefined), { defer: true });
  const dates = () => {
    const selected = day();
    if (selected) {
      const start = new Date(`${selected}T00:00:00Z`);
      return { since: start.toISOString(), until: new Date(start.getTime() + 86400_000).toISOString() };
    }
    return props.range ?? { since: new Date(Date.now() - props.days * 86400_000).toISOString() };
  };
  const read = useReport(() => ({ cloud: true, ...dates(), machineId: machine(), chatId: chat() }), () => props.refresh);
  const interns = () => internsEnabled() ? state.interns : [];
  const [internRows, setInternRows] = createSignal<UsageGroup[]>([]);
  createEffect(() => [dates(), state.epoch, interns(), tab(), machine(), props.refresh] as const, ([filter, epoch, z, selected, selectedMachine]) => {
    let active = true;
    onCleanup(() => { active = false; });
    setInternRows([]);
    if (selected !== "intern" || selectedMachine) return;
    void Promise.allSettled(z.map(async item => {
      const value = await report({ ...filter, internId: item.id, targetDeviceId: item.config.homeDeviceId, cloudOnly: true });
      return { ...value.summary, key: item.id, label: item.config.name, startedAt: null, endedAt: null, sourceIds: [] };
    })).then(results => {
      if (active && epoch === state.epoch) setInternRows(results.flatMap(result => result.status === "fulfilled" && result.value.recordCount ? [result.value] : []));
    });
  });
  const [intern, setIntern] = createSignal<string>();
  const internReport = useReport(() => {
    const item = interns().find(item => item.id === intern());
    return item ? { ...dates(), internId: item.id, targetDeviceId: item.config.homeDeviceId, cloudOnly: true } : null;
  }, () => props.refresh);
  const current = () => intern() ? internReport.result() : read.result();
  createEffect(current, value => { for (const group of [...(value?.byMachine ?? []), ...(value?.byChat ?? [])]) names.set(group.key, group.label); });
  const crumbs = () => [
    intern() ? interns().find(item => item.id === intern())?.config.name ?? "Intern" : null,
    machine() ? names.get(machine()!) ?? machine()! : null,
    chat() ? names.get(chat()!) ?? "Chat" : null,
  ].filter((value): value is string => !!value);
  const reset = () => { setMachine(undefined); setChat(undefined); setIntern(undefined); setTab("chat"); };
  createEffect(internsEnabled, enabled => { if (!enabled && (tab() === "intern" || intern())) reset(); });
  const tabs = () => TABS.filter(item => item.id !== "intern" || (!intern() && interns().length > 0));
  const rows = (value: Report) => {
    const groups = tab() === "machine" ? value.byMachine : tab() === "model" ? value.byModel : tab() === "intern" ? internRows() : value.byChat;
    return [...groups].sort((a, b) => (b.costUsd ?? 0) - (a.costUsd ?? 0) || total(b) - total(a));
  };
  const select = (value: Report, key: string) => {
    if (tab() === "machine") { setMachine(key); setChat(undefined); setTab("chat"); }
    else if (tab() === "intern") { setIntern(key); setTab("chat"); }
    else if (tab() === "chat" && !chat() && !intern() && value.chatMachines[key]) { setMachine(value.chatMachines[key]); setChat(key); setTab("model"); }
  };
  const selectable = (value: Report, key: string) => tab() === "machine" || tab() === "intern" || (tab() === "chat" && !chat() && !intern() && !!value.chatMachines[key]);
  const range = () => {
    const { since, until } = dates() as { since: string; until?: string };
    const format = (date: Date) => date.toLocaleDateString(undefined, { month: "short", day: "numeric" });
    return `${format(new Date(since))} – ${format(until ? new Date(new Date(until).getTime() - 1) : new Date())}`;
  };
  return <div class="us-scroll"><div class="us-body">
    <Show when={crumbs().length}>
      <nav class="au-crumbs" aria-label="Usage scope">
        <button type="button" onClick={reset}>All cloud machines</button>
        <For each={crumbs()}>{(crumb, index) => <><span aria-hidden="true">/</span><span data-last={index() === crumbs().length - 1 ? "true" : undefined}>{crumb}</span></>}</For>
      </nav>
    </Show>
    <Show when={current()} fallback={<Show when={(intern() ? internReport.loading() : read.loading())} fallback={<div class="us-empty"><span>Cloud usage unavailable</span></div>}>
      <div class="us-body" style={{ padding: 0 }} aria-busy="true"><div class="st-skeleton" style={{ height: "320px" }} /><div class="st-skeleton" style={{ height: "96px" }} /><div class="st-skeleton" style={{ height: "208px" }} /></div>
    </Show>}>
      {value => {
        const models = () => [...value().byModel].sort((a, b) => (b.costUsd ?? 0) - (a.costUsd ?? 0)).slice(0, 4);
        const modelTotal = () => Math.max(0.000001, models().reduce((acc, row) => acc + (row.costUsd ?? 0), 0));
        const breakdown = () => rows(value());
        const breakdownCost = () => breakdown().reduce((acc, row) => acc + (row.costUsd ?? 0), 0);
        const breakdownTokens = () => Math.max(1, breakdown().reduce((acc, row) => acc + total(row), 0));
        return <>
          <section class="us-frame" aria-labelledby="cloud-usage-daily">
            <div class="us-frame-head">
              <h2 id="cloud-usage-daily">
                Daily agent usage
                <Show when={day()}><button type="button" class="us-btn" onClick={() => setDay(undefined)}>{day()} · Clear</button></Show>
              </h2>
            </div>
            <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
              <div class="us-card">
                <div class="us-summary">
                  <div class="us-lead">
                    <div class="us-eyebrow"><i aria-hidden="true" />ESTIMATED MODEL COST</div>
                    <div class="us-total">{value().summary.recordCount || value().partial ? spend(value().summary.costUsd) : "$0.00"}</div>
                    <div class="us-hint">{range()} · {tokens(total(value().summary))} tokens. Estimated at published model rates; actual billing may vary.</div>
                  </div>
                  <div class="us-sources">
                    <div class="us-sources-head"><span>COST BY MODEL</span><span>{value().byModel.length} {value().byModel.length === 1 ? "model" : "models"}</span></div>
                    <div class="us-source-grid">
                      <For each={models()}>{(model, index) => <div class="us-source">
                        <div class="us-source-line"><span>{model.label}</span><span>{amount(model.costUsd)}</span></div>
                        <DitherMeter fraction={Math.min(1, (model.costUsd ?? 0) / modelTotal())} tone={color(index())} height={6} label={model.label} valueText={amount(model.costUsd)} />
                      </div>}</For>
                    </div>
                  </div>
                </div>
              </div>
              <div class="us-card us-plot">
                <Show when={value().byDay.length} fallback={<div class="au-chart-empty">No cloud usage in this period</div>}>
                  <Chart groups={value().byDay} cost={value().summary.costUsd != null} hovered={hover()} onHover={setHover} onViewDay={index => { const group = value().byDay.slice(-90)[index]; if (group) setDay(group.key); }} />
                  <div class="us-foot" aria-live="polite">
                    <Show when={hover() !== null && value().byDay.slice(-90)[hover()!]} fallback={<span>Hover the chart for a daily breakdown · click a day to filter</span>}>
                      {group => <><strong>{group().label}</strong><span class="us-foot-values">{tokens(total(group()))} · {amount(group().costUsd)}</span></>}
                    </Show>
                  </div>
                </Show>
              </div>
            </div>
          </section>
          <section class="us-frame" aria-label="Summary">
            <div class="us-metrics">
              <div class="us-card us-metric"><div class="us-metric-head"><span>Model cost</span></div><div class="us-metric-value">{spend(value().summary.costUsd)}</div><div class="us-metric-hint">{value().byFunding?.length ? value().byFunding!.map(row => `${row.label} ${amount(row.costUsd)}`).join(" · ") : value().partial ? "Partial estimate" : "At published model rates"}</div></div>
              <div class="us-card us-metric"><div class="us-metric-head"><span>Tokens</span></div><div class="us-metric-value">{tokens(total(value().summary))}</div><div class="us-metric-hint">{tokens(value().summary.inputTokens)} in · {tokens(value().summary.outputTokens)} out</div></div>
              <div class="us-card us-metric"><div class="us-metric-head"><span>Chats</span></div><div class="us-metric-value">{value().byChat.length}</div><div class="us-metric-hint">{value().byMachine.length} {value().byMachine.length === 1 ? "machine" : "machines"}</div></div>
              <div class="us-card us-metric"><div class="us-metric-head"><span>Machine time</span></div><div class="us-metric-value">{value().compute ? `${value().compute!.minutes.toLocaleString()} min` : "—"}</div><div class="us-metric-hint">{value().compute ? `${new Date(value().compute!.periodStart).toLocaleDateString(undefined, { month: "short", day: "numeric" })} – ${new Date(value().compute!.periodEnd).toLocaleDateString(undefined, { month: "short", day: "numeric" })}` : "This billing period"}</div></div>
            </div>
          </section>
          <Show when={!crumbs().length}><BudgetUsage /></Show>
          <section class="us-frame" aria-labelledby="cloud-usage-breakdown">
            <div class="us-frame-head">
              <h2 id="cloud-usage-breakdown">Breakdown <span class="au-count">{breakdown().length}</span></h2>
              <Switch label="Breakdown" value={tab()} onChange={setTab} options={tabs()} />
            </div>
            <div class="us-card">
              <div class="us-table-wrap">
                <table class="us-table au-table">
                  <thead><tr><th scope="col">{TABS.find(item => item.id === tab())!.column}</th><th scope="col">Share</th><th scope="col">Tokens</th><th scope="col">Spend</th></tr></thead>
                  <tbody>
                    <Show when={breakdown().length} fallback={<tr><td colspan="4" class="au-table-empty">No cloud usage in this period</td></tr>}>
                      <For each={breakdown()}>{(group, index) => {
                        const share = () => breakdownCost() > 0 ? (group.costUsd ?? 0) / breakdownCost() : total(group) / breakdownTokens();
                        return <tr data-link={selectable(value(), group.key) ? "true" : undefined} tabindex={selectable(value(), group.key) ? 0 : undefined}
                          onClick={() => select(value(), group.key)} onKeyDown={event => { if (event.key === "Enter") select(value(), group.key); }}>
                          <td><span class="au-cell-name" data-rank={index() < 3 ? "top" : undefined}><i style={{ background: color(index()) }} />{group.label}</span></td>
                          <td><span class="au-share"><DitherMeter class="au-share-meter" fraction={share()} tone={color(index())} height={6} label={group.label} valueText={`${(share() * 100).toFixed(1)}%`} /><span>{(share() * 100).toFixed(1)}%</span></span></td>
                          <td class="au-muted">{tokens(total(group))}</td>
                          <td>{amount(group.costUsd)}</td>
                        </tr>;
                      }}</For>
                    </Show>
                  </tbody>
                </table>
              </div>
            </div>
          </section>
        </>;
      }}
    </Show>
  </div></div>;
}

export { useReport };
