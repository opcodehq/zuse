// What waits for the person, one card at a time, right above the message box: what the chat's agent said, what it made, and the reply. The lead's
// reply shows in grey until the person takes it with Tab, so Enter never sends words nobody looked at.
import { createMemo, createSignal, For, onSettled, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import { state } from "@/core/store";
import { openChat } from "@/core/view";
import type { Lead, LeadCase } from "@/core/lead-types";
import { shortAge } from "@/features/interns/issues-model";
import { Icon } from "@/ui/Icon";
import { agentIcon, harnessTint } from "@/ui/harness";
import { IconButton } from "@/ui/primitives";
import { waitingCases } from "./model";
import { Pictures } from "./Pictures";
import { tell } from "./state";

const touch = () => matchMedia("(pointer: coarse)").matches;

export function Deck(props: { lead: Lead }) {
  const cases = createMemo(() => waitingCases(props.lead));
  const [picked, setPicked] = createSignal<string | null>(null);
  const index = () => Math.max(0, cases().findIndex(c => c.id === picked()));
  // The next card takes the caret only when the person moved on themselves. If a card goes away while they type, the
  // rest of their words must not land in another chat's reply.
  let follow = true;
  const step = (by: number) => { follow = true; setPicked(cases()[(index() + by + cases().length) % cases().length]!.id); };
  const mounted = (field: HTMLTextAreaElement) => {
    if (follow && !touch()) queueMicrotask(() => field.focus({ preventScroll: true }));
    follow = false;
  };
  return (
    <section class="lead-deck" aria-label="Waiting for you">
      <div class="lead-stack" data-behind={Math.min(2, cases().length - 1)}>
        <For each={cases().slice(index(), index() + 1)} keyed={c => c.id}>
          {c => (
            <Card case={c()} onMount={mounted} onDone={() => { follow = true; }} pager={
              <Show when={cases().length > 1}>
                <nav class="lead-pager" aria-label="Chats waiting">
                  <IconButton icon="alt-arrow-left" label="Previous chat" size="sm" iconSize={12} onClick={() => step(-1)} />
                  <span>{index() + 1} of {cases().length}</span>
                  <IconButton icon="alt-arrow-right" label="Next chat" size="sm" iconSize={12} onClick={() => step(1)} />
                </nav>
              </Show>
            } />
          )}
        </For>
      </div>
    </section>
  );
}

function Card(props: { case: LeadCase; pager: JSX.Element; onMount: (field: HTMLTextAreaElement) => void; onDone: () => void }) {
  let field!: HTMLTextAreaElement;
  const [text, setText] = createSignal("");
  const [shown, setShown] = createSignal(0);
  const chat = () => state.chats[props.case.chatId];
  const harness = () => chat()?.config?.harness ?? "";
  const project = () => state.spaces[chat()?.spaceId ?? ""]?.name;
  /** With versions to choose from, the reply picks the one on show. */
  const suggestion = () => props.case.images?.[shown()]?.reply ?? props.case.reply;
  const offered = () => !text() && !!suggestion();
  const take = () => { setText(suggestion()); field.focus(); };
  const show = (index: number) => {
    if (text() === suggestion()) setText("");
    setShown(index);
    if (!touch()) field.focus({ preventScroll: true });
  };
  const send = (reply: string) => {
    if (!reply.trim() || state.connection.kind !== "connected") return;
    props.onDone();
    tell({ kind: "send", caseId: props.case.id, text: reply.trim() });
  };
  const keys = (event: KeyboardEvent) => {
    if (event.isComposing || event.shiftKey) return;
    if (event.key === "Tab" && offered()) { event.preventDefault(); take(); }
    if (event.key === "Enter") { event.preventDefault(); send(text()); }
  };
  // Tab does what the card says from anywhere, unless it is walking from one control to the next.
  onSettled(() => {
    const outside = (event: KeyboardEvent) => {
      if (event.key !== "Tab" || event.shiftKey || event.ctrlKey || event.altKey || event.metaKey || event.defaultPrevented) return;
      if (document.activeElement !== document.body || !offered() || document.querySelector("dialog[open]")) return;
      event.preventDefault();
      take();
    };
    document.addEventListener("keydown", outside);
    return () => document.removeEventListener("keydown", outside);
  });
  return (
    <article class="lead-card" aria-label={props.case.title}>
      <header>
        <button type="button" class="lead-chat" title="Open this chat" onClick={() => openChat(props.case.chatId)}>
          <span class="lead-agent" style={{ color: harnessTint(harness()) ?? "var(--text)" }}><Icon name={agentIcon(harness(), chat()?.config?.model)} size={18} /></span>
          <span class="lead-chat-lines"><strong>{props.case.title}</strong><small><Show when={project()}>{name => <>{name()} · </>}</Show>stopped {shortAge(props.case.stoppedAt)} ago</small></span>
        </button>
        {props.pager}
      </header>
      <Show when={props.case.images?.length}><Pictures images={props.case.images!} device={chat()?.deviceId ?? null} index={shown()} onPick={show} /></Show>
      <p class="lead-ask">{props.case.ask}</p>
      <textarea ref={el => { field = el; props.onMount(el); }} class="lead-reply" rows={1} placeholder={suggestion() || "What do you think?"} aria-label={`Your reply to ${props.case.title}`}
        value={text()} onInput={event => setText(event.currentTarget.value)} onKeyDown={keys} />
      <footer>
        <span class="lead-hint">
          <Show when={offered()} fallback={<Show when={text() && !touch()}><kbd>Enter</kbd> to send</Show>}>
            <button type="button" tabindex={-1} onClick={take}><Show when={!touch()} fallback="Edit this reply"><kbd>Tab</kbd> to use this reply</Show></button>
          </Show>
        </span>
        <button type="button" class="lead-skip" onClick={() => { props.onDone(); tell({ kind: "skip", caseId: props.case.id }); }}>Skip</button>
        <button type="button" class="lead-send" disabled={!(text().trim() || suggestion()) || state.connection.kind !== "connected"} onClick={() => send(text() || suggestion())}>Send<Icon name="arrow-up" size={14} /></button>
      </footer>
    </article>
  );
}
