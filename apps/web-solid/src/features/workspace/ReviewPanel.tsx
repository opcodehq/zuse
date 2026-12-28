// The Review button and its panel: the summary, the verdict and the button that sends the review,
// and what stands in the way of it.
import { Icon } from "@/ui/Icon";
import { TerminalSpinner } from "@/ui/loaders";
import { Button, IconButton } from "@/ui/primitives";
import { Popover } from "@kobalte/core/popover";
import { For, Show } from "solid-js";
import { Banner } from "./parts";
import { blockText, placeText, sentText, VERDICTS } from "./pull-request-review";
import type { ReviewActions } from "./ReviewCards";
import { basename, copyText, plural } from "./util";

interface PanelProps extends ReviewActions {
  /** Go to a comment in the diff. */
  onShow: (id: string) => void;
}

export function ReviewButton(props: PanelProps & { open: boolean; onOpenChange: (open: boolean) => void }) {
  const waiting = () => props.desk().ready.length + props.desk().misplaced.length;
  return (
    <Popover open={props.open} onOpenChange={props.onOpenChange} placement="bottom-end" gutter={6} modal={false}>
      <Popover.Trigger class="btn" data-variant="default" data-size="sm">
        Review
        <Show when={waiting()}><span class="ws-review-count">{waiting()}</span></Show>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content class="ws-review-panel" aria-label="Your review"><ReviewPanel desk={props.desk} post={props.post} onShow={props.onShow} /></Popover.Content>
      </Popover.Portal>
    </Popover>
  );
}

/** Why something didn't reach GitHub. */
export function ReviewNotice(props: Pick<ReviewActions, "desk">) {
  return (
    <Show when={props.desk().problem}>
      {(text) => <Banner tone="danger" actions={<IconButton icon="close" label="Close" size="sm" onClick={() => props.desk().dismiss()} />}>{text()}</Banner>}
    </Show>
  );
}

function ReviewPanel(props: PanelProps) {
  const desk = () => props.desk();
  const review = () => desk().review;
  const access = () => review()?.access;
  const verdictBlocked = () => access()?.verdictBlocked;
  const verdict = () => (verdictBlocked() ? "comment" : desk().verdict);
  const sendable = () => verdict() === "approve" || !!desk().summary.trim() || desk().ready.length > 0;
  const started = () => review()?.startedOnGithub;
  const send = () => {
    if (verdict() !== desk().verdict) desk().pick(verdict());
    props.post(null);
  };
  return (
    <>
      <h3 class="ws-review-title">Your review</h3>
      <Show when={review()?.sent}>
        {(sent) => (
          <div class="ws-review-sent">
            <Icon name="check" size={14} />
            <span class="ws-grow">{sentText(sent())}</span>
            <Show when={sent().url}><Button size="sm" variant="ghost" onClick={() => window.open(sent().url, "_blank", "noopener,noreferrer")}>Open on GitHub</Button></Show>
          </div>
        )}
      </Show>
      <ReviewNotice desk={props.desk} />
      <Show when={access()?.blocked}>{(block) => <Banner tone="warning">{blockText(block())}</Banner>}</Show>
      <Show when={started() !== undefined}>
        <Banner tone="warning">
          You started a review on GitHub with {plural(started()!, "comment")}. GitHub takes only one at a time.
          <div class="ws-review-actions"><Button size="sm" onClick={() => desk().continueFromGithub()}>Continue it here</Button></div>
        </Banner>
      </Show>
      <Show when={desk().misplaced.length}>
        <Banner tone="warning">
          {desk().misplaced.length === 1 ? "1 comment no longer fits the changes, so it won’t be sent." : `${desk().misplaced.length} comments no longer fit the changes, so they won’t be sent.`}
        </Banner>
        <For each={desk().misplaced}>
          {(draft) => (
            <div class="ws-review-draft">
              <div class="ws-mono ws-faint ws-small ws-truncate">{placeText(draft.place)}</div>
              <div class="ws-review-text">{draft.body}</div>
              <div class="ws-review-actions">
                <Button size="sm" variant="ghost" onClick={() => desk().moveToSummary(draft.id)}>Move to summary</Button>
                <Button size="sm" variant="ghost" onClick={() => void copyText(draft.body, "Comment copied")}>Copy</Button>
                <Button size="sm" variant="ghost" onClick={() => desk().discard(draft.id)}>Delete</Button>
              </div>
            </div>
          )}
        </For>
      </Show>
      <Show when={!access()?.blocked}>
        <Show when={desk().ready.length} fallback={<Show when={!review()?.sent}><p class="ws-review-hint">{sendable() ? "No comments on the code" : "Write a summary, or point at a line and press + to comment on it."}</p></Show>}>
          <div class="ws-review-list">
            <For each={desk().ready}>
              {(id) => {
                const place = () => placeText(desk().place(id) ?? { kind: "reply", threadId: "" });
                return (
                  <button type="button" onClick={() => props.onShow(id)}>
                    <span class="ws-truncate" title={desk().text(id)}>{desk().text(id)}</span>
                    <span class="ws-mono ws-faint" title={place()}>{basename(place())}</span>
                  </button>
                );
              }}
            </For>
          </div>
        </Show>
        <textarea class="field ws-textarea" rows={3} aria-label="Summary" placeholder="Summary (optional)" value={desk().summary} disabled={desk().isSending(null)} onInput={(event) => desk().summarize(event.currentTarget.value)} />
        <div role="radiogroup" aria-label="Verdict" class="ws-review-verdicts">
          <For each={VERDICTS}>
            {(choice) => (
              <label data-disabled={verdictBlocked() && choice.value !== "comment" ? "" : undefined}>
                <input type="radio" name="review-verdict" value={choice.value} checked={verdict() === choice.value} disabled={!!verdictBlocked() && choice.value !== "comment"} onChange={() => desk().pick(choice.value)} />
                <Icon name={choice.icon} size={15} />
                <span class="ws-grow">{choice.label}</span>
                <Show when={verdict() === choice.value}><Icon name="check" size={13} /></Show>
              </label>
            )}
          </For>
        </div>
        <Show when={verdictBlocked()}>{(block) => <p class="ws-review-why">{blockText(block())}</p>}</Show>
        <footer class="ws-review-foot">
          <span class="ws-faint ws-small ws-grow">{access() ? `Posts as ${access()!.login}` : "Checking your access…"}</span>
          <Show when={!desk().isSending(null)} fallback={<><TerminalSpinner size={12} label="Posting" /><span class="ws-muted ws-small">Posting…</span></>}>
            <Button size="sm" variant="primary" disabled={!sendable() || desk().busy || started() !== undefined} onClick={send}>{verdict() === "comment" ? "Send review" : VERDICTS.find((choice) => choice.value === verdict())!.label}</Button>
          </Show>
        </footer>
      </Show>
    </>
  );
}
