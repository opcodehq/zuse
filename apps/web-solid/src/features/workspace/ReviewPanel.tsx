// The bar under a pull request's changes, which says how far along the review is, and the sheet it
// opens: the verdict, the summary and the button that sends it, or what stands in the way.
import { Icon } from "@/ui/Icon";
import { TerminalSpinner } from "@/ui/loaders";
import { Button, IconButton } from "@/ui/primitives";
import { Popover } from "@kobalte/core/popover";
import { createSignal, For, Match, Show, Switch } from "solid-js";
import { Banner } from "./parts";
import { threadCards, type DiffThread } from "./placement";
import { blockText, doneText, placeText, sentText, VERDICTS, type SentReview, type Verdict } from "./pull-request-review";
import type { ReviewDesk } from "./review-desk";
import type { ReviewActions } from "./ReviewCards";
import { basename, copyText, plural, timeAgo } from "./util";
import "./review.css";

interface BarProps extends ReviewActions {
  /** The changed files, in the order they are shown. */
  files: string[];
  threads?: readonly DiffThread[] | null;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** Go to a comment in the diff. */
  onShow: (id: string) => void;
}

/** The review that was sent, while nothing new has been written. Comments that no longer fit may be left over. */
const lastSent = (desk: ReviewDesk): (SentReview & { verdict: Verdict }) | null => {
  const sent = desk.review?.sent;
  const waiting = desk.ready.length || desk.summary.trim() || desk.problem || desk.busy;
  return sent?.verdict && !waiting ? { ...sent, verdict: sent.verdict } : null;
};
/** The same, once there is nothing left to do. */
const finished = (desk: ReviewDesk) => (desk.misplaced.length ? null : lastSent(desk));
const iconOf = (verdict: Verdict) => VERDICTS.find((choice) => choice.value === verdict)!.icon;

/** The comments that would be sent, as they come in the changes, then replies to threads that are not in them. */
function inOrder(desk: ReviewDesk, { files, threads }: Pick<BarProps, "files" | "threads">): string[] {
  const order = new Map(files.map((path, ix) => [path, ix]));
  const answered = new Map(threadCards(threads).map((card) => [card.key, card]));
  const at = (id: string) => {
    const place = desk.place(id);
    const spot = place?.kind === "reply" ? answered.get(`thread:${place.threadId}`) : place;
    return spot && "path" in spot ? ([order.get(spot.path) ?? files.length, spot.line] as const) : ([files.length + 1, 0] as const);
  };
  return [...desk.ready].sort((a, b) => at(a)[0] - at(b)[0] || at(a)[1] - at(b)[1]);
}

/** More files than this are one line that fills up, not a step each. */
const MOST_STEPS = 24;

export function ReviewBar(props: BarProps) {
  const desk = () => props.desk();
  const total = () => props.files.length;
  const viewed = () => props.files.filter((path) => desk().viewed(path) === "viewed").length;
  const steps = () => Math.min(total(), MOST_STEPS);
  const seenAll = () => total() > 0 && viewed() === total();
  const blocked = () => desk().review?.access?.blocked;
  const waiting = () => desk().ready.length + desk().misplaced.length;
  const drafts = () => inOrder(desk(), props);
  let last: string | undefined;
  const next = () => {
    const ids = drafts();
    last = ids[(ids.indexOf(last ?? "") + 1) % ids.length];
    if (last) props.onShow(last);
  };
  return (
    <div class="ws-review-bar">
      <div class="ws-review-bar-in">
        <div class="ws-review-progress" data-done={seenAll() ? "" : undefined}>
          <span class="ws-review-steps" aria-hidden="true"><For each={Array.from({ length: steps() }, (_, ix) => ix)}>{(ix) => <i data-on={ix < Math.round((viewed() / total()) * steps()) ? "" : undefined} />}</For></span>
          <span class="ws-truncate">{seenAll() ? "All viewed" : `${viewed()} of ${total()} viewed`}</span>
        </div>
        <Show when={drafts().length}>
          <Button variant="ghost" data-drafts="" title="Go to the next draft" onClick={next}>{plural(drafts().length, "draft")}</Button>
        </Show>
        <Show when={!blocked() || waiting()} fallback={<span class="ws-review-cannot"><Icon name="info-circle" size={14} />{blockText(blocked()!)}</span>}>
          <Popover open={props.open} onOpenChange={props.onOpenChange} placement="top-end" gutter={14} modal={false}>
            <Popover.Trigger class="btn ws-review-open" data-size="md" data-variant={!finished(desk()) && (waiting() || seenAll()) ? "primary" : "default"} data-verdict={finished(desk())?.verdict}>
              <Show when={finished(desk())} fallback="Finish review">{(sent) => <><Icon name={iconOf(sent().verdict)} size={15} />{doneText(sent().verdict)}</>}</Show>
            </Popover.Trigger>
            <Popover.Portal>
              <Popover.Content class="ws-review-panel" aria-label="Finish your review"><ReviewSheet desk={props.desk} post={props.post} files={props.files} threads={props.threads} onShow={props.onShow} onClose={() => props.onOpenChange(false)} /></Popover.Content>
            </Popover.Portal>
          </Popover>
        </Show>
      </div>
    </div>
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

type SheetProps = Pick<BarProps, "desk" | "post" | "files" | "threads" | "onShow"> & { onClose: () => void };

function ReviewSheet(props: SheetProps) {
  const desk = () => props.desk();
  const review = () => desk().review;
  const blocked = () => review()?.access?.blocked;
  const [again, setAgain] = createSignal(false);
  const sent = () => (again() ? null : lastSent(desk()));
  return (
    <Show
      when={!sent()}
      fallback={
        <>
          <SentCard sent={sent()!} onAgain={() => setAgain(true)} />
          <Show when={desk().misplaced.length}><div class="ws-review-body ws-review-left"><Misplaced desk={desk()} /></div></Show>
        </>
      }
    >
      <header class="ws-review-head">
        <h3 class="ws-review-title">Finish your review</h3>
        <IconButton icon="close" label="Close" size="sm" onClick={() => props.onClose()} />
      </header>
      <div class="ws-review-body">
        <ReviewNotice desk={props.desk} />
        <Show when={blocked()}>{(block) => <Banner tone="warning">{blockText(block())}</Banner>}</Show>
        <Show when={review()?.startedOnGithub}>
          {(count) => (
            <Banner tone="warning">
              You started a review on GitHub with {plural(count(), "comment")}. GitHub takes only one at a time.
              <div><Button size="sm" onClick={() => desk().continueFromGithub()}>Continue it here</Button></div>
            </Banner>
          )}
        </Show>
        <Show when={!blocked()}><ReviewForm {...props} /></Show>
        <Show when={desk().misplaced.length}><Misplaced desk={desk()} /></Show>
      </div>
      <Show when={!blocked()}><SheetFoot {...props} /></Show>
    </Show>
  );
}

/** The verdict to send: only a comment when GitHub doesn't take more from this account. */
const verdictOf = (desk: ReviewDesk): Verdict => (desk.review?.access?.verdictBlocked ? "comment" : desk.verdict);

function ReviewForm(props: Pick<BarProps, "desk" | "files" | "threads" | "onShow">) {
  const desk = () => props.desk();
  const verdictBlocked = () => desk().review?.access?.verdictBlocked;
  return (
    <>
      <textarea class="ws-review-write" rows={4} aria-label="Summary" placeholder="Leave a comment" value={desk().summary} disabled={desk().isSending(null)} onInput={(event) => desk().summarize(event.currentTarget.value)} />
      <Show when={desk().ready.length}>
        <div class="ws-review-list">
          <For each={inOrder(desk(), props)}>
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
      <div role="radiogroup" aria-label="Verdict" class="ws-review-verdicts">
        <For each={VERDICTS}>
          {(choice) => (
            <label>
              <input type="radio" name="review-verdict" value={choice.value} aria-describedby={`review-verdict-${choice.value}`} checked={verdictOf(desk()) === choice.value} disabled={desk().busy || (!!verdictBlocked() && choice.value !== "comment")} onChange={() => desk().pick(choice.value)} />
              <span>{choice.label}</span>
              <small id={`review-verdict-${choice.value}`}>{choice.detail}</small>
            </label>
          )}
        </For>
        <Show when={verdictBlocked()}>{(block) => <p class="ws-review-why">{blockText(block())}</p>}</Show>
      </div>
    </>
  );
}

/** The one button that sends the review, and beside it where that goes, or what is still missing. */
function SheetFoot(props: SheetProps) {
  const desk = () => props.desk();
  const review = () => desk().review;
  const sendable = () => verdictOf(desk()) === "approve" || !!desk().summary.trim() || desk().ready.length > 0;
  const send = () => {
    if (verdictOf(desk()) !== desk().verdict) desk().pick(verdictOf(desk()));
    props.post(null);
  };
  return (
    <footer class="ws-review-foot">
      <Switch fallback={<span>Posts to GitHub as {review()?.access?.login}</span>}>
        <Match when={!review()?.access}><span>Checking your access…</span></Match>
        <Match when={!sendable()}><span>Nothing written yet</span></Match>
      </Switch>
      <Button onClick={() => props.onClose()}>Cancel</Button>
      <Button variant="primary" disabled={!sendable() || desk().busy || !!review()?.startedOnGithub} onClick={send}>
        <Show when={desk().isSending(null)} fallback="Submit review"><TerminalSpinner size={13} label="Posting" />Posting…</Show>
      </Button>
    </footer>
  );
}

/** Comments whose code is gone: their text, and what to do with it. */
function Misplaced(props: { desk: ReviewDesk }) {
  return (
    <>
      <Banner tone="warning">{props.desk.misplaced.length === 1 ? "1 comment no longer fits the changes, so it won’t be sent." : `${props.desk.misplaced.length} comments no longer fit the changes, so they won’t be sent.`}</Banner>
      <For each={props.desk.misplaced}>
        {(draft) => (
          <div class="ws-review-lost">
            <span class="ws-mono ws-faint ws-truncate">{placeText(draft.place)}</span>
            <p>{draft.body}</p>
            <div>
              <Button size="sm" variant="ghost" onClick={() => props.desk.moveToSummary(draft.id)}>Move to summary</Button>
              <Button size="sm" variant="ghost" onClick={() => void copyText(draft.body, "Comment copied")}>Copy</Button>
              <Button size="sm" variant="ghost" onClick={() => props.desk.discard(draft.id)}>Delete</Button>
            </div>
          </div>
        )}
      </For>
    </>
  );
}

function SentCard(props: { sent: SentReview & { verdict: Verdict }; onAgain: () => void }) {
  return (
    <div class="ws-review-sent" data-verdict={props.sent.verdict} role="status">
      <span class="ws-review-seal"><Icon name={iconOf(props.sent.verdict)} size={30} /></span>
      <h3 class="ws-review-title">{sentText(props.sent.verdict)}</h3>
      <p>{[props.sent.comments ? plural(props.sent.comments, "comment") : "", timeAgo(props.sent.at)].filter(Boolean).join(" · ")}</p>
      <div>
        <Show when={props.sent.url}><Button onClick={() => window.open(props.sent.url, "_blank", "noopener,noreferrer")}>Open on GitHub</Button></Show>
        <Button variant="ghost" onClick={() => props.onAgain()}>Write another</Button>
      </div>
    </div>
  );
}
