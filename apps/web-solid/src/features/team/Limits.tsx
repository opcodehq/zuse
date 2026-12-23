// Monthly machine minutes and budgets per member, for the people who manage billing.
import { AmountField, AT_LIMIT, INVALID } from "@/features/budgets/Settings";
import { amount, asText, type AtLimit, type BudgetRow, detail, fraction, overWorkspace, parseAmount, reached, spent, withMember } from "@/features/budgets/model";
import { budgets, saveBudgets } from "@/features/budgets/state";
import { count } from "@/features/plugins-cloud/cloud/money";
import { Action, Badge, Group, Note, Row, Segmented } from "@/features/plugins-cloud/ui";
import { IconButton, Menu, type MenuItem } from "@/ui/primitives";
import { createMemo, createStore, For, Show } from "solid-js";
import { memberName } from "./changes";
import { editMemberLimit, limitsDirty, models, resetLimits, saveLimits, setMemberLimit, typeDefaultLimit, typeMemberLimit } from "./models-state";
import { Avatar } from "./parts";
import { limitDetail, limitRows, type LimitRow, type MemberLimits } from "./routing";
import { team } from "./state";

const TIP = "Everyone shares the workspace's machine minutes. A member who reaches their monthly limit has only their own cloud computers paused; everyone else keeps working. Limits reset when the plan renews.";

export function LimitsSection() {
  return <Show when={models.limits}>{limits => <Limits limits={limits()} />}</Show>;
}

function Limits(props: { limits: MemberLimits }) {
  const members = () => {
    // Billing members can't read the roster; they get names only.
    const named = team.team?.billingMembers?.map(row => ({ id: row.id, name: memberName(row) }));
    return named ?? (team.team?.members ?? []).filter(row => !row.status || row.status === "active").map(row => ({ id: row.id, name: memberName(row) }));
  };
  const rows = createMemo(() => limitRows(props.limits, members()));
  // A member's part of the workspace budget sits on the same line as their minutes.
  const [own, setOwn] = createStore({ member: null as string | null, typed: "", atLimit: "pause" as AtLimit, error: null as string | null });
  const budget = (id: string): BudgetRow | undefined => (budgets.status?.canEdit && !budgets.status.local ? budgets.status.members.find(row => row.id === id) ?? { scope: "member", id, spentMicros: 0, atLimit: "pause" } : undefined);
  const limited = (id: string) => { const row = budget(id); return typeof row?.limitMicros === "number" ? row : undefined; };
  const editBudget = (id: string) => { const row = limited(id); setOwn(d => { d.member = id; d.typed = asText(row?.limitMicros); d.atLimit = row?.atLimit ?? "pause"; d.error = null; }); };
  const closeBudget = () => setOwn(d => { d.member = null; d.error = null; });
  const about = (row: LimitRow) => {
    if (own.member === row.id) return overWorkspace(budgets.status!, parseAmount(own.typed)) ?? limitDetail(row);
    const money = limited(row.id);
    return money ? `${limitDetail(row)} · ${detail(money, budgets.status!)}` : limitDetail(row);
  };
  const dirty = () => limitsDirty() || own.member !== null;
  const busy = () => models.limitsBusy || budgets.busy;
  const save = async () => {
    if (own.member !== null) {
      const limit = parseAmount(own.typed);
      if (limit === undefined) return setOwn(d => { d.error = INVALID; });
      if (!(await saveBudgets(withMember(budgets.status!, own.member, limit, own.atLimit)))) return setOwn(d => { d.error = budgets.error; });
      closeBudget();
    }
    if (limitsDirty()) await saveLimits();
  };
  const enter = () => { if (dirty()) void save(); };
  const items = (row: LimitRow): MenuItem[] => [
    { label: "Set limit…", icon: "pen", onSelect: () => editMemberLimit(row.id, row.limit) },
    ...(row.custom ? [{ label: "Use default", icon: "restart", onSelect: () => void setMemberLimit(row.id, undefined) }] : []),
    ...(row.custom && row.limit === null ? [] : [{ label: "No limit", icon: "close", onSelect: () => void setMemberLimit(row.id, null) }]),
    ...(budget(row.id) ? [{ label: "Set budget…", icon: "pen", onSelect: () => editBudget(row.id) }] : []),
    ...(limited(row.id) ? [{ label: "Remove budget", icon: "close", onSelect: () => void saveBudgets(withMember(budgets.status!, row.id, null, "notify")) }] : []),
  ];
  return (
    <Group title="Member limits" help={TIP}>
      <Row
        title="Default per member"
        description="Applies to members without their own limit. Blank for no limit."
        action={<Minutes label="Default machine minutes per member" value={models.draft.typed} onInput={typeDefaultLimit} onEnter={enter} />}
      />
      <For each={rows()} keyed={row => row.id}>
        {row => (
          <Row
            title={<span class="ws-person"><Avatar seed={row().id} name={row().name} shape="person" /><span class="ws-person-copy"><span class="ws-person-name"><span>{row().name}</span></span><small>{about(row())}</small></span></span>}
            action={
              <>
                <Show when={row().limited}><Badge tone="warn">Paused</Badge></Show>
                <Show when={own.member === row().id} fallback={<Show when={limited(row().id)}>{money => <Spend row={money()} />}</Show>}>
                  <Segmented class="ws-sharing" label={`When ${row().name}'s budget is used up`} items={AT_LIMIT} value={own.atLimit} disabled={budgets.busy} onChange={value => setOwn(d => { d.atLimit = value; })} />
                  <AmountField label={`Budget for ${row().name}`} value={own.typed} onInput={text => setOwn(d => { d.typed = text; d.error = null; })} onEnter={enter} focus />
                </Show>
                <Show when={own.member !== row().id}>
                  <Show when={models.draft.member === row().id} fallback={<Meter row={row()} />}>
                    <Minutes label={`Machine minutes for ${row().name}`} value={models.draft.memberTyped} onInput={typeMemberLimit} onEnter={enter} focus />
                  </Show>
                </Show>
                <Show when={row().known}>
                  <Menu placement="bottom-end" trigger={attrs => <IconButton {...attrs} icon="more-horizontal" label={`Limit options for ${row().name}`} disabled={busy()} />} items={items(row())} />
                </Show>
              </>
            }
          />
        )}
      </For>
      <Show when={own.error ?? models.limitsError} fallback={<Show when={models.limitsNotice}>{notice => <Note>{notice()}</Note>}</Show>}>{error => <Note error>{error()}</Note>}</Show>
      <Show when={dirty()}>
        <div class="pc-row-tail ws-save"><Action disabled={busy()} onClick={() => { closeBudget(); resetLimits(); }}>Reset</Action><Action primary busy={busy()} onClick={() => void save()}>Save</Action></div>
      </Show>
    </Group>
  );
}

function Minutes(props: { label: string; value: string; onInput: (text: string) => void; onEnter: () => void; focus?: boolean }) {
  return (
    <label class="ws-minutes">
      <input
        inputmode="numeric" aria-label={props.label} value={props.value} disabled={models.limitsBusy}
        // The menu that opened this field returns focus to its button first.
        ref={node => { if (props.focus) setTimeout(() => node.focus(), 0); }}
        onInput={event => props.onInput(event.currentTarget.value)}
        onKeyDown={event => { if (event.key === "Enter") { event.preventDefault(); props.onEnter(); } }}
      />
      <span>min / mo</span>
    </label>
  );
}

/** "$61.40 / $70" over its meter. */
function Spend(props: { row: BudgetRow }) {
  return (
    <span class="ws-meter">
      <span>{`${spent(props.row.spentMicros)} / ${amount(props.row.limitMicros!)}`}</span>
      <span class="ws-bar" data-full={reached(props.row) ? "true" : undefined}><span style={{ width: `${fraction(props.row) * 100}%` }} /></span>
    </span>
  );
}

function Meter(props: { row: LimitRow }) {
  const limit = () => props.row.limit;
  const full = () => limit() !== null && props.row.used >= limit()!;
  return (
    <span class="ws-meter">
      <span>{limit() === null ? count(props.row.used) : `${count(props.row.used)} / ${count(limit()!)}`} <small>min</small></span>
      <Show when={limit() !== null} fallback={<small>No limit</small>}>
        <span class="ws-bar" data-full={full() ? "true" : undefined}><span style={{ width: `${full() ? 100 : (props.row.used / limit()!) * 100}%` }} /></span>
      </Show>
    </span>
  );
}
