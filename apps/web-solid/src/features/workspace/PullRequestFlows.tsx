// The stack section, the merge queue row and list, and the dialog that starts a pull request on
// top. The engine does the work; these show its state and send requests.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { RpcError } from "@/core/rpc";
import { state } from "@/core/store";
import { openChat } from "@/core/view";
import { Icon } from "@/ui/Icon";
import { TerminalSpinner } from "@/ui/loaders";
import { Button, Dialog, Menu, TextField, toast, type MenuItem } from "@/ui/primitives";
import { type Accessor, createEffect, createMemo, createSignal, For, Show, untrack } from "solid-js";
import { PrStateIcon, SectionHead } from "./parts";
import { afterRestack, CAPABILITY, finished, queueStatus, restackFor, stackActions, stackKey, stackNote, stackRows, type MergeQueueEntry, type PullRequestFlows, type PullRequestStack, type RowStatus } from "./pull-request-flows";
import { errorText, liveSubscribe, openPanel, openPullRequest, type Target } from "./store";

export type MergeMethod = "squash" | "merge" | "rebase";
export const MERGE_METHODS: { value: MergeMethod; label: string }[] = [
  { value: "squash", label: "Squash and merge" },
  { value: "merge", label: "Create a merge commit" },
  { value: "rebase", label: "Rebase and merge" },
];

const params = (target: Target, extra: Record<string, unknown>) => ({ ...extra, chatId: target.chatId || undefined, targetDeviceId: target.deviceId });

/** What the engine hosting `target` is doing across pull requests; null until it answers, or when it is too old to. */
export function createFlows(target: () => Target): Accessor<PullRequestFlows | null> {
  const [flows, setFlows] = createSignal<PullRequestFlows | null>(null);
  const source = createMemo(() => [target().deviceId, state.connection.kind === "connected" && !!state.devices[target().deviceId ?? state.localDeviceId ?? ""]?.capabilities?.includes(CAPABILITY), state.epoch] as const, { equals: (a, b) => a.every((value, ix) => value === b[ix]) });
  createEffect(source, ([targetDeviceId, live]) => {
    setFlows(null);
    if (!live) return;
    const sub = liveSubscribe<PullRequestFlows>(M.WATCH_PULL_REQUEST_FLOWS, { targetDeviceId }, setFlows, () => setFlows(null));
    return () => sub.cancel();
  });
  return flows;
}

/** Another pull request of the stack can change without this one hearing of it. */
const STACK_REFRESH_MS = 2 * 60_000;

/** One pull request's stack, read again when `version` or the work on it changes, or the window comes back. */
export function createStack(target: () => Target, url: () => string, version: () => unknown, flows: Accessor<PullRequestFlows | null>): Accessor<PullRequestStack | null> {
  const [stack, setStack] = createSignal<PullRequestStack | null>(null);
  let seq = 0, settled: string | undefined;
  // By value: a frame that changes nothing here must not drop the read under way.
  const due = createMemo(() => { const value = flows(), at = version(); return value && at ? JSON.stringify([at, stackKey(value, url(), stack()), url()]) : null; });
  createEffect(() => [due(), url()] as const, ([ready, link]) => {
    if (!ready) return;
    const shown = untrack(stack), ended = untrack(() => restackFor(flows()!, link, shown));
    if (ended?.state === "done" && ended.id !== settled) {
      settled = ended.id;
      if (shown) setStack(afterRestack(shown, ended));
    }
    const read = () => {
      const id = ++seq;
      // The section is an addition to the pull request: without it the rest still reads.
      rpc.call<PullRequestStack>(M.GET_PULL_REQUEST_STACK, params(target(), { url: link })).then((value) => { if (id === seq) setStack(value); }, () => {});
    };
    // One that isn't stacked stays as it was read; a read that failed is tried again.
    const again = () => { if (document.visibilityState === "visible" && untrack(stack)?.entries.length !== 1) read(); };
    read();
    const timer = setInterval(again, STACK_REFRESH_MS);
    document.addEventListener("visibilitychange", again);
    return () => { seq++; clearInterval(timer); document.removeEventListener("visibilitychange", again); };
  });
  return stack;
}

/** Sends one request at a time and keeps what went wrong for the pane's banner. */
export function createFlowRequest(target: () => Target, onError: (message: string | null, uncertain?: boolean) => void) {
  const [busy, setBusy] = createSignal(false);
  const send = async <T,>(method: string, extra: Record<string, unknown>): Promise<T | null> => {
    if (busy()) return null;
    setBusy(true);
    onError(null);
    try {
      return await rpc.call<T>(method, params(target(), extra));
    } catch (e) {
      const uncertain = e instanceof RpcError && e.outcomeUnknown;
      onError(uncertain ? "The connection dropped. This shows what happened once it returns." : errorText(e), uncertain);
      return null;
    } finally {
      setBusy(false);
    }
  };
  return { busy, send };
}
export type FlowRequest = ReturnType<typeof createFlowRequest>;

/** "Merge when ready" for the merge menu, the way the repository merges. GitHub's own queue picks the method itself. */
export function queueItem(stack: PullRequestStack, add: (method: MergeMethod) => void): MenuItem {
  return { label: stack.mergeService === "github" ? "Add to GitHub's merge queue" : "Merge when ready", onSelect: () => add(stack.mergeMethod ?? "squash") };
}

function Status(props: { status: RowStatus }) {
  return (
    <span class="ws-flow-status" data-tone={props.status.tone} title={props.status.detail}>
      <Show when={props.status.tone === "running"}><TerminalSpinner size={12} label={props.status.label} /></Show>
      {props.status.label}
    </span>
  );
}

export function StackSection(props: { target: Target; url: string; stack: PullRequestStack; flows: PullRequestFlows; request: FlowRequest }) {
  const [open, setOpen] = createSignal(true);
  const rows = () => stackRows(props.stack, props.flows, props.url);
  const actions = () => stackActions(props.stack, props.flows, props.url);
  const note = () => stackNote(props.stack, props.flows, props.url);
  const merge = (method: MergeMethod) => void props.request.send(M.MERGE_PULL_REQUEST_STACK, { url: props.url, method });
  const stop = () => { const merge = actions().merge; return merge?.kind === "stop" ? merge : undefined; };
  const off = () => { const merge = actions().merge; return props.request.busy() || merge?.kind === "off"; };
  const why = () => { const merge = actions().merge; return merge?.kind === "off" ? merge.why : hint; };
  const hint = "Merge every pull request from the bottom up, each once its checks pass";
  return (
    <section class="ws-pr-section ws-stack-section" aria-label="Stack">
      <SectionHead label="Stack" count={rows().length} open={open()} onToggle={() => setOpen(!open())}>
        <Show when={actions().restack}>
          <Button size="sm" variant="ghost" icon="refresh" title={actions().restack} disabled={props.request.busy()} onClick={() => void props.request.send(M.RESTACK_PULL_REQUESTS, { url: props.url })}>Restack</Button>
        </Show>
        <Show when={actions().merge && !stop()}>
          <Show when={props.stack.mergeService !== "github"} fallback={<Button size="sm" variant="ghost" icon="git-merge" title={why()} disabled={off()} onClick={() => merge("squash")}>Merge stack</Button>}>
            <Menu
              placement="bottom-end"
              trigger={(p) => (
                <button {...p} type="button" class="btn" data-variant="ghost" data-size="sm" title={why()} disabled={off()}>
                  <Icon name="git-merge" size={14} />
                  Merge stack
                  <Icon name="alt-arrow-down" size={12} />
                </button>
              )}
              items={MERGE_METHODS.map((m) => ({ label: m.label, onSelect: () => merge(m.value) }))}
            />
          </Show>
        </Show>
        <Show when={stop()}>
          {(value) => <Button size="sm" variant="ghost" disabled={props.request.busy() || !value().url} onClick={() => void props.request.send(M.REMOVE_FROM_MERGE_QUEUE, { url: value().url })}>Stop merging</Button>}
        </Show>
      </SectionHead>
      <Show when={open()}>
        <div class="ws-stack" role="list" aria-label="Pull requests in this stack, top first">
          <For each={rows()} keyed={(row) => row.url}>
            {(row) => (
              <div role="listitem">
                <button type="button" class="ws-stack-row" aria-current={row().url === props.url ? "true" : undefined} title={row().branch ? `${row().title}\n${row().branch}` : row().title} onClick={() => row().url !== props.url && openPullRequest(props.target.chatId, row().url)}>
                  <PrStateIcon state={row().state} draft={row().isDraft} />
                  <span class="ws-linked-pr-number">#{row().number}</span>
                  <span class="ws-linked-pr-title">{row().title}</span>
                  <Show when={row().status}>{(status) => <Status status={status()} />}</Show>
                </button>
              </div>
            )}
          </For>
          <div class="ws-stack-row ws-stack-base" role="listitem">
            <span class="ws-check-mark"><span class="ws-stack-dot" /></span>
            <span class="ws-truncate">{props.stack.base}</span>
          </div>
        </div>
      </Show>
      <Show when={note()}>
        {(value) => (
          <div class="ws-flow-note" data-tone={value().tone} role={value().tone === "danger" ? "alert" : "status"}>
            <span class="ws-grow">{value().text}</span>
            <Show when={value().chatId && value().chatId !== props.target.chatId && state.chats[value().chatId!]}>
              <Button size="sm" variant="ghost" onClick={() => openChat(value().chatId!)}>Open chat</Button>
            </Show>
            <Show when={value().clear}>
              {(url) => <Button size="sm" variant="ghost" disabled={props.request.busy()} onClick={() => void props.request.send(M.REMOVE_FROM_MERGE_QUEUE, { url: url() })}>Clear</Button>}
            </Show>
          </div>
        )}
      </Show>
    </section>
  );
}

/** Where the pull request is in the queue, for the detail's properties. */
export function QueueRow(props: { entry: MergeQueueEntry; request: FlowRequest }) {
  const detail = () => props.entry.reason ?? (props.entry.service === "github" ? "GitHub's merge queue" : null);
  return (
    <>
      <Status status={queueStatus(props.entry)} />
      <Show when={detail()}>
        {(text) => <><span class="ws-faint">·</span><span class="ws-muted ws-truncate" title={text()}>{text()}</span></>}
      </Show>
      {/* A stack has its own way to stop. */}
      <Show when={!props.entry.stack}><Remove entry={props.entry} request={props.request} /></Show>
    </>
  );
}

function Remove(props: { entry: MergeQueueEntry; request: FlowRequest; filled?: boolean }) {
  return (
    <Show when={props.entry.state !== "merging"}>
      <Button size="sm" variant={props.filled ? "default" : "ghost"} title={finished(props.entry) ? undefined : `Remove #${props.entry.number} from the merge queue`} disabled={props.request.busy()} onClick={() => void props.request.send(M.REMOVE_FROM_MERGE_QUEUE, { url: props.entry.url })}>
        {finished(props.entry) ? "Clear" : "Remove"}
      </Button>
    </Show>
  );
}

/** What is waiting to merge, as the first group of the board. */
export function QueueList(props: { target: Target; rows: MergeQueueEntry[]; onOpen: (url: string) => void }) {
  const [open, setOpen] = createSignal(true);
  const [error, setError] = createSignal<string | null>(null);
  const request = createFlowRequest(() => props.target, setError);
  const label = () => (props.rows[0]!.service === "github" ? "GitHub's merge queue" : "Merge queue");
  return (
    <Show when={props.rows.length}>
      <section class="pr-group" aria-label={label()}>
        <button type="button" class="pr-group-head" aria-expanded={open() ? "true" : "false"} onClick={() => setOpen(!open())}>
          <Icon name="alt-arrow-right" size={14} /><span>{label()}</span><span class="pr-group-count">{props.rows.length}</span>
        </button>
        <Show when={open()}>
          <div class="pr-card" role="list" aria-label={`${label()} pull requests`}>
            <For each={props.rows} keyed={(entry) => entry.url}>
              {(entry) => (
                <div class="pr-queue-row" role="listitem">
                  <button type="button" class="pr-row" onClick={() => props.onOpen(entry().url)}>
                    <span class="pr-row-line"><span class="pr-queue-place">{entry().position ?? ""}</span><span class="pr-row-title">{entry().title}</span></span>
                    <span class="pr-row-line pr-row-meta">
                      <span>#{entry().number}</span>
                      <Status status={queueStatus({ ...entry(), position: undefined })} />
                      <Show when={entry().reason}>{(text) => <span class="pr-row-status" title={text()}>· {text()}</span>}</Show>
                    </span>
                  </button>
                  <Remove entry={entry()} request={request} filled />
                </div>
              )}
            </For>
          </div>
        </Show>
        <Show when={error()}>{(text) => <div class="ws-flow-note" data-tone="danger" role="alert">{text()}</div>}</Show>
      </section>
    </Show>
  );
}

/** The menu a dialog opened from closes after it and hands focus back, so take focus once it is gone. */
function focusAfterMenu(input: HTMLInputElement) {
  requestAnimationFrame(() => (document.querySelector(".menu") ? focusAfterMenu(input) : setTimeout(() => input.focus())));
}

/** Asks only for the title: the branch, worktree, draft pull request and chat follow from it. */
export function StartOnTop(props: { target: Target; url: string; number: number; branch: string; onClose: () => void }) {
  const [title, setTitle] = createSignal("");
  const [error, setError] = createSignal<string | null>(null);
  /** GitHub didn't open it, but its branch and chat are there: starting again would make a second of each. */
  const [refused, setRefused] = createSignal<{ chatId: string; refused?: string } | null>(null);
  /** The connection dropped, so it may have started: again would make a second. */
  const [unsure, setUnsure] = createSignal(false);
  const request = createFlowRequest(() => props.target, (message, uncertain) => {
    setUnsure(!!uncertain);
    setError(uncertain ? "The connection dropped, so this may have started. Look for its chat before starting it again." : message);
  });
  const submit = (event: Event) => {
    event.preventDefault();
    if (!title().trim() || unsure()) return;
    void request.send<{ chatId: string; url?: string; refused?: string }>(M.START_STACKED_PULL_REQUEST, { url: props.url, title: title().trim() }).then((started) => {
      if (!started) return;
      if (!started.url) { setRefused(started); return; }
      props.onClose();
      toast("Draft pull request opened");
      openChat(started.chatId);
      openPullRequest(started.chatId, started.url);
      openPanel("pullRequest");
    });
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => !open && !request.busy() && props.onClose()}
      title={`Start a pull request on top of #${props.number}`}
      description={refused() ? undefined : `Creates a branch and worktree from ${props.branch}, opens a draft pull request into it, and starts a chat there.`}
      footer={
        <>
          <Button variant="ghost" disabled={request.busy()} onClick={() => props.onClose()}>{refused() || unsure() ? "Close" : "Cancel"}</Button>
          <Show when={refused()} fallback={<Button variant="primary" type="submit" form="ws-stack-start" disabled={!title().trim() || request.busy() || unsure()}>{request.busy() ? "Starting…" : "Start"}</Button>}>
            {(value) => <Button variant="primary" onClick={() => { const chatId = value().chatId; props.onClose(); openChat(chatId); }}>Open chat</Button>}
          </Show>
        </>
      }
    >
      <Show when={refused()} fallback={
        <form id="ws-stack-start" class="ws-stack-start" onSubmit={submit}>
          <TextField aria-label="Title" placeholder="Title" value={title()} onInput={(e) => setTitle(e.currentTarget.value)} ref={(input: HTMLInputElement) => { focusAfterMenu(input); }} />
          <Show when={error()}><div class="ws-danger ws-small" role="alert">{error()}</div></Show>
        </form>
      }>
        {(value) => <div class="ws-danger ws-small" role="alert">GitHub didn't open the pull request: {value().refused?.replace(/\.$/, "")}. Its branch is pushed and has its own chat.</div>}
      </Show>
    </Dialog>
  );
}
