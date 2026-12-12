import { createSignal, Show } from "solid-js";
import { openChat } from "@/core/view";
import type { Zapper, ZapperDecision } from "@/core/zapper-types";
import { Button } from "@/ui/primitives";
import { command, commandState } from "./state";

export function Decision(props: { zapper: Zapper; decision: ZapperDecision; onDone?: () => void; onDismiss?: () => void }) {
  const [answer, setAnswer] = createSignal("");
  const blocked = () => !answer().trim() || commandState.busy || (commandState.uncertain && !!commandState.error);
  const submit = async (event: Event) => {
    event.preventDefault();
    if (blocked() || props.decision.answer !== null) return;
    try {
      await command(props.zapper.id, { type: "decide", decision: { ...props.decision, answer: answer().trim() } });
      props.onDone?.();
    } catch {
      return;
    }
  };
  return (
    <form class="zp-card zp-form zp-decision" onSubmit={submit}>
      <Show when={props.onDismiss}>
        <header class="zp-kicker">Needs your decision<button type="button" onClick={() => props.onDismiss?.()}>Dismiss</button></header>
      </Show>
      <p>{props.decision.question}</p>
      <footer>
        <textarea required rows={1} aria-label="Your answer" placeholder="Write your answer…" value={answer()}
          disabled={commandState.busy} onInput={event => setAnswer(event.currentTarget.value)} />
        <Button size="sm" type="submit" variant="primary" disabled={blocked()}>Send</Button>
      </footer>
      <Show when={props.decision.workerChatId}>
        {chat => <button class="zp-related" type="button" onClick={() => openChat(chat())}>Open related thread ↗</button>}
      </Show>
    </form>
  );
}
