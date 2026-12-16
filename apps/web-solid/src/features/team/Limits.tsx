// Monthly machine minutes per member, for the people who manage billing.
import { count } from "@/features/plugins-cloud/cloud/money";
import { Action, Badge, Group, Note, Row } from "@/features/plugins-cloud/ui";
import { IconButton, Menu, type MenuItem } from "@/ui/primitives";
import { createMemo, For, Show } from "solid-js";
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
  const items = (row: LimitRow): MenuItem[] => [
    { label: "Set limit…", icon: "pen", onSelect: () => editMemberLimit(row.id, row.limit) },
    ...(row.custom ? [{ label: "Use default", icon: "restart", onSelect: () => void setMemberLimit(row.id, undefined) }] : []),
    ...(row.custom && row.limit === null ? [] : [{ label: "No limit", icon: "close", onSelect: () => void setMemberLimit(row.id, null) }]),
  ];
  return (
    <Group title="Member limits" help={TIP}>
      <Row
        title="Default per member"
        description="Applies to members without their own limit. Blank for no limit."
        action={<Minutes label="Default machine minutes per member" value={models.draft.typed} onInput={typeDefaultLimit} />}
      />
      <For each={rows()} keyed={row => row.id}>
        {row => (
          <Row
            title={<span class="ws-person"><Avatar seed={row().id} name={row().name} shape="person" /><span class="ws-person-copy"><span class="ws-person-name"><span>{row().name}</span></span><small>{limitDetail(row())}</small></span></span>}
            action={
              <>
                <Show when={row().limited}><Badge tone="warn">Paused</Badge></Show>
                <Show when={models.draft.member === row().id} fallback={<Meter row={row()} />}>
                  <Minutes label={`Machine minutes for ${row().name}`} value={models.draft.memberTyped} onInput={typeMemberLimit} focus />
                </Show>
                <Show when={row().known}>
                  <Menu placement="bottom-end" trigger={attrs => <IconButton {...attrs} icon="more-horizontal" label={`Limit options for ${row().name}`} disabled={models.limitsBusy} />} items={items(row())} />
                </Show>
              </>
            }
          />
        )}
      </For>
      <Show when={models.limitsError} fallback={<Show when={models.limitsNotice}>{notice => <Note>{notice()}</Note>}</Show>}>{error => <Note error>{error()}</Note>}</Show>
      <Show when={limitsDirty()}>
        <div class="pc-row-tail ws-save"><Action disabled={models.limitsBusy} onClick={resetLimits}>Reset</Action><Action primary busy={models.limitsBusy} onClick={() => void saveLimits()}>Save</Action></div>
      </Show>
    </Group>
  );
}

function Minutes(props: { label: string; value: string; onInput: (text: string) => void; focus?: boolean }) {
  return (
    <label class="ws-minutes">
      <input
        inputmode="numeric" aria-label={props.label} value={props.value} disabled={models.limitsBusy}
        // The menu that opened this field returns focus to its button first.
        ref={node => { if (props.focus) setTimeout(() => node.focus(), 0); }}
        onInput={event => props.onInput(event.currentTarget.value)}
        onKeyDown={event => { if (event.key === "Enter") { event.preventDefault(); if (limitsDirty()) void saveLimits(); } }}
      />
      <span>min / mo</span>
    </label>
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
