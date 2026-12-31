// An Intern: its conversation, with its panel beside it as a second card (crates/ui/src/shell/interns.rs).
import { createEffect, createMemo, createSignal, onSettled, Show } from "solid-js";
import { state } from "@/core/store";
import { narrowLayout, openChat, setSidebarVisible, setView, sidebarVisible, view } from "@/core/view";
import type { Intern } from "@/core/intern-types";
import { Composer } from "@/features/composer";
import { now } from "@/features/sidebar/util";
import { Transcript } from "@/features/transcript";
import { TopBar } from "@/features/workspace";
import { BottomTerminal } from "@/features/workspace/BottomTerminal";
import { workspace } from "@/features/workspace/store";
import { Seam } from "@/shell/Seam";
import { Icon } from "@/ui/Icon";
import { IconButton } from "@/ui/primitives";
import { CommandAlert } from "./Alert";
import { Avatar, avatarOf, moodOf } from "./Avatar";
import { hostedInterns } from "./cloud";
import { LeadPage } from "@/features/lead/Page";
import { CloudInternPage } from "./CloudIntern";
import { InternCost, InternPanel } from "./InternPanel";
import { showPage } from "./panel";
import { inspectorOpen, loadResources, openIntern, selectedIntern, setInspectorOpen, showPanel } from "./state";
import "./chat.css";
import "./interns.css";

const PANEL_DEFAULT = 408;
const PANEL_MIN = 300;
const CHAT_MIN = 300;
const GUTTER = 4;

/** In the hosted app an Intern's page is its cloud computer's; there this component shows the Intern itself. */
export function InternPage() {
  return <Show when={hostedInterns()} fallback={<LocalInternPage />}><CloudInternPage /></Show>;
}

function LocalInternPage() {
  // A thread restored with the tab opens beside the conversation, like any other way in.
  createEffect(() => {
    const id = view.selectedChatId;
    return id && selectedIntern()?.workers.some(w => w.chatId === id) ? id : null;
  }, id => { if (id) openChat(id); });
  // Its Intern is gone: back to the new-chat page.
  createEffect(() => view.route.kind === "interns" && state.internsReady && !selectedIntern(), gone => { if (gone) openChat(null); });
  createEffect(() => [selectedIntern()?.id, view.selectedChatId, view.rightPanel] as const, ([id, chatId, panel]) => {
    if (!id || !chatId) return;
    const url = workspace.changeRequests[chatId]?.changeRequest?.url;
    if (panel === "changes" || (panel === "pullRequest" && url)) {
      showPage(id, panel === "changes" ? { kind: "diff", chatId } : { kind: "pr", chatId, url: url! });
      showPanel();
    }
  });
  createEffect(() => {
    const z = selectedIntern();
    return z ? `${z.id}:${z.revision}:${z.activityRevision}:${state.epoch}` : "";
  }, () => {
    const z = selectedIntern();
    if (z) void loadResources(z);
  });
  return (
    <Show when={selectedIntern()} fallback={<div class="zp-empty">Loading Intern…</div>}>
      {intern => <Show when={intern().lead} fallback={<Split intern={intern()} />}><LeadPage /></Show>}
    </Show>
  );
}

function Split(props: { intern: Intern }) {
  let page!: HTMLDivElement;
  const [dragging, setDragging] = createSignal(false);
  const [room, setRoom] = createSignal(0);
  onSettled(() => {
    setRoom(page.clientWidth);
    const observer = new ResizeObserver(() => setRoom(page.clientWidth));
    observer.observe(page);
    return () => observer.disconnect();
  });
  const open = () => inspectorOpen() && !view.rightPanel;
  const max = () => Math.max(PANEL_MIN, room() - GUTTER - CHAT_MIN);
  const width = createMemo(() => Math.min(max(), Math.max(PANEL_MIN, view.preferences.internPanelWidth)));
  const resize = (to: number) => setView(draft => { draft.preferences.internPanelWidth = Math.round(Math.min(max(), Math.max(PANEL_MIN, to))); });
  // Its own conversations have no tabs or workspace tools; any other chat it owns keeps them.
  const own = () => view.selectedChatId === props.intern.coordinatorChatId || props.intern.previousCoordinatorChats.includes(view.selectedChatId ?? "");
  return (
    <div class="zp-page" ref={page} data-inspector={open() ? "true" : undefined} data-resizing={dragging() ? "true" : undefined}>
      <div class="zp-conversation" data-own={own() ? "true" : undefined}>
        <Show when={own()} fallback={
          <div class="zp-thread-bar">
            <button type="button" class="zp-back-pill" title={`Back to ${props.intern.config.name}`} onClick={() => openIntern(props.intern)}>
              <Avatar avatar={avatarOf(props.intern)} image={props.intern.config.avatarImage} size={24} mood={moodOf(props.intern, now())} />
              <strong>{props.intern.config.name}</strong><span>·&nbsp;Thread</span>
            </button>
            <TopBar />
          </div>
        }>
          <Header intern={props.intern} open={open()} />
        </Show>
        <CommandAlert />
        <div class="app-chat"><Transcript showTabs={false} /><Composer /></div>
        <BottomTerminal />
      </div>
      <Show when={open()}>
        <InternPanel intern={props.intern} width={width()} />
        <Show when={!narrowLayout()}>
          <Seam label="Resize Intern panel" value={width()} style={{ right: `${width() + GUTTER / 2 - 10}px`, top: "38px" }} onActive={setDragging}
            onDrag={x => resize(page.getBoundingClientRect().right - GUTTER / 2 - x)} onKey={delta => resize(width() - delta)} onReset={() => resize(PANEL_DEFAULT)} />
        </Show>
      </Show>
    </div>
  );
}

function Header(props: { intern: Intern; open: boolean }) {
  const toggle = () => (props.open ? setInspectorOpen(false) : showPanel());
  return (
    <header class="zp-context" aria-label="Conversation">
      <span class="zp-context-side">
        <Show when={!sidebarVisible() || narrowLayout()}>
          <IconButton icon="split-columns" label="Show sidebar" size="sm" iconSize={14} onClick={() => setSidebarVisible(true)} />
        </Show>
      </span>
      <button type="button" class="zp-context-name" aria-expanded={props.open ? "true" : "false"} aria-label={`${props.intern.config.name}, ${props.open ? "hide" : "show"} panel`} onClick={toggle}>
        <Avatar avatar={avatarOf(props.intern)} image={props.intern.config.avatarImage} size={22} mood={moodOf(props.intern, now())} />
        <strong>{props.intern.config.name}</strong>
        <Icon name={props.open ? "alt-arrow-up" : "alt-arrow-down"} size={12} class="zp-context-caret" />
      </button>
      <span class="zp-context-side" data-end="true">
        <Show when={!props.open}><InternCost intern={props.intern} /></Show>
      </span>
    </header>
  );
}
