import { Show } from "solid-js";
import { state } from "@/core/store";
import { now } from "@/features/sidebar/util";
import { startLabel } from "./started";
import { coordinatorOf } from "./state";

/** When an Intern's conversation began, above its first word. */
export function StartedAt(props: { chatId: string }) {
  const at = () => (coordinatorOf(props.chatId) ? Date.parse(state.chats[props.chatId]?.createdAt ?? "") || null : null);
  return <Show when={at()}>{time => <time class="t-started" datetime={new Date(time()).toISOString()}>{startLabel(time(), now())}</time>}</Show>;
}
