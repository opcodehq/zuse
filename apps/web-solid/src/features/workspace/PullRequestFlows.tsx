// The stack section, the merge queue row and list, and the dialog that starts a pull request on
// top. The engine does the work; these show its state and send requests.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { RpcError } from "@/core/rpc";
import { state } from "@/core/store";
import { openChat } from "@/core/view";
import { Icon } from "@/ui/Icon";
import { TerminalSpinner } from "@/ui/loaders";
import { Button, Dialog, IconButton, Menu, TextField, toast, type MenuItem } from "@/ui/primitives";
import { type Accessor, createEffect, createMemo, createSignal, For, Show, untrack } from "solid-js";
import { PrStateIcon } from "./parts";
import { afterRestack, finished, queued, queueStatus, repositoryQueue, restackFor, serviceName, stackActions, stackKey, stackNote, stackRows, type MergeQueueEntry, type MergeService, type PullRequestFlows, type PullRequestStack, type RowStatus } from "./pull-request-flows";
import { errorText, liveSubscribe, openPanel, openPullRequest, type Target } from "./store";

export type MergeMethod = "squash" | "merge" | "rebase";
export const MERGE_METHODS: { value: MergeMethod; label: string }[] = [
  { value: "squash", label: "Squash and merge" },
  { value: "merge", label: "Create a merge commit" },
  { value: "rebase", label: "Rebase and merge" },
];

const params = (target: Target, extra: Record<string, unknown>) => ({ ...extra, chatId: target.chatId || undefined, targetDeviceId: target.deviceId });

/** What the engine hosting `target` is doing across pull requests; null until it answers. */
export function createFlows(target: () => Target): Accessor<PullRequestFlows | null> {
  const [flows, setFlows] = createSignal<PullRequestFlows | null>(null);
  const source = createMemo(() => [target().deviceId, state.connection.kind === "connected", state.epoch] as const, { equals: (a, b) => a.every((value, ix) => value === b[ix]) });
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
    const again = () => { if (document.visibilityState === "visible" && (untrack(stack)?.entries.length ?? 0) > 1) read(); };
    read();
    const timer = setInterval(again, STACK_REFRESH_MS);
    document.addEventListener("visibilitychange", again);
    return () => { seq++; clearInterval(timer); document.removeEventListener("visibilitychange", again); };
  });
  return stack;
}

/** Sends one request at a time and keeps what went wrong for the pane's banner. */
export function createFlowRequest(target: () => Target, onError: (message: string | null) => void) {
  const [busy, setBusy] = createSignal(false);
  const send = async <T,>(method: string, extra: Record<string, unknown>): Promise<T | null> => {
    if (busy()) return null;
    setBusy(true);
    onError(null);
    try {
      return await rpc.call<T>(method, params(target(), extra));
    } catch (e) {
      onError(e instanceof RpcError && e.outcomeUnknown ? "The connection dropped. This shows what happened once it returns." : errorText(e));
      return null;
    } finally {
      setBusy(false);
    }
  };
  return { busy, send };
}
export type FlowRequest = ReturnType<typeof createFlowRequest>;

/** "Merge when ready" for the merge menu. GitHub's own queue picks the method itself. */
export function queueItems(service: MergeService, add: (method: MergeMethod) => void): MenuItem[] {
  if (service === "github") return [{ label: "Add to GitHub's merge queue", icon: "clock-circle", onSelect: () => add("squash") }];
  return MERGE_METHODS.map((m) => ({ label: `Merge when ready: ${m.label.toLowerCase()}`, icon: "clock-circle", onSelect: () => add(m.value) }));
}

function Status(props: { status: RowStatus }) {
  return (
    <span class="ws-flow-status" data-tone={props.status.tone} title={props.status.detail}>
      <Show when={props.status.tone === "running"}><TerminalSpinner size={12} label={props.status.label} /></Show>
      {props.status.label}
    </span>
  );
}

export function StackSection(props: { target: Target; url: string; stack: PullRequestStack; flows: PullRequestFlows; request: FlowRequest; onStart: () => void }) {
  const rows = () => stackRows(props.stack, props.flows, props.url);
  const actions = () => stackActions(props.stack, props.flows, props.url);
  const note = () => stackNote(props.stack, props.flows, props.url);
  return (
    <section class="ws-pr-section" aria-label="Stack">
      <div class="ws-pr-section-head">
        <span class="ws-section-label ws-stack-label">Stack <span class="ws-faint ws-count">{rows().length}</span></span>
        <div class="ws-grow" />
        <Show when={actions().restack}>
          <Button size="sm" variant="ghost" icon="refresh" disabled={props.request.busy()} onClick={() => void props.request.send(M.RESTACK_PULL_REQUESTS, { url: props.url })}>Restack</Button>
        </Show>
        <Show when={actions().merge}>
          <Menu
            placement="bottom-end"
            trigger={(p) => (
              <button {...p} type="button" class="btn" data-variant="ghost" data-size="sm" title={actions().blocked ?? "Merge every pull request from the bottom up, each once its checks pass"} disabled={props.request.busy() || !!actions().blocked}>
                <Icon name="git-merge" size={14} />
                Merge stack
                <Icon name="alt-arrow-down" size={12} />
              </button>
            )}
            items={MERGE_METHODS.map((m) => ({ label: m.label, onSelect: () => void props.request.send(M.MERGE_PULL_REQUEST_STACK, { url: props.url, method: m.value }) }))}
          />
        </Show>
        <IconButton icon="plus" label="Start a pull request on top" size="sm" iconSize={14} disabled={props.request.busy()} onClick={() => props.onStart()} />
      </div>
      <div class="ws-stack" role="list" aria-label="Pull requests in this stack, top first">
        <For each={rows()} keyed={(row) => row.url}>
          {(row) => (
            <div role="listitem">
              <button type="button" class="ws-stack-row" aria-current={row().url === props.url ? "true" : undefined} title={row().branch || undefined} onClick={() => row().url !== props.url && openPullRequest(props.target.chatId, row().url)}>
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
      <Show when={note()}>
        {(value) => (
          <div class="ws-flow-note" data-tone={value().tone} role={value().tone === "danger" ? "alert" : "status"}>
            <span class="ws-grow">{value().text}</span>
            <Show when={value().chatId && value().chatId !== props.target.chatId && state.chats[value().chatId!]}>
              <Button size="sm" variant="ghost" onClick={() => openChat(value().chatId!)}>Open chat</Button>
            </Show>
          </div>
        )}
      </Show>
    </section>
  );
}

/** Where the pull request is in the queue, for the detail's properties. */
export function QueueRow(props: { entry: MergeQueueEntry; request: FlowRequest }) {
  const status = () => queueStatus(props.entry);
  return (
    <>
      <Status status={status()} />
      <span class="ws-faint ws-truncate" title={props.entry.reason}>{props.entry.reason ?? `· ${serviceName(props.entry.service)}`}</span>
      <div class="ws-grow" />
      <Remove entry={props.entry} request={props.request} />
    </>
  );
}

function Remove(props: { entry: MergeQueueEntry; request: FlowRequest }) {
  return (
    <Show when={props.entry.state !== "merging"}>
      <IconButton
        icon="close"
        label={finished(props.entry) ? "Clear from the list" : `Remove #${props.entry.number} from the merge queue`}
        size="sm"
        iconSize={12}
        disabled={props.request.busy()}
        onClick={() => void props.request.send(M.REMOVE_FROM_MERGE_QUEUE, { url: props.entry.url })}
      />
    </Show>
  );
}

/** The repository's queue, above its pull requests. */
export function QueueList(props: { target: Target; repository: string; flows: PullRequestFlows; onOpen: (url: string) => void }) {
  const [error, setError] = createSignal<string | null>(null);
  const request = createFlowRequest(() => props.target, setError);
  const rows = () => repositoryQueue(props.flows, props.repository);
  return (
    <Show when={rows().length}>
      <section class="ws-queue" aria-label="Merge queue">
        <div class="ws-section-label ws-queue-label">{rows()[0]!.service === "github" ? "GitHub's merge queue" : "Merge queue"}</div>
        <div role="list">
          <For each={rows()} keyed={(entry) => entry.url}>
            {(entry) => (
              <div class="ws-queue-item" role="listitem" data-finished={finished(entry()) ? "" : undefined}>
                <button type="button" class="ws-pr-row" onClick={() => props.onOpen(entry().url)}>
                  <span class="ws-queue-place">{entry().position ?? ""}</span>
                  <div class="ws-pr-row-main">
                    <div class="ws-pr-row-title"><span class="ws-truncate">{entry().title}</span></div>
                    <div class="ws-faint ws-small ws-truncate" title={entry().reason}>#{entry().number}{entry().reason ? ` · ${entry().reason}` : ""}</div>
                  </div>
                  <Status status={{ ...queueStatus(entry()), label: queueStatus({ ...entry(), position: undefined }).label }} />
                </button>
                <Remove entry={entry()} request={request} />
              </div>
            )}
          </For>
        </div>
        <Show when={error()}>{(text) => <div class="ws-flow-note" data-tone="danger" role="alert">{text()}</div>}</Show>
      </section>
    </Show>
  );
}

/** The queue's word on a pull request, for lists that already show it. */
export function QueueLabel(props: { flows: PullRequestFlows | null; url: string }) {
  const entry = () => { const row = props.flows ? queued(props.flows, props.url) : undefined; return row && row.state !== "merged" ? row : undefined; };
  return <Show when={entry()}>{(row) => <Status status={queueStatus(row())} />}</Show>;
}

/** The menu a dialog opened from closes after it and hands focus back, so take focus once it is gone. */
function focusAfterMenu(input: HTMLInputElement) {
  requestAnimationFrame(() => (document.querySelector(".menu") ? focusAfterMenu(input) : setTimeout(() => input.focus())));
}

/** Asks only for the title: the branch, worktree, draft pull request and chat follow from it. */
export function StartOnTop(props: { target: Target; url: string; number: number; branch: string; onClose: () => void }) {
  const [title, setTitle] = createSignal("");
  const [error, setError] = createSignal<string | null>(null);
  const request = createFlowRequest(() => props.target, setError);
  const submit = (event: Event) => {
    event.preventDefault();
    if (!title().trim()) return;
    void request.send<{ chatId: string; url: string }>(M.START_STACKED_PULL_REQUEST, { url: props.url, title: title().trim() }).then((started) => {
      if (!started) return;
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
      description={`Creates a branch and worktree from ${props.branch}, opens a draft pull request into it, and starts a chat there.`}
      footer={
        <>
          <Button variant="ghost" disabled={request.busy()} onClick={() => props.onClose()}>Cancel</Button>
          <Button variant="primary" type="submit" form="ws-stack-start" disabled={!title().trim() || request.busy()}>{request.busy() ? "Starting…" : "Start"}</Button>
        </>
      }
    >
      <form id="ws-stack-start" class="ws-stack-start" onSubmit={submit}>
        <TextField aria-label="Title" placeholder="Title" value={title()} onInput={(e) => setTitle(e.currentTarget.value)} ref={(input: HTMLInputElement) => { focusAfterMenu(input); }} />
        <Show when={error()}><div class="ws-danger ws-small" role="alert">{error()}</div></Show>
      </form>
    </Dialog>
  );
}
