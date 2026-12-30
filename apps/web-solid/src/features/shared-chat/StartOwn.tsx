// The way into Zuse from someone else's chat: a composer whose message starts a chat of one's own.
import { TrayPill } from "@/features/composer/TrayPill";
import { Icon } from "@/ui/Icon";
import { createSignal, Show } from "solid-js";
import "@/features/composer/composer.css";

/** `MAX_PROMPT_CHARS` in crates/protocol/src/prompt_link.rs. */
const LONGEST = 8000;

export function StartOwn(props: { away: { title: string; subtitle: string } | null }) {
  const [text, setText] = createSignal("");
  const start = () => {
    const prompt = text().trim();
    if (prompt) window.open(`/app/#new?prompt=${encodeURIComponent(prompt)}`, "_blank", "noopener");
  };
  return (
    <form class="cmp-column shared-chat-own" onSubmit={event => { event.preventDefault(); start(); }}>
      <div class="cmp-tray">
        <Show when={props.away}>{away => <TrayPill icon="wifi-off" title={away().title} subtitle={away().subtitle} />}</Show>
      </div>
      <div class="cmp-card">
        <div class="cmp-editor">
          <textarea
            id="own-prompt" class="cmp-input" rows={1} maxlength={LONGEST} aria-label="Start your own chat" placeholder="Start your own chat with Zuse…"
            value={text()} onInput={event => setText(event.currentTarget.value)}
            onKeyDown={event => { if (event.key === "Enter" && !event.shiftKey && !event.isComposing) { event.preventDefault(); start(); } }}
          />
        </div>
        <div class="cmp-toolbar">
          <span class="cmp-toolbar-lead shared-chat-own-note">You're only watching. This opens a new chat.</span>
          <div class="cmp-toolbar-end">
            <button type="submit" class="cmp-send" aria-label="Start your own chat" title="Start your own chat" aria-disabled={text().trim() ? "false" : "true"}><Icon name="arrow-up" size={16} /></button>
          </div>
        </div>
      </div>
    </form>
  );
}
