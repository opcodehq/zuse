// The cards under lines of a pull request's diff: review threads and the comments being written,
// with the buttons that answer, resolve and post.
import { state } from "@/core/store";
import { M } from "@/core/methods";
import { rpc } from "@/core/connection";
import { RpcError } from "@/core/rpc";
import { Icon } from "@/ui/Icon";
import { TerminalSpinner } from "@/ui/loaders";
import { providerMarkdownHtml } from "@/ui/markdown";
import { Button } from "@/ui/primitives";
import { type Accessor, createEffect, createMemo, createSignal, For, onCleanup, Show, untrack } from "solid-js";
import { cleanBody } from "./feedback";
import type { DiffThread } from "./placement";
import { CAPABILITY, type PullRequestReview, type ReviewReply } from "./pull-request-review";
import { ReviewDesk } from "./review-desk";
import { liveSubscribe, type Target } from "./store";
import { timeAgo } from "./util";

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
}

const isDraftOnGithub = (thread: DiffThread) => thread.comments[0]?.state === "PENDING";

/** A review thread under the line it comments on, as GitHub shows it. */
export function ThreadCard(props: { thread: DiffThread } & ReviewActions) {
  const resolved = () => props.desk().resolved(props.thread.id) ?? props.thread.isResolved;
  return (
    <div class="ws-diff-thread">
      <div data-resolved={resolved() ? "" : undefined}>
        <For each={props.thread.comments}>
          {(comment, index) => (
            <article class="ws-diff-comment">
              <header>
                <strong>{comment.author.login}</strong>
                <span class="ws-faint">{timeAgo(comment.createdAt)}</span>
                <Show when={resolved() && index() === 0}>
                  <span class="ws-faint">· Resolved</span>
                </Show>
              </header>
              {/* eslint-disable-next-line solid/no-innerhtml -- providerMarkdownHtml output is DOMPurify-sanitized */}
              <div class="ws-markdown" innerHTML={providerMarkdownHtml(cleanBody(comment.body))} />
            </article>
          )}
        </For>
      </div>
      <ThreadActions {...props} />
    </div>
  );
}

/** What can be done with a thread: the reply being written, or the buttons to reply, resolve and reopen. */
export function ThreadActions(props: { thread: DiffThread } & ReviewActions) {
  const desk = () => props.desk();
  const resolved = () => desk().resolved(props.thread.id) ?? props.thread.isResolved;
  const canReply = () => desk().canComment && props.thread.viewerCanReply !== false;
  const canChange = () => (resolved() ? props.thread.viewerCanUnresolve : props.thread.viewerCanResolve) === true;
  const draft = () => desk().replyTo(props.thread.id);
  return (
    <Show when={!isDraftOnGithub(props.thread)} fallback={<div class="ws-review-actions"><DraftBadge label="Draft on GitHub" /></div>}>
      <Show when={desk().review && props.thread.id}>
        <Show
          when={draft()}
          keyed
          fallback={
            <Show when={canReply() || canChange()}>
              <div class="ws-review-actions">
                <Show when={canReply()}><Button size="sm" variant="ghost" onClick={() => desk().reply(props.thread.id)}>Reply</Button></Show>
                <Show when={canChange()}><Button size="sm" variant="ghost" onClick={() => void desk().resolve(props.thread.id, !resolved())}>{resolved() ? "Reopen" : "Resolve"}</Button></Show>
              </div>
            </Show>
          }
        >
          {(id) => <DraftCard id={id} desk={props.desk} post={props.post} />}
        </Show>
      </Show>
    </Show>
  );
}

export function DraftBadge(props: { label: string }) {
  return <span class="ws-review-draft-badge"><Icon name="pen" size={11} />{props.label}</span>;
}

/** A comment being written, or waiting to be sent. It says it is a draft for as long as it is one. */
export function DraftCard(props: { id: string } & ReviewActions) {
  const desk = () => props.desk();
  const sending = () => desk().isSending(props.id);
  const open = () => desk().isOpen(props.id) && !sending();
  const text = () => desk().text(props.id);
  const range = () => {
    const lines = desk().lines(props.id);
    return lines && lines.startLine < lines.line ? `Lines ${lines.startLine} to ${lines.line}` : null;
  };
  return (
    <div class="ws-review-draft" data-draft={props.id}>
      <div class="ws-review-draft-head">
        <Show when={!sending()} fallback={<><TerminalSpinner size={12} label="Posting" /><span class="ws-muted ws-small">Posting…</span></>}>
          <DraftBadge label="Draft" />
        </Show>
        <Show when={range()}><span class="ws-faint ws-small">{range()}</span></Show>
      </div>
      <Show
        when={open()}
        // eslint-disable-next-line solid/no-innerhtml -- providerMarkdownHtml output is DOMPurify-sanitized
        fallback={<div class="ws-markdown" innerHTML={providerMarkdownHtml(text())} />}
      >
        <textarea
          class="field ws-textarea"
          rows={3}
          aria-label="Comment"
          placeholder={range() === null && !desk().lines(props.id) ? "Write a reply" : "Comment on this code"}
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
      </Show>
      <Show when={!sending()}>
        <div class="ws-review-actions">
          <Show when={!open()}><Button size="sm" variant="ghost" onClick={() => desk().change(props.id)}>Edit</Button></Show>
          <Button size="sm" variant="ghost" onClick={() => desk().discard(props.id)}>Delete</Button>
          <span class="ws-grow" />
          <Button size="sm" variant="ghost" title="Posts only this comment to GitHub" disabled={!text().trim() || desk().busy} onClick={() => props.post(props.id)}>Post now</Button>
          <Show when={open()}><Button size="sm" variant="primary" disabled={!text().trim()} onClick={() => desk().done(props.id)}>Add to review</Button></Show>
        </div>
      </Show>
    </div>
  );
}
