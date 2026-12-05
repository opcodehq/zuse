import { Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import type { AttentionRequest } from "@/core/attention-model";
import { tomorrowMorning } from "@/core/attention-model";
import { Icon } from "@/ui/Icon";
import { Menu } from "@/ui/primitives";

export function ActivityRowActions(props: {
  quiet: boolean;
  onAttention: (request: AttentionRequest) => void;
  onCustomSnooze: () => void;
  more?: JSX.Element;
}) {
  return <span class="sb-activity-actions">
    <Show when={!props.quiet}><Menu placement="bottom-end" trigger={attrs => <button {...attrs} type="button" title="Snooze" aria-label="Snooze thread"><Icon name="clock-circle" size={13} /></button>} items={[
      { label: "1 hour", onSelect: () => props.onAttention({ mode: "snoozed", until: new Date(Date.now() + 3600000).toISOString() }) },
      { label: "Tomorrow at 9 AM", onSelect: () => props.onAttention({ mode: "snoozed", until: tomorrowMorning() }) },
      { label: "Custom…", onSelect: () => props.onCustomSnooze() },
    ]} /></Show>
    <button type="button" title={props.quiet ? "Wake" : "Settle"} aria-label={props.quiet ? "Wake thread" : "Settle thread"} onClick={() => props.onAttention({ mode: props.quiet ? "active" : "settled" })}><Icon name={props.quiet ? "arrow-up-right" : "check-circle"} size={13} /></button>
    {props.more}
  </span>;
}
