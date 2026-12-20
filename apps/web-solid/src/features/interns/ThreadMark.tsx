// An Intern thread's mark, drawn the same on every web surface (see thread-model.ts).
import { Show } from "solid-js";
import { Icon } from "@/ui/Icon";
import { THREAD_LOOKS, type ThreadMark } from "./thread-model";

export function ThreadMarkIcon(props: { mark: ThreadMark }) {
  const look = () => THREAD_LOOKS[props.mark];
  return (
    <span class="zp-thread-mark" role="img" data-mark={props.mark} data-glyph={look().glyph} data-tone={look().tone ?? undefined} title={look().label} aria-label={look().label}>
      <Show when={look().glyph === "clock"}><Icon name="clock-circle" size={12} /></Show>
      <Show when={look().glyph === "check"}><Icon name="check" size={11} /></Show>
    </span>
  );
}
