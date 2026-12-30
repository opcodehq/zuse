// The page when there is no chat on it: asking who someone is, or why the link doesn't open.
import { Icon } from "@/ui/Icon";
import { Button, TextField } from "@/ui/primitives";
import { type JSX } from "@solidjs/web";
import { createSignal, Show, untrack } from "solid-js";

/** `MAX_NAME` in crates/protocol/src/shared_chats.rs. */
const LONGEST = 60;

export function Notice(props: { heading: string; detail?: string; busy?: boolean; children?: JSX.Element }) {
  return (
    <div class="shared-chat-notice">
      <Icon class="shared-chat-mark" data-busy={props.busy ? "true" : undefined} name="zuse-logo" size={36} />
      <h2>{props.heading}</h2>
      <Show when={props.detail}><p>{props.detail}</p></Show>
      {props.children}
    </div>
  );
}

export function AskName(props: { name: string; onName: (name: string) => void }) {
  const [name, setName] = createSignal(untrack(() => props.name));
  return (
    <Notice heading="Someone shared a chat with you" detail="Watch it live as an AI agent works. Whoever shared it can see who's here.">
      <form onSubmit={event => { event.preventDefault(); if (name().trim()) props.onName(name().trim()); }}>
        <label for="viewer-name">Your name</label>
        <TextField id="viewer-name" autocomplete="name" autofocus maxlength={LONGEST} placeholder="Ada" value={name()} onInput={event => setName(event.currentTarget.value)} />
        <Button type="submit" variant="primary" disabled={!name().trim()}>Watch the chat</Button>
      </form>
    </Notice>
  );
}
