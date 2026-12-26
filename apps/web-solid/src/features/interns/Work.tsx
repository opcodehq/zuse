// The Work tab: the Intern's issues under their board status (crates/viewport/src/intern_issues.rs).
import { createMemo, createSignal, For, Show } from "solid-js";
import type { Intern, InternIssue, IssueStatus } from "@/core/intern-types";
import { Icon } from "@/ui/Icon";
import { ISSUE_STATUS_LABELS, StatusIcon } from "@/ui/StatusIcon";
import { IconButton } from "@/ui/primitives";
import { IssueEditor, isQueued } from "./Issue";
import { issueMatches, prNumber, shortAge, toggleSection, workGroups } from "./issues-model";
import { workerMark } from "./state";
import { THREAD_LOOKS } from "./thread-model";

// Folded status groups outlive tab switches. Finished work starts folded.
const [folded, setFolded] = createSignal<string[]>(["done", "canceled"]);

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
      <Show when={queued() || failed()}><small>{queued() ? "Queued" : THREAD_LOOKS.failed.label}</small></Show>
      <Show when={pressing()}><span class="zp-bars" data-priority={details().priority} role="img" aria-label={`${details().priority} priority`}><i /><i /><i /></span></Show>
      <Show when={props.issue.pullRequests.length}><small class="zp-line-pr"><Icon name="pull-request" size={12} />{prNumber(props.issue.pullRequests[0]!.url)}</small></Show>
      <Show when={yours()}><small>You</small></Show>
      <small class="zp-line-age">{shortAge(props.issue.updatedAt)}</small>
    </button>
  );
}

export function Work(props: { intern: Intern; onOpen: (id: string) => void }) {
  const [mine, setMine] = createSignal(false);
  const [searching, setSearching] = createSignal(false);
  const [query, setQuery] = createSignal("");
  const [creating, setCreating] = createSignal(false);
  const needs = () => props.intern.issues.filter(i => i.details.status === "needsYou").length;
  const groups = createMemo(() => workGroups(props.intern.issues.filter(i => issueMatches(i, query()) && (!mine() || i.details.status === "needsYou")), !mine() && !query().trim()));
  // A search looks inside folded groups too.
  const closed = (status: IssueStatus) => !query().trim() && folded().includes(status);
  const search = () => { setSearching(on => !on); setQuery(""); };
  return (
    <div class="zp-work">
      <div class="zp-work-bar">
        <button type="button" class="zp-filter" aria-pressed={mine() ? "false" : "true"} onClick={() => setMine(false)}>All <span>{props.intern.issues.length}</span></button>
        <button type="button" class="zp-filter" aria-pressed={mine() ? "true" : "false"} onClick={() => setMine(true)}><StatusIcon status="needsYou" />Needs you <span>{needs()}</span></button>
        <span class="zp-work-tools">
          <IconButton size="sm" icon="magnifer" iconSize={14} label="Search work" aria-pressed={searching() ? "true" : "false"} active={searching()} onClick={search} />
          <IconButton size="sm" icon="plus" iconSize={14} label="New task" onClick={() => setCreating(true)} />
        </span>
      </div>
      <Show when={searching()}>
        <label class="zp-search"><Icon name="palette-search" size={14} />
          <input ref={el => queueMicrotask(() => el.focus())} aria-label="Search work" placeholder="Search work" value={query()} onInput={e => setQuery(e.currentTarget.value)}
            onKeyDown={e => { if (e.key === "Escape") { e.preventDefault(); search(); } }} />
        </label>
      </Show>
      <Show when={props.intern.issues.length && (!mine() || needs())} fallback={
        <div class="zp-list-empty">
          <strong>{mine() ? "Nothing needs you right now" : "No tasks yet"}</strong>
          <p>{mine() ? "When the Intern needs a decision, it hands the issue to you here." : "Ask in chat or add a task here. You can follow each outcome as work progresses."}</p>
        </div>
      }>
        <For each={groups()} keyed={group => group.status} fallback={<p class="zp-ov-empty">No work matches “{query()}”.</p>}>
          {group => (
            <section class="zp-group" data-status={group().status}>
              <button type="button" class="zp-group-head" aria-expanded={closed(group().status) ? "false" : "true"} onClick={() => setFolded(toggleSection(folded(), group().status))}>
                <StatusIcon status={group().status} /><span>{ISSUE_STATUS_LABELS[group().status]}</span><small>{group().issues.length}</small>
                <Icon name={closed(group().status) ? "alt-arrow-right" : "alt-arrow-down"} size={11} />
              </button>
              <Show when={!closed(group().status)}>
                <For each={group().issues}>{issue => <IssueRow intern={props.intern} issue={issue} onOpen={props.onOpen} />}</For>
              </Show>
            </section>
          )}
        </For>
      </Show>
      <Show when={creating()}><IssueEditor intern={props.intern} close={() => setCreating(false)} onSave={props.onOpen} /></Show>
    </div>
  );
}
