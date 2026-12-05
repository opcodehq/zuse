import type { JSX } from "@solidjs/web";
import { Show } from "solid-js";
import { Icon } from "@/ui/Icon";

export function ActivityRowContent(props: {
  title: JSX.Element;
  metadata: JSX.Element;
  age: string;
  ageTitle?: string;
  status?: JSX.Element;
  pinned?: boolean;
  actions?: JSX.Element;
  button: JSX.ButtonHTMLAttributes<HTMLButtonElement>;
}) {
  return <>
    <button {...props.button} type="button" class={["sb-row-open", "sb-focus", "sb-activity-open", props.button.class]}>
      <span class="sb-row-line"><span class="sb-row-title">{props.title}</span></span>
      <span class="sb-row-meta sb-activity-meta">{props.metadata}</span>
    </button>
    <span class="sb-activity-trail">
      <span class="sb-activity-rest"><Show when={props.pinned}><span role="img" aria-label="Pinned"><Icon name="pin" size={11} /></span></Show><Show when={props.status} fallback={<span class="sb-row-time" title={props.ageTitle}>{props.age}</span>}>{props.status}</Show></span>
      <Show when={props.actions}><span class="sb-activity-controls">{props.actions}</span></Show>
    </span>
  </>;
}
