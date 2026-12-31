// The lead's page: what waits for the person, and the conversation with it. Before it is started, what it does.
import { createMemo, createSignal, For, Show } from "solid-js";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import { state } from "@/core/store";
import { narrowLayout, setSidebarVisible, sidebarVisible } from "@/core/view";
import type { Intern } from "@/core/intern-types";
import type { LeadMode } from "@/core/lead-types";
import { Composer } from "@/features/composer";
import { CommandAlert } from "@/features/interns/Alert";
import { Avatar, avatarOf } from "@/features/interns/Avatar";
import { commandState } from "@/features/interns/state";
import { now } from "@/features/sidebar/util";
import { Transcript } from "@/features/transcript";
import { Icon } from "@/ui/Icon";
import { IconButton } from "@/ui/primitives";
import { Deck } from "./Deck";
import { MODES, modeLabel, waitingCases } from "./model";
import { LEAD_FACE, leadIntern, leadMood, startLead, tell } from "./state";
import "@/features/interns/chat.css";
import "@/features/interns/interns.css";
import "./lead.css";

export function LeadPage() {
  // It asks with cards, so it has only written something once the person talked to it.
  const talked = createMemo(() => !!state.transcript?.messages.some(entry => entry.role === "assistant" && entry.parts.some(part => part.kind === "text" && !!part.text.trim())));
  return (
    <div class="zp-page">
      <div class="zp-conversation" data-own="true">
        <Show when={leadIntern()} fallback={<Welcome />}>
          {intern => (
            <>
              <Header intern={intern()} />
              <CommandAlert />
              <div class="app-chat lead-body" data-talked={talked() ? "true" : undefined}>
                <Show when={talked()}><Transcript showTabs={false} /></Show>
                <Show when={!talked()}><Greeting intern={intern()} /></Show>
                <Show when={waitingCases(intern().lead).length}><Deck lead={intern().lead!} /></Show>
                <Composer />
              </div>
            </>
          )}
        </Show>
      </div>
    </div>
  );
}

function Header(props: { intern: Intern }) {
  const mode = () => props.intern.lead!.mode;
  return (
    <header class="zp-context" aria-label="Lead">
      <span class="zp-context-side"><Show when={!sidebarVisible() || narrowLayout()}><IconButton icon="split-columns" label="Show sidebar" size="sm" iconSize={14} onClick={() => setSidebarVisible(true)} /></Show></span>
      <DropdownMenu placement="bottom" gutter={8} modal={false}>
        <DropdownMenu.Trigger class="zp-context-name lead-name" aria-label={`Lead, ${modeLabel(mode())}. Change how it works`}>
          <Avatar avatar={avatarOf(props.intern)} size={22} mood={leadMood(props.intern, now())} />
          <strong>Lead</strong><span>{modeLabel(mode())}</span><Icon name="alt-arrow-down" size={12} />
        </DropdownMenu.Trigger>
        <DropdownMenu.Portal>
          <DropdownMenu.Content class="cmp-popover cmp-menu" style={{ width: "272px" }}>
            <DropdownMenu.RadioGroup value={mode()} onChange={value => tell({ kind: "setMode", mode: value as LeadMode })}>
              <For each={MODES}>
                {m => (
                  <DropdownMenu.RadioItem value={m.value} class="cmp-menu-row" data-tall="true" closeOnSelect>
                    <Icon name={m.icon} size={16} style={{ color: mode() === m.value ? "var(--text)" : "var(--text-muted)" }} />
                    <span class="cmp-menu-text"><span class="cmp-menu-title">{m.label}</span><span class="cmp-menu-desc">{m.note}</span></span>
                    <span class="cmp-menu-check"><DropdownMenu.ItemIndicator><Icon name="check" size={14} /></DropdownMenu.ItemIndicator></span>
                  </DropdownMenu.RadioItem>
                )}
              </For>
            </DropdownMenu.RadioGroup>
          </DropdownMenu.Content>
        </DropdownMenu.Portal>
      </DropdownMenu>
      <span class="zp-context-side" data-end="true" />
    </header>
  );
}

function Greeting(props: { intern: Intern }) {
  const off = () => props.intern.lead!.mode === "off";
  const waiting = () => waitingCases(props.intern.lead).length;
  return (
    <div class="lead-greeting">
      <Avatar avatar={avatarOf(props.intern)} size={64} mood={off() ? "resting" : "awake"} />
      <h2>{waiting() ? (waiting() === 1 ? "1 chat needs you" : `${waiting()} chats need you`) : off() ? "Lead is off" : "You're all caught up"}</h2>
      <Show when={!waiting()}><p>{off() ? "Your chats wait for you, as usual." : "When a chat needs you, it shows up here."}</p></Show>
    </div>
  );
}

function Welcome() {
  const [mode, setMode] = createSignal<LeadMode>("ask");
  return (
    <div class="lead-welcome">
      <Avatar avatar={LEAD_FACE} size={88} mood="awake" />
      <h1>Never leave a chat waiting</h1>
      <p>When one of your chats stops and needs an answer, Lead writes the reply you would.</p>
      <div class="lead-choice" role="radiogroup" aria-label="How it works">
        <For each={MODES.filter(m => m.value !== "off")}>
          {m => <button type="button" role="radio" aria-checked={mode() === m.value ? "true" : "false"} onClick={() => setMode(m.value)}><Icon name={m.icon} size={16} /><strong>{m.label}</strong><span>{m.note}</span></button>}
        </For>
      </div>
      <button type="button" class="lead-start" disabled={commandState.busy} onClick={() => void startLead(mode())}>{commandState.busy ? "Starting…" : "Start"}</button>
      <small>Reads your recent replies to learn how you answer. Runs on your own model.</small>
    </div>
  );
}
