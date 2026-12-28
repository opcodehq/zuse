// A cloud chat opened from the hosted sidebar: the regular chat view of its workspace, in a frame that runs the
// same app against that workspace (#cloud=) with its own sidebar hidden.
import { hostedBrowser } from "@/core/auth";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { navigate, view } from "@/core/view";
import { TrayPill } from "@/features/composer/Tray";
import { removeFailedUpload } from "@/features/composer/cloud";
import { preparationIssue, preparationProgress, RECOVERY, rejectedStart } from "@/features/composer/cloudPreparation";
import { launchUpload, retryUpload } from "@/features/composer/launchUploads";
import { FRAME_PARAM } from "@/features/connection/multi/model";
import { closeFrame, openFrame, showFrame } from "@/features/connection/page-link";
import { savedChatParams } from "@/features/connection/saved-chat";
import { GlyphSpinner } from "@/ui/loaders";
import { createEffect, createMemo, createSignal, For, onCleanup, onSettled, Show, untrack } from "solid-js";
import { owner, ownerKey } from "../account";
import { frameChat } from "./task-frame";
import { History } from "./History";
import { followFrameRequests } from "./pages";
import { viewOnlyNote } from "./chat-sharing";
import { ChatShare } from "./ChatShare";
import { cloud, openHistory } from "./state";
import { NOT_STARTED, recheck, retryStart, task } from "./taskStatus";
import "./cloud-task.css";

const frameName = (workspaceId: string) => `task-${workspaceId}`;
/** The frame restores its selected chat from tab storage, so it opens on this workspace's conversation. */
export function frameUrl(workspaceId: string, chatId: string | null) {
  const account = owner();
  if (!account) return null;
  const frame = frameName(workspaceId);
  if (chatId) {
    try { sessionStorage.setItem(`zuse.web.tab.v1:computer:${frame}`, JSON.stringify({ selectedChatId: chatId, draftProjectPath: null, rightPanel: null })); } catch { /* The frame opens on its landing instead. */ }
  }
  const url = new URL(location.pathname, location.origin);
  url.searchParams.set(FRAME_PARAM, frame);
  // The chat id can arrive after the chat starts; it changes the address so the frame reopens on it.
  if (chatId) url.searchParams.set("task-chat", chatId);
  url.hash = `cloud=${encodeURIComponent(JSON.stringify({ workspaceId, accountId: account.accountId, organizationId: account.organizationId }))}`;
  return url.toString();
}

/** The first message's files on their way to the computer, and a computer that never came up. One that starts or wakes says nothing. */
function Starting(props: { workspaceId: string }) {
  const upload = () => launchUpload(props.workspaceId);
  return <>
    <Show when={upload()}>{item => (
      <TrayPill
        role={item().state === "failed" ? "alert" : "status"} tone={item().state === "failed" ? "danger" : undefined} icon="alert-circle"
        iconElement={item().state === "failed" ? undefined : <GlyphSpinner box={14} cell={1.5} decorative />} title={item().title} subtitle={item().state === "failed" ? undefined : item().detail}
      >
        <Show when={item().state === "failed"}>
          <button type="button" class="cmp-text-action" onClick={() => retryUpload(props.workspaceId)}>Retry</button>
          <button type="button" class="cmp-text-action" onClick={() => removeFailedUpload(props.workspaceId)}>Remove</button>
        </Show>
      </TrayPill>
    )}</Show>
    <Show when={task.late && task.workspaceId === props.workspaceId}>
      <TrayPill role="alert" tone="warning" icon="alert-circle" title={NOT_STARTED}><button type="button" class="cmp-text-action" onClick={recheck}>Retry</button></TrayPill>
    </Show>
  </>;
}

const STEP_STATE = { pending: "Waiting", running: "In progress", completed: "Done", failed: "Needs attention" };
/** Why the computer can't run this chat, and the one place that can change it. */
function Stopped(props: { workspaceId: string; state?: string; statusCode?: string; sessionId: string | null }) {
  const status = () => (task.workspaceId === props.workspaceId ? task.status : null);
  const issue = () => preparationIssue(status()?.statusCode ?? props.statusCode);
  const recovery = () => (issue() ? RECOVERY[issue()!.recovery] : null);
  const steps = () => (status()?.state === "failed" ? preparationProgress(status()!).steps.filter(step => step.state !== "pending") : []);
  const operation = () => status() && rejectedStart(status()!);
  return (
    <div class="ct-ended">
      <Show when={issue()} fallback={<p>This chat's cloud computer {props.state === "blocked" ? "is blocked" : "stopped"}. Its saved history is still available.</p>}>
        {item => <><h2>{item().title}</h2><p>{item().detail}</p></>}
      </Show>
      <Show when={steps().length > 1}><ul class="ct-steps"><For each={steps()}>{step => <li data-state={step.state}><span>{step.title}</span><span>{STEP_STATE[step.state]}</span></li>}</For></ul></Show>
      <Show when={task.workspaceId === props.workspaceId && task.error}><p class="ct-error" role="alert">{task.error}</p></Show>
      <div class="ct-actions">
        <Show when={operation()}><button type="button" class="ct-link" disabled={task.retrying} onClick={() => void retryStart()}>{task.retrying ? "Retrying original start…" : "Retry original start"}</button></Show>
        <Show when={recovery()}>{action => <button type="button" class="ct-link" onClick={() => navigate({ kind: "settings", section: hostedBrowser() ? action().section : "cloud" })}>{action().label}</button>}</Show>
        <button type="button" class="ct-link" onClick={() => void openHistory(props.workspaceId, props.sessionId)}>View history</button>
      </div>
    </div>
  );
}

/** One chat's own page. It lives as long as it is kept, so its place, its draft and its messages are there on return. */
function ChatFrame(props: { workspaceId: string; shown: boolean; onFrame: (frame: HTMLIFrameElement) => void }) {
  const row = createMemo(() => cloud.workspaces.rows.find(item => item.workspaceId === props.workspaceId) ?? null);
  const chat = createMemo(() => frameChat(row()));
  // The list may still be on its way; its answer names the chat, and a frame opened without the name would open twice.
  const known = createMemo<boolean>(before => !!before || !!chat() || (cloud.workspaces.loaded && !cloud.workspaces.loading));
  const src = createMemo(() => (known() ? frameUrl(props.workspaceId, chat()) : null));
  // eslint-disable-next-line solid/reactivity -- a frame's workspace never changes
  const name = frameName(props.workspaceId);
  createEffect(src, url => {
    const who = owner();
    const id = untrack(chat);
    if (url && who && id) openFrame(name, () => rpc.call(M.CLOUD_HISTORY, savedChatParams({ workspaceId: props.workspaceId, ...who }, id)));
  });
  onCleanup(() => closeFrame(name));
  return (
    <Show when={src()}>
      {url => <iframe ref={props.onFrame} class="ct-frame" title="Cloud chat" src={url()} data-shown={props.shown ? "" : undefined} aria-hidden={props.shown ? undefined : "true"} onLoad={event => { event.currentTarget.dataset.loaded = ""; }} />}
    </Show>
  );
}

/** How many chats stay open; the one left longest ago closes first. */
const KEPT = 4;
export function CloudTask() {
  const frames = new Map<string, HTMLIFrameElement>();
  const shown = createMemo(() => (view.route.kind === "cloudTask" ? view.route.workspaceId : null));
  onSettled(() => followFrameRequests(() => frames.get(untrack(shown) ?? "")));
  // The chat on screen, and under another page the one that was: nothing below it changes on the way out.
  const workspaceId = createMemo<string>(before => shown() ?? before ?? "");
  const row = createMemo(() => cloud.workspaces.rows.find(item => item.workspaceId === workspaceId()) ?? null);
  const ended = createMemo(() => !!row() && ["failed", "blocked", "deleting", "deleted"].includes(row()!.state));
  const history = () => cloud.history.workspaceId === workspaceId();
  // In the order they opened: moving a frame in the page would load it again.
  const [kept, setKept] = createSignal<string[]>([]);
  let recent: string[] = [];
  createEffect(() => [shown(), ended(), ownerKey(owner())] as const, ([id, over, who], before) => {
    // Another workspace's chats are not reachable from this one.
    if (before && before[2] !== who) recent = [];
    if (id) recent = [...(over ? [] : [id]), ...recent.filter(item => item !== id)].slice(0, KEPT);
    showFrame(id && !over ? frameName(id) : null);
    setKept(list => {
      const next = [...list.filter(item => recent.includes(item)), ...recent.filter(item => !list.includes(item))];
      for (const item of list) if (!next.includes(item)) frames.delete(item);
      return next;
    });
  });
  onCleanup(() => showFrame(null));
  return (
    <div class="ct" data-away={shown() ? undefined : ""} aria-hidden={shown() ? undefined : "true"}>
      <Show when={!history() && !ended()}>
        <div class="ct-strip">
          <div class="ct-strip-notes">
            <Show when={viewOnlyNote(row()?.sharing)}>{note => <TrayPill icon="eye" title={note()} />}</Show>
            <Starting workspaceId={workspaceId()} />
          </div>
          <Show when={owner()?.organizationId && row()?.chatId}><ChatShare workspaceId={workspaceId()} chatId={row()!.chatId} shared={(row()!.sharing as Record<string, unknown> | undefined)?.shared === true} /></Show>
        </div>
      </Show>
      <Show when={history()}><History /></Show>
      <Show when={!history() && ended()}><Stopped workspaceId={workspaceId()} state={row()?.state} statusCode={row()?.statusCode} sessionId={row()?.initialSessionId || null} /></Show>
      <div class="ct-frames" data-under={history() || ended() ? "" : undefined}>
        <For each={kept()}>{id => <ChatFrame workspaceId={id} shown={id === shown()} onFrame={frame => { frames.set(id, frame); }} />}</For>
      </div>
    </div>
  );
}
