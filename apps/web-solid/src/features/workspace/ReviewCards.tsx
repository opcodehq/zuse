// The cards under lines of a pull request's diff: review threads and the comments being written,
// with the buttons that answer, resolve and post.
import { state } from "@/core/store";
import { M } from "@/core/methods";
import { rpc } from "@/core/connection";
import { RpcError } from "@/core/rpc";
import { Icon } from "@/ui/Icon";
import { TerminalSpinner } from "@/ui/loaders";
import { providerMarkdownHtml } from "@/ui/markdown";
import { Button, IconButton } from "@/ui/primitives";
import { type Accessor, createEffect, createMemo, createSignal, For, onCleanup, Show, untrack } from "solid-js";
import { cleanBody } from "./feedback";
import { Avatar } from "./parts";
import type { DiffThread } from "./placement";
import { CAPABILITY, type PullRequestReview, type ReviewReply } from "./pull-request-review";
import { ReviewDesk } from "./review-desk";
import { liveSubscribe, type Target } from "./store";
import { timeAgo } from "./util";
import "./review.css";

/** The review of one pull request on the engine that hosts it. Reading it follows every change. */
export function createReviewDesk(target: () => Target, url: string, onPosted: () => void): Accessor<ReviewDesk> {
  const [version, setVersion] = createSignal(0);
  const host = (params: Record<string, unknown>) => ({ ...params, url, targetDeviceId: untrack(target).deviceId });
  const desk = new ReviewDesk({
    call: (method, params) => rpc.call<ReviewReply | null>(method, host(params)),
    unanswered: (error) => (error instanceof RpcError && error.outcomeUnknown) || !rpc.connected,
    changed: () => setVersion((n) => n + 1),
    posted: onPosted,
  });
  const source = createMemo(() => [target().deviceId, state.connection.kind === "connected" && !!state.devices[target().deviceId ?? state.localDeviceId ?? ""]?.capabilities?.includes(CAPABILITY), state.epoch] as const, { equals: (a, b) => a.every((value, ix) => value === b[ix]) });
  createEffect(source, ([, live]) => {
    if (!live) return;
    const sub = liveSubscribe<PullRequestReview>(M.WATCH_PULL_REQUEST_REVIEW, host({}), (review) => desk.accept(review));
    return () => sub.cancel();
  });
  const leave = () => void desk.flush();
  window.addEventListener("pagehide", leave);
  onCleanup(() => {
    window.removeEventListener("pagehide", leave);
    leave();
  });
  return () => (version(), desk);
}

export interface ReviewActions {
  desk: Accessor<ReviewDesk>;
  /** Post one comment, or the whole review for `null`. */
  post: (id: string | null) => void;
  /** Put a thread in the chat's message box, for the agent to fix. */
  address: (thread: DiffThread) => void;
}

const isDraftOnGithub = (comment?: DiffThread["comments"][number]) => comment?.state === "PENDING";

/** A review thread under the line it comments on. Once resolved it is one line, until someone reads it. */
export function ThreadCard(props: { thread: DiffThread } & ReviewActions) {
  const desk = () => props.desk();
  const resolved = createMemo(() => desk().resolved(props.thread.id) ?? props.thread.isResolved);
  const [reading, setReading] = createSignal(false);
  createEffect(resolved, () => void setReading(false), { defer: true });
  const folded = () => resolved() && !reading() && !desk().replyTo(props.thread.id);
  const first = () => props.thread.comments[0];
  return (
    <div class="ws-diff-thread" data-folded={folded() ? "" : undefined}>
      <Show when={resolved()}>
        <div class="ws-thread-resolved">
          <button type="button" aria-expanded={folded() ? "false" : "true"} onClick={() => setReading(folded())}>
            <Icon name="check-circle" size={15} />
            <strong>Resolved</strong>
            <Show when={folded()}><span class="ws-truncate">{first()?.author.login}: {cleanBody(first()?.body ?? "").replace(/\s+/g, " ")}</span></Show>
          </button>
          <Show when={folded()}><ResolveButton thread={props.thread} desk={props.desk} /></Show>
        </div>
      </Show>
      <Show when={!folded()}>
        <For each={props.thread.comments}>
          {(comment) => (
            <article class="ws-diff-comment">
              <header>
                <Avatar login={comment.author.login} />
                <strong>{comment.author.login}</strong>
                <Show when={!isDraftOnGithub(comment)} fallback={<DraftBadge label="Draft on GitHub" />}><time>{timeAgo(comment.createdAt)}</time></Show>
              </header>
              {/* eslint-disable-next-line solid/no-innerhtml -- providerMarkdownHtml output is DOMPurify-sanitized */}
              <div class="ws-markdown" innerHTML={providerMarkdownHtml(cleanBody(comment.body))} />
            </article>
          )}
        </For>
        <ThreadActions {...props} />
      </Show>
    </div>
  );
}

/** Resolve or reopen, for who may; `compact` is only its icon. */
export function ResolveButton(props: { thread: DiffThread; desk: Accessor<ReviewDesk>; compact?: boolean }) {
  const resolved = () => props.desk().resolved(props.thread.id) ?? props.thread.isResolved;
  const can = () => !!props.desk().review && (resolved() ? props.thread.viewerCanUnresolve : props.thread.viewerCanResolve) === true;
  const label = () => (resolved() ? "Reopen" : "Resolve");
  const press = () => void props.desk().resolve(props.thread.id, !resolved());
  return (
    <Show when={can()}>
      <Show when={props.compact} fallback={<Button size="sm" onClick={press}>{label()}</Button>}>
        <IconButton icon={resolved() ? "refresh" : "check-circle"} label={label()} size="sm" iconSize={14} onClick={press} />
      </Show>
    </Show>
  );
}

/** What can be done with a thread: the reply being written, or the buttons to reply, hand it to the agent, resolve and reopen. */
export function ThreadActions(props: { thread: DiffThread } & ReviewActions) {
  const desk = () => props.desk();
  const canReply = () => desk().canComment && props.thread.viewerCanReply !== false;
  const answerable = () => !!desk().review && !!props.thread.id;
  const resolved = () => desk().resolved(props.thread.id) ?? props.thread.isResolved;
  const draft = () => answerable() && desk().replyTo(props.thread.id);
  return (
    <Show when={!isDraftOnGithub(props.thread.comments[0])}>
      <Show
        when={draft()}
        keyed
        fallback={
          <div class="ws-thread-actions">
            <Show when={answerable() && canReply()}><button type="button" class="ws-thread-reply" onClick={() => desk().reply(props.thread.id)}>Reply…</button></Show>
            <Show when={!resolved()}><Button size="sm" title="Adds this comment to your message for the agent to fix" onClick={() => props.address(props.thread)}>Address</Button></Show>
            <ResolveButton thread={props.thread} desk={props.desk} />
          </div>
        }
      >
        {(id) => <DraftCard id={id} desk={props.desk} post={props.post} />}
      </Show>
    </Show>
  );
}

function DraftBadge(props: { label: string }) {
  return <span class="ws-review-draft-badge">{props.label}</span>;
}

/** A comment being written, or waiting to be sent. It says it is a draft for as long as it is one. */
export function DraftCard(props: { id: string } & Pick<ReviewActions, "desk" | "post">) {
  const desk = () => props.desk();
  const sending = () => desk().isSending(props.id);
  const open = () => desk().isOpen(props.id) && !sending();
  const text = () => desk().text(props.id);
  const lines = () => {
    const place = desk().place(props.id);
    return place?.kind === "lines" ? place : null;
  };
  const author = () => desk().review?.access?.login;
  const postNow = () => <Button size="sm" variant="ghost" title="Posts only this comment to GitHub" disabled={!text().trim() || desk().busy} onClick={() => props.post(props.id)}>Post now</Button>;
  const remove = () => <IconButton icon="trash-bin-minimalistic" label="Delete" size="sm" iconSize={14} onClick={() => desk().discard(props.id)} />;
  return (
    <div class="ws-review-draft" data-draft={props.id} data-open={open() ? "" : undefined}>
      <div class="ws-review-draft-head">
        <Show when={author()}>{(login) => <><Avatar login={login()} /><strong>{login()}</strong></>}</Show>
        <Show when={!sending()} fallback={<><TerminalSpinner size={12} label="Posting" /><span class="ws-muted">Posting…</span></>}>
          <DraftBadge label="Draft" />
        </Show>
        <Show when={lines()}>{(at) => <Show when={at().startLine < at().line}><span class="ws-faint">Lines {at().startLine} to {at().line}</span></Show>}</Show>
        <Show when={!open() && !sending()}>
          <span class="ws-grow" />
          {postNow()}
          <IconButton icon="pen" label="Edit" size="sm" iconSize={14} onClick={() => desk().change(props.id)} />
          {remove()}
        </Show>
      </div>
      <Show
        when={open()}
        // eslint-disable-next-line solid/no-innerhtml -- providerMarkdownHtml output is DOMPurify-sanitized
        fallback={<div class="ws-markdown" innerHTML={providerMarkdownHtml(text())} />}
      >
        <textarea
          class="ws-review-write"
          rows={2}
          aria-label="Comment"
          placeholder={lines() ? "Comment on this code" : "Write a reply"}
          value={text()}
          ref={(field) => requestAnimationFrame(() => field.isConnected && field.focus())}
          onInput={(event) => desk().type(props.id, event.currentTarget.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
              event.preventDefault();
              desk().done(props.id);
            }
          }}
        />
        <div class="ws-review-draft-foot">
          {remove()}
          <span class="ws-grow" />
          {postNow()}
          <Button size="sm" variant="primary" disabled={!text().trim()} onClick={() => desk().done(props.id)}>Add to review</Button>
        </div>
      </Show>
    </div>
  );
}
