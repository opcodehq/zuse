// The Work tab: the Intern's issues under their board status (crates/viewport/src/intern_issues.rs).
import { createMemo, createSignal, For, Show } from "solid-js";
import type { Intern, InternDecision, InternIssue, IssueStatus } from "@/core/intern-types";
import { Icon } from "@/ui/Icon";
import { ISSUE_STATUS_LABELS, StatusIcon } from "@/ui/StatusIcon";
import { Dialog } from "@/ui/primitives";
import { needsCount } from "./cloud-model";
import { Decision } from "./Decision";
import { IssueEditor, isQueued } from "./Issue";
import { issueMatches, prNumber, progressOf, shortAge, toggleSection, workGroups } from "./issues-model";
import { Chip, Progress } from "./panel-parts";
import { setTab, workerMark } from "./state";
import { THREAD_LOOKS } from "./thread-model";

// Folded status groups outlive tab switches. Finished work starts folded.
const [folded, setFolded] = createSignal<string[]>(["done", "canceled"]);
/** The Intern whose Work shows only what needs the person. */
const [waiting, setWaiting] = createSignal<string | null>(null);
/** Open the Work tab, on everything or only on what needs the person. */
export function showWork(internId: string, needsYou: boolean) {
  setWaiting(needsYou ? internId : null);
  setTab("issues");
}

export function IssueRow(props: { intern: Intern; issue: InternIssue; onOpen: (id: string) => void }) {
  const details = () => props.issue.details;
  const queued = () => isQueued(props.intern, props.issue);
  // Work the Intern or its threads hold is the usual case, so only the person's own is named.
  const yours = () => details().owner?.type === "user";
  const failed = () => !queued() && !["done", "canceled"].includes(details().status) && props.issue.threads.some(id => workerMark(props.intern, id) === "failed");
  const pressing = () => details().priority === "urgent" || details().priority === "high";
  return (
    <button type="button" class="zp-line" data-issue={props.issue.id} title={`ZAP-${props.issue.number} · ${details().title}`} onClick={() => props.onOpen(props.issue.id)}>
      <StatusIcon status={queued() ? "todo" : details().status} />
      <span class="zp-line-title">{details().title}</span>
      <Show when={queued() || failed()}><small data-danger={failed() ? "true" : undefined}>{queued() ? "Queued" : THREAD_LOOKS.failed.label}</small></Show>
      <Show when={pressing()}><span class="zp-bars" data-priority={details().priority} role="img" aria-label={`${details().priority} priority`}><i /><i /><i /></span></Show>
      <Show when={props.issue.pullRequests.length}><small class="zp-line-pr"><Icon name="pull-request" size={12} />{prNumber(props.issue.pullRequests[0]!.url)}</small></Show>
      <Show when={yours()}><small>You</small></Show>
      <small class="zp-line-age">{shortAge(props.issue.updatedAt)}</small>
    </button>
  );
}

/** A question the Intern asked. Answering it opens over the panel. */
function DecisionRow(props: { intern: Intern; decision: InternDecision }) {
  const [open, setOpen] = createSignal(false);
  return (
    <>
      <button type="button" class="zp-line" data-kind="decision" title={props.decision.question} onClick={() => setOpen(true)}>
        <StatusIcon status="needsYou" /><span class="zp-line-title">{props.decision.question}</span><small>Question</small>
      </button>
      <Show when={open() && props.decision.answer === null}>
        <Dialog open onOpenChange={next => { if (!next) setOpen(false); }} title="Needs your decision"><Decision intern={props.intern} decision={props.decision} onDone={() => setOpen(false)} /></Dialog>
      </Show>
    </>
  );
}

export function Work(props: { intern: Intern; onOpen: (id: string) => void }) {
  const [searching, setSearching] = createSignal(false);
  const [query, setQuery] = createSignal("");
  const [creating, setCreating] = createSignal(false);
  const mine = () => waiting() === props.intern.id;
  const needs = () => needsCount(props.intern);
  const progress = () => progressOf(props.intern.issues);
  const text = () => query().trim().toLowerCase();
  const groups = createMemo(() => workGroups(
    props.intern.issues.filter(i => issueMatches(i, query()) && (!mine() || i.details.status === "needsYou")),
    props.intern.decisions.filter(d => d.question.toLowerCase().includes(text())),
    !mine() && !text(),
  ));
  // A search looks inside folded groups too.
  const closed = (status: IssueStatus) => !text() && folded().includes(status);
  const search = () => { setSearching(on => !on); setQuery(""); };
  return (
    <div class="zp-work">
      <div class="zp-head zp-head-big">
        <h2 class="zp-huge">{mine() ? needs() : progress().done}<small>{mine() ? " waiting for you" : `/${progress().total} done`}</small></h2>
        <span class="zp-tools">
          <Chip icon="magnifer" label="Search work" active={searching()} aria-pressed={searching() ? "true" : "false"} onClick={search} />
          <Chip icon="tuning" label="Only what needs you" active={mine()} aria-pressed={mine() ? "true" : "false"} onClick={() => setWaiting(mine() ? null : props.intern.id)} />
          <Chip icon="plus" label="New task" onClick={() => setCreating(true)} />
        </span>
      </div>
      <Show when={!mine() && progress().total}><Progress of={progress()} /></Show>
      <Show when={searching()}>
        <label class="zp-search"><Icon name="palette-search" size={14} />
          <input ref={el => queueMicrotask(() => el.focus())} aria-label="Search work" placeholder="Search work" value={query()} onInput={e => setQuery(e.currentTarget.value)}
            onKeyDown={e => { if (e.key === "Escape") { e.preventDefault(); search(); } }} />
        </label>
      </Show>
      <Show when={mine() ? needs() : props.intern.issues.length || needs()} fallback={
        <div class="zp-list-empty">
          <strong>{mine() ? "Nothing needs you right now" : "No tasks yet"}</strong>
          <p>{mine() ? "When the Intern needs a decision, it hands the issue to you here." : "Ask in chat or add a task here. You can follow each outcome as work progresses."}</p>
        </div>
      }>
        <div class="zp-groups">
          <For each={groups()} keyed={group => group.status} fallback={<p class="zp-hint">No work matches “{query()}”.</p>}>
            {group => (
              <section class="zp-group" data-status={group().status}>
                <button type="button" class="zp-group-head" aria-expanded={closed(group().status) ? "false" : "true"} onClick={() => setFolded(toggleSection(folded(), group().status))}>
                  <StatusIcon status={group().status} /><span>{ISSUE_STATUS_LABELS[group().status]}</span><small>{group().issues.length + group().decisions.length}</small>
                  <Icon name={closed(group().status) ? "alt-arrow-right" : "alt-arrow-down"} size={11} />
                </button>
                <Show when={!closed(group().status) && group().issues.length + group().decisions.length}>
                  <div class="zp-box">
                    <For each={group().issues}>{issue => <IssueRow intern={props.intern} issue={issue} onOpen={props.onOpen} />}</For>
                    <For each={group().decisions}>{decision => <DecisionRow intern={props.intern} decision={decision} />}</For>
                  </div>
                </Show>
              </section>
            )}
          </For>
        </div>
      </Show>
      <Show when={creating()}><IssueEditor intern={props.intern} close={() => setCreating(false)} onSave={props.onOpen} /></Show>
    </div>
  );
}
