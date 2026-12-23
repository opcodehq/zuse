// Settings → Workspace → Budgets: the month's budget, each member's part of it, and what happens when one is used up.
import { Action, Group, Note, Row, Segmented } from "@/features/plugins-cloud/ui";
import { memberName } from "@/features/team/changes";
import { Avatar } from "@/features/team/parts";
import { team } from "@/features/team/state";
import { IconButton, Menu, type MenuItem } from "@/ui/primitives";
import { createEffect, createMemo, createStore, For, onSettled, Show } from "solid-js";
import { amount, asText, type AtLimit, type BudgetRow, type BudgetStatus, detail, fraction, overWorkspace, parseAmount, reached, spent, withMember, withWorkspace } from "./model";
import { budgets, refreshBudgets, saveBudgets } from "./state";

const TIP = "Counts cloud computers, models and what agents use on members' own computers, estimated at published prices. Use on a subscription counts at the same prices. Budgets reset on the first of each month.";
const LOCAL_TIP = "Counts what agents use on this computer, estimated at published prices. Use on a subscription counts at the same prices. The budget resets on the first of each month.";
const AT_LIMIT: { value: AtLimit; label: string }[] = [{ value: "notify", label: "Notify only" }, { value: "pause", label: "Pause new work" }];
const INVALID = "Enter an amount in dollars, or leave it blank for no budget.";

/** Only for people who may change budgets; everyone sees their own on the Usage page. */
export function BudgetSettings() {
  onSettled(() => { void refreshBudgets(); });
  return <Show when={budgets.status?.canEdit ? budgets.status : null}>{status => <Budgets status={status()} />}</Show>;
}

function Budgets(props: { status: BudgetStatus }) {
  const [draft, setDraft] = createStore({ typed: "", atLimit: "notify" as AtLimit, member: null as string | null, memberTyped: "", memberAtLimit: "pause" as AtLimit, error: null as string | null });
  const saved = () => props.status.workspace;
  const reset = () => setDraft(d => { d.typed = asText(saved().limitMicros); d.atLimit = saved().atLimit; d.member = null; d.error = null; });
  // Spend moves all the time; only a changed budget starts the form over.
  const version = createMemo(() => `${props.status.revision} ${saved().limitMicros} ${saved().atLimit}`);
  createEffect(version, () => reset());
  const typed = () => parseAmount(draft.typed);
  const headDirty = () => typed() !== (saved().limitMicros ?? null) || (typed() !== null && draft.atLimit !== saved().atLimit);
  const dirty = () => headDirty() || draft.member !== null;
  const members = createMemo(() => {
    if (props.status.local) return [];
    const byId = new Map(props.status.members.map(row => [row.id!, row]));
    const roster = team.team?.billingMembers ?? team.team?.members?.filter(row => !row.status || row.status === "active");
    // Without the roster, the status names every member itself.
    if (!roster) return props.status.members.map(row => ({ id: row.id!, name: row.name ?? "Member", row }));
    return roster.map(row => ({ id: row.id, name: memberName(row), row: byId.get(row.id) ?? { scope: "member", id: row.id, spentMicros: 0, atLimit: "pause" } satisfies BudgetRow as BudgetRow }));
  });
  const edit = (id: string, row: BudgetRow) => setDraft(d => { d.member = id; d.memberTyped = asText(row.limitMicros); d.memberAtLimit = typeof row.limitMicros === "number" ? row.atLimit : "pause"; d.error = null; });
  const save = async () => {
    const limit = typed();
    const own = draft.member === null ? null : parseAmount(draft.memberTyped);
    if (limit === undefined || own === undefined) return setDraft(d => { d.error = INVALID; });
    const head = withWorkspace(props.status, limit, limit === null ? "notify" : draft.atLimit);
    const members = draft.member === null ? head.members : withMember(props.status, draft.member, own, draft.memberAtLimit).members;
    if (await saveBudgets({ ...head, members })) reset();
  };
  const items = (id: string, row: BudgetRow): MenuItem[] => [
    { label: "Set budget…", icon: "pen", onSelect: () => edit(id, row) },
    ...(typeof row.limitMicros === "number" ? [{ label: "Remove budget", icon: "close", onSelect: () => void saveBudgets(withMember(props.status, id, null, "notify")) }] : []),
  ];
  const memberNote = () => (draft.member === null ? null : overWorkspace({ ...props.status, workspace: { ...saved(), limitMicros: typed() ?? undefined, atLimit: draft.atLimit } }, parseAmount(draft.memberTyped)));
  const enter = () => { if (dirty()) void save(); };
  return (
    <Group title="Budgets" help={props.status.local ? LOCAL_TIP : TIP}>
      <Row
        title={props.status.local ? "Monthly budget" : "Workspace budget"}
        description={typeof saved().limitMicros === "number" ? `${spent(saved().spentMicros)} used this month` : "Off. Leave it blank to work without one."}
        action={<AmountField label={props.status.local ? "Monthly budget" : "Workspace budget"} value={draft.typed} onInput={text => setDraft(d => { d.typed = text; d.error = null; })} onEnter={enter} />}
      />
      <Show when={typed() !== null}>
        <Row
          title="When it's used up"
          description={draft.atLimit === "pause" ? "Running turns finish. New messages wait until it's raised or the month ends." : "Everyone keeps working. A notice at 80% and at 100%."}
          action={<Segmented class="ws-sharing" label="When it's used up" items={AT_LIMIT} value={draft.atLimit} disabled={budgets.busy} onChange={value => setDraft(d => { d.atLimit = value; })} />}
        />
      </Show>
      <For each={members()} keyed={member => member.id}>
        {member => (
          <Row
            title={<span class="ws-person"><Avatar seed={member().id} name={member().name} shape="person" /><span class="ws-person-copy"><span class="ws-person-name"><span>{member().name}</span></span><small>{detail(member().row, props.status)}</small></span></span>}
            action={
              <Show when={draft.member === member().id} fallback={<>
                <Meter row={member().row} />
                <Menu placement="bottom-end" trigger={attrs => <IconButton {...attrs} icon="more-horizontal" label={`Budget options for ${member().name}`} disabled={budgets.busy} />} items={items(member().id, member().row)} />
              </>}>
                <Segmented class="ws-sharing" label={`When ${member().name}'s budget is used up`} items={AT_LIMIT} value={draft.memberAtLimit} disabled={budgets.busy} onChange={value => setDraft(d => { d.memberAtLimit = value; })} />
                <AmountField label={`Budget for ${member().name}`} value={draft.memberTyped} onInput={text => setDraft(d => { d.memberTyped = text; d.error = null; })} onEnter={enter} focus />
              </Show>
            }
          >
            <Show when={draft.member === member().id && memberNote()}>{note => <p class="ws-budget-note">{note()}</p>}</Show>
          </Row>
        )}
      </For>
      <Show when={draft.error ?? budgets.error}>{error => <Note error>{error()}</Note>}</Show>
      <Show when={dirty()}>
        <div class="pc-row-tail ws-save"><Action disabled={budgets.busy} onClick={reset}>Reset</Action><Action primary busy={budgets.busy} onClick={() => void save()}>Save</Action></div>
      </Show>
    </Group>
  );
}

function AmountField(props: { label: string; value: string; onInput: (text: string) => void; onEnter: () => void; focus?: boolean }) {
  let input!: HTMLInputElement;
  // The menu that opened a member's field returns focus to its button first.
  onSettled(() => { if (props.focus) setTimeout(() => input.focus(), 0); });
  return (
    <label class="ws-minutes">
      <span>$</span>
      <input
        ref={input} inputmode="decimal" aria-label={props.label} value={props.value} disabled={budgets.busy}
        onInput={event => props.onInput(event.currentTarget.value)}
        onKeyDown={event => { if (event.key === "Enter") { event.preventDefault(); props.onEnter(); } }}
      />
      <span>/ month</span>
    </label>
  );
}

function Meter(props: { row: BudgetRow }) {
  const limit = () => props.row.limitMicros;
  return (
    <span class="ws-meter">
      <span>{typeof limit() === "number" ? `${spent(props.row.spentMicros)} / ${amount(limit()!)}` : spent(props.row.spentMicros)}</span>
      <Show when={typeof limit() === "number"}>
        <span class="ws-bar" data-full={reached(props.row) ? "true" : undefined}><span style={{ width: `${fraction(props.row) * 100}%` }} /></span>
      </Show>
    </span>
  );
}
