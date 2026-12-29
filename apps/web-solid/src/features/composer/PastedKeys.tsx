// The chips for the keys in the draft: what each is, and a way back when it isn't one.
import { Icon } from "@/ui/Icon";
import { For, Show } from "solid-js";
import { draftFor, type PastedKey } from "./drafts";
import { keysIn, keyState, pastedText, type KeyState } from "./pastedKeys";

const SAYS: Record<KeyState, string> = {
  waiting: "Stays out of the chat. The agent gets it in a private file.",
  sent: "In a private file for 24 hours.",
  gone: "This key is no longer in memory. Paste it again.",
};

export function PastedKeys(props: { draftKey: string; replace: (token: string, text: string) => void }) {
  const keys = () => keysIn(draftFor(props.draftKey));
  return (
    <Show when={keys().length}>
      <div class="cmp-secrets" role="list" aria-label="Pasted keys">
        <For each={keys()}>{key => <Chip key={key} replace={props.replace} />}</For>
      </div>
    </Show>
  );
}

function Chip(props: { key: PastedKey; replace: (token: string, text: string) => void }) {
  const label = () => props.key.token.slice(1, -1);
  const shows = () => keyState(props.key);
  return (
    <div class="cmp-secret" role="listitem" data-state={shows()} title={SAYS[shows()]}>
      <Icon name="key-minimalistic" size={13} />
      <span class="cmp-truncate">{label()}</span>
      <Show when={shows() === "gone"}><span class="cmp-secret-note">Paste it again</span></Show>
      <Show when={pastedText(props.key)}>
        {text => <button type="button" class="cmp-secret-action" onClick={() => props.replace(props.key.token, text())}>Paste as text</button>}
      </Show>
    </div>
  );
}
