// A cloud Intern in the hosted app: what its computer is doing while nothing can be opened yet, then its
// own page on that computer, in a frame like a cloud chat's.
import { narrowLayout, openChat, setSidebarVisible, sidebarVisible, view } from "@/core/view";
import { frameUrl } from "@/features/plugins-cloud/cloud/CloudTask";
import { PageBar } from "@/features/workspace/PageBar";
import { Button, IconButton } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, Show, untrack } from "solid-js";
import { Avatar, avatarOf } from "./Avatar";
import { cloudIntern, cloudInterns } from "./cloud";
import { cloudMood, computerLabel, type CloudIntern } from "./cloud-model";
import { RemoveIntern } from "./RemoveIntern";
import "./interns.css";
import "@/features/plugins-cloud/cloud/cloud-task.css";

const selected = () => (view.route.kind === "interns" ? cloudIntern(view.route.internId) : undefined);

export function CloudInternPage() {
  // Gone, here or on another device: back to the new-chat page.
  createEffect(() => cloudInterns.loaded && !selected(), gone => { if (gone) openChat(null); });
  return <Open />;
}

function Open() {
  const ready = () => { const row = selected(); return !!row?.intern.coordinatorChatId && row.status !== "failed"; };
  // Its chat can change while open (a fresh conversation); the page inside follows that itself, so the frame
  // reloads only for another computer.
  const computer = createMemo(() => (ready() ? selected()!.workspaceId : null));
  const src = createMemo(() => { const workspace = computer(); return workspace ? frameUrl(workspace, untrack(() => selected()?.intern.coordinatorChatId ?? null)) : null; });
  return (
    <div class="ct">
      <Show when={src()} fallback={<><PageBar /><Show when={selected()} fallback={<div class="zp-empty">Loading Intern…</div>}>{row => <Waiting row={row()} />}</Show></>}>
        {url => (
          <>
            <Show when={!sidebarVisible() || narrowLayout()}>
              <header class="ws-topbar" aria-label="Page"><IconButton icon="split-columns" label="Show sidebar" size="sm" iconSize={14} onClick={() => setSidebarVisible(true)} /></header>
            </Show>
            {/* The frame styles keep a page hidden until it is both the one shown and loaded. */}
            <div class="ct-frames">
              <div class="zp-empty zp-frame-wait" role="status">Opening {selected()?.intern.config.name ?? "Intern"}…</div>
              <iframe class="ct-frame" title={selected()?.intern.config.name ?? "Intern"} src={url()} data-shown="" onLoad={event => { event.currentTarget.dataset.loaded = ""; }} />
            </div>
          </>
        )}
      </Show>
    </div>
  );
}

function Waiting(props: { row: CloudIntern }) {
  const [confirm, setConfirm] = createSignal(false);
  const failed = () => props.row.status === "failed";
  return (
    <div class="zp-waiting">
      <Avatar avatar={avatarOf(props.row.intern)} image={props.row.intern.config.avatarImage} size={56} mood={cloudMood(props.row)} />
      <h1>{props.row.intern.config.name}</h1>
      <p class="zp-waiting-status" role={failed() ? "alert" : "status"} data-danger={failed() ? "true" : undefined}>
        {computerLabel(props.row.status)}
      </p>
      <Show when={props.row.intern.config.purpose.trim()}><p class="zp-muted">{props.row.intern.config.purpose}</p></Show>
      <Button size="sm" onClick={() => setConfirm(true)}>Delete Intern</Button>
      <Show when={confirm()}><RemoveIntern intern={props.row.intern} kind="delete" onClose={() => setConfirm(false)} /></Show>
    </div>
  );
}
