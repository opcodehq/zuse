// One issue: its page in the Intern panel, and the form that writes it (crates/viewport/src/intern_issues.rs).
import { Icon } from "@/ui/Icon";
import { ISSUE_STATUS_LABELS, ISSUE_STATUS_ORDER, StatusIcon } from "@/ui/StatusIcon";
import { InternSelect } from "./Controls";
import {
  createEffect,
  createSignal,
  For,
  Show,
  snapshot,
  untrack,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { ownerIsIntern } from "@/core/intern-legacy";
import { uuid } from "@/core/util";
import type {
  Intern,
  InternIssue,
  IssueDetails,
  IssueStatus,
  IssuePriority,
} from "@/core/intern-types";
import { Button, Dialog, IconButton, Menu } from "@/ui/primitives";
import { Markdown } from "@/features/transcript/Markdown";
import { WorkerDialog } from "./Threads";
import { Conversation } from "./Conversation";
import { act, command, commandState, openThread, workerLabel, workerMark } from "./state";
import { shortAge } from "./issues-model";
import { ThreadMarkIcon } from "./ThreadMark";
const statusOptions = () => ISSUE_STATUS_ORDER.map(value => ({ value, label: ISSUE_STATUS_LABELS[value], glyph: () => <StatusIcon status={value} /> }));
const priorities: IssuePriority[] = ["urgent", "high", "normal", "low"];
export function IssuePage(props: { intern: Intern; id: string; onOpen: (id: string) => void; onOpenPr: (url: string, chatId: string) => void }) {
  const [editing, setEditing] = createSignal(false);
  createEffect(() => props.id, () => { setEditing(false); });
  const issue = () => props.intern.issues.find(i => i.id === props.id);
  return (
    <Show when={issue()} fallback={<p class="zp-muted">This issue is no longer available.</p>}>
      {issue => (
        <div class="zp-issue-page">
          <Show when={editing()} fallback={<IssueDetail intern={props.intern} issue={issue()} edit={() => setEditing(true)} onOpen={props.onOpen} onOpenPr={props.onOpenPr} />}>
            <IssueEditor intern={props.intern} issue={issue()} embedded close={() => setEditing(false)} />
          </Show>
        </div>
      )}
    </Show>
  );
}
function ownerValue(details: IssueDetails) { const owner=details.owner;return owner?.type === "thread" ? `thread:${owner.chatId}` : ownerIsIntern(owner?.type) ? "intern" : owner?.type ?? (details.assigned ? "intern" : "none"); }
const ownerPatch = (value: string): Pick<IssueDetails, "owner" | "assigned"> => ({
  owner: value === "none" ? undefined : value.startsWith("thread:") ? { type: "thread", chatId: value.slice(7) } : { type: value as "user" | "intern" },
  assigned: value === "intern" || value.startsWith("thread:"),
});
const ownerOptions = (intern: Intern) => [
  { value: "none", label: "Unassigned" }, { value: "user", label: "You" }, { value: "intern", label: intern.config.name },
  ...intern.workers.map(worker => ({ value: `thread:${worker.chatId}`, label: workerLabel(intern, worker.chatId) })),
];
const priorityOptions = priorities.map(value => ({ value, label: value[0]!.toUpperCase() + value.slice(1) }));
/** Its thread waits for a slot, so it isn't running yet. */
export const isQueued = (intern: Intern, issue: InternIssue) => {
  const owner = issue.details.owner;
  return owner?.type === "thread" && intern.workers.some(w => w.chatId === owner.chatId && w.queuePosition !== undefined);
};
export function IssueEditor(props: {
  intern: Intern;
  issue?: InternIssue;
  onSave?: (id:string)=>void;
  embedded?: boolean;
  close: () => void;
}) {
  const id = untrack(() => props.issue?.id) ?? uuid();
  const [draft, setDraft] = createSignal<IssueDetails>(() =>
    untrack(() =>
      props.issue
        ? structuredClone(snapshot(props.issue.details))
        : ({
            title: "",
            description: "",
            status: "backlog",
            priority: "normal",
            assigned: false,
            dueDate: null,
            labels: [],
            relations: [],
          } as IssueDetails),
    ),
  );
  const change = <K extends keyof IssueDetails>(
    key: K,
    value: IssueDetails[K],
  ) => setDraft((d) => ({ ...d, [key]: value }));
  const form = () => (
      <form
        class="zp-form"
        onSubmit={async (e) => {
          e.preventDefault();
          if (!draft().title.trim()) return;
          try {
            await command(props.intern.id, {
              type: props.issue ? "editIssue" : "createIssue",
              issueId: id,
              details: { ...draft(), title: draft().title.trim() },
            });
            props.onSave?.(id);
            props.close();
          } catch {
            /* shared alert */
          }
        }}
      >
        <label>
          Title
          <input
            required
            value={draft().title}
            onInput={(e) => change("title", e.currentTarget.value)}
          />
        </label>
        <label>
          Description
          <textarea
            rows={6}
            value={draft().description}
            onInput={(e) => change("description", e.currentTarget.value)}
          />
        </label>
        <div class="zp-form-grid">
          <label>
            Status
            <InternSelect label="Issue status" value={draft().status} onChange={value => change("status", value as IssueStatus)} options={statusOptions()} />
          </label>
          <label>
            Priority
            <InternSelect label="Issue priority" value={draft().priority} onChange={value => change("priority", value as IssuePriority)} options={priorityOptions} />
          </label>
          <label>
            Due date
            <input
              type="date"
              value={draft().dueDate ?? ""}
              onInput={(e) => change("dueDate", e.currentTarget.value || null)}
            />
          </label>
          <label>
            Labels
            <input
              value={draft().labels.join(", ")}
              onChange={(e) =>
                change(
                  "labels",
                  e.currentTarget.value
                    .split(",")
                    .map((s) => s.trim())
                    .filter(Boolean),
                )
              }
              placeholder="bug, release"
            />
          </label>
        </div>
        <label>Owner<InternSelect label="Issue owner" value={ownerValue(draft())} options={ownerOptions(props.intern)} onChange={value => setDraft(draft => ({ ...draft, ...ownerPatch(value) }))} /></label>
        <label>Parent issue<InternSelect label="Parent issue" value={draft().parent ?? ""} options={[{value:"",label:"No parent"},...props.intern.issues.filter(issue=>issue.id!==id).map(issue=>({value:issue.id,label:`ZAP-${issue.number} · ${issue.details.title}`}))]} onChange={value=>change("parent",value || undefined)} /></label>
        <label>Done when<textarea rows={2} placeholder="What needs to be true to close this issue?" value={draft().doneCriteria ?? ""} onInput={e => change("doneCriteria",e.currentTarget.value)} /></label>
        <label>Out of scope<textarea rows={2} placeholder="What should this task leave alone?" value={draft().outOfScope ?? ""} onInput={e => change("outOfScope",e.currentTarget.value)} /></label>
        <fieldset>
          <legend>Related issues</legend>
          <For each={props.intern.issues.filter((i) => i.id !== id)}>
            {(i) => (
              <label class="zp-check">
                <input
                  type="checkbox"
                  checked={draft().relations.includes(i.id)}
                  onChange={(e) =>
                    change(
                      "relations",
                      e.currentTarget.checked
                        ? [...draft().relations, i.id]
                        : draft().relations.filter((r) => r !== i.id),
                    )
                  }
                />
                #{i.number} {i.details.title}
              </label>
            )}
          </For>
        </fieldset>
        <Show when={commandState.error}>
          <p class="zp-error" role="alert">
            {commandState.error}
          </p>
        </Show>
        <div class="zp-form-actions">
          <Button type="button" onClick={props.close}>Cancel</Button>
          <Button type="submit" variant="primary" disabled={commandState.busy || !draft().title.trim()}>
            {props.issue ? "Save issue" : "Add task"}
          </Button>
        </div>
      </form>
  );
  return <Show when={!props.embedded} fallback={form()}><Dialog open onOpenChange={open => { if (!open) props.close(); }} title={props.issue ? "Edit issue" : "New task"}>{form()}</Dialog></Show>;
}

// Whether an issue's details are open; the next issue opens the same way.
const [detailed, setDetailed] = createSignal(false);

function Property(props: { label: string; children: JSX.Element }) {
  return <div class="zp-prop"><span>{props.label}</span><div>{props.children}</div></div>;
}

function IssueDetail(props: { intern: Intern; issue: InternIssue; edit: () => void; onOpen: (id: string) => void; onOpenPr: (url: string, chatId: string) => void }) {
  const [url, setUrl] = createSignal<string | null>(null);
  const [delegating, setDelegating] = createSignal(false);
  const [action, setAction] = createSignal<"ask" | "close" | null>(null);
  const [note, setNote] = createSignal("");
  const [recommendation, setRecommendation] = createSignal("");
  const [outcome, setOutcome] = createSignal<"merged" | "dropped">("merged");
  const details = () => props.issue.details;
  const closed = () => details().status === "done" || details().status === "canceled";
  const save = (patch: Partial<IssueDetails>) => act(props.intern.id, { type: "editIssue", issueId: props.issue.id, details: { ...structuredClone(snapshot(details())), ...patch } });
  const linkable = () => props.intern.workers.filter(w => !props.issue.threads.includes(w.chatId));
  const link = (event: SubmitEvent) => {
    event.preventDefault();
    const value = url()?.trim() ?? "";
    if (!/^https?:\/\//.test(value)) return;
    act(props.intern.id, { type: "linkIssuePullRequest", issueId: props.issue.id, url: value, title: "" });
    setUrl(null);
  };
  const start = (kind: "ask" | "close") => { setNote(""); setRecommendation(""); setAction(kind); };
  const finish = async (event: SubmitEvent) => {
    event.preventDefault();
    if (action() === "ask" && !note().trim()) return;
    try {
      await command(props.intern.id, action() === "ask"
        ? { type: "askUser", issueId: props.issue.id, question: note().trim(), recommendation: recommendation().trim() || undefined }
        : { type: "closeIssue", issueId: props.issue.id, outcome: outcome(), note: note().trim() });
      setAction(null);
    } catch {
      /* shared alert */
    }
  };
  return (
    <div class="zp-issue-detail">
      <div class="zp-issue-head">
        <h2>{details().title}</h2>
        <Menu placement="bottom-end" trigger={attrs => <IconButton {...attrs} size="sm" icon="more-horizontal" iconSize={14} label="Issue actions" />}
          items={[
            { label: "Edit issue", icon: "pen", onSelect: props.edit },
            { label: "Start task", icon: "chat-round-line", disabled: closed(), onSelect: () => setDelegating(true) },
            { label: "Link pull request", icon: "pull-request", onSelect: () => setUrl("") },
            { label: "Ask you", icon: "info-circle", disabled: closed(), onSelect: () => start("ask") },
            { label: "Close issue", icon: "check-circle", disabled: closed(), onSelect: () => start("close") },
          ]} />
      </div>
      <p class="zp-issue-sub">ZAP-{props.issue.number}<i aria-hidden="true" />{shortAge(props.issue.createdAt) === "now" ? "just now" : `${shortAge(props.issue.createdAt)} ago`}<Show when={isQueued(props.intern, props.issue)}><i aria-hidden="true" />Queued</Show></p>
      <Property label="Status"><InternSelect quiet label="Issue status" value={details().status} onChange={value => save({ status: value as IssueStatus })} options={statusOptions()} /></Property>
      <Show when={details().description.trim()}><div class="zp-issue-body"><Markdown text={details().description} live={false} /></div></Show>
      <button type="button" class="zp-disclosure" aria-expanded={detailed() ? "true" : "false"} onClick={() => setDetailed(open => !open)}>Details<Icon name={detailed() ? "alt-arrow-down" : "alt-arrow-right"} size={11} /></button>
      <Show when={detailed()}>
        <div class="zp-props">
          <Property label="Priority"><InternSelect quiet label="Issue priority" value={details().priority} onChange={value => save({ priority: value as IssuePriority })} options={priorityOptions} /></Property>
          <Property label="Owner"><InternSelect quiet label="Issue owner" value={ownerValue(details())} onChange={value => save(ownerPatch(value))} options={ownerOptions(props.intern)} /></Property>
          <Show when={details().dueDate}><Property label="Due">{details().dueDate}</Property></Show>
          <Show when={details().labels.length}><Property label="Labels"><For each={details().labels}>{label => <span class="zp-label">{label}</span>}</For></Property></Show>
          <Show when={details().parent}>{parent => <Property label="Parent"><button type="button" class="zp-link" onClick={() => props.onOpen(parent())}>{props.intern.issues.find(i => i.id === parent())?.details.title ?? parent()}</button></Property>}</Show>
          <Show when={details().relations.length}><Property label="Related"><For each={details().relations}>{id => <button type="button" class="zp-link" onClick={() => props.onOpen(id)}>{props.intern.issues.find(i => i.id === id)?.details.title ?? id}</button>}</For></Property></Show>
          <Show when={details().doneCriteria}>{text => <Property label="Done when"><Markdown text={text()} live={false} /></Property>}</Show>
          <Show when={details().outOfScope}>{text => <Property label="Out of scope"><Markdown text={text()} live={false} /></Property>}</Show>
          <Property label="Threads">
            <For each={props.issue.threads}>
              {id => (
                <span class="zp-linked">
                  <button type="button" class="zp-link zp-issue-thread" onClick={() => openThread(props.intern, id)}><ThreadMarkIcon mark={workerMark(props.intern, id)} />{workerLabel(props.intern, id)}</button>
                  <button type="button" class="zp-icon-button" aria-label={`Unlink ${workerLabel(props.intern, id)}`} title="Unlink" onClick={() => act(props.intern.id, { type: "unlinkIssueThread", issueId: props.issue.id, chatId: id })}><Icon name="close" size={11} /></button>
                </span>
              )}
            </For>
            <Show when={linkable().length}>
              <InternSelect quiet label="Link a thread" value="" options={[{ value: "", label: "Link a thread", icon: "plus" }, ...linkable().map(w => ({ value: w.chatId, label: workerLabel(props.intern, w.chatId), icon: "chat-round-line" }))]}
                onChange={chatId => { if (chatId) act(props.intern.id, { type: "linkIssueThread", issueId: props.issue.id, chatId }); }} />
            </Show>
            <Show when={!props.issue.threads.length && !linkable().length}><span class="zp-muted">None</span></Show>
          </Property>
        </div>
      </Show>
      <For each={props.issue.pullRequests}>
        {pr => (
          <span class="zp-linked">
            <button type="button" class="zp-link zp-issue-thread" onClick={() => props.onOpenPr(pr.url, props.issue.threads[0] ?? props.intern.coordinatorChatId)}><Icon name="pull-request" size={13} />{pr.title || pr.url}</button>
            <button type="button" class="zp-icon-button" aria-label="Unlink pull request" title="Unlink" onClick={() => act(props.intern.id, { type: "unlinkIssuePullRequest", issueId: props.issue.id, url: pr.url })}><Icon name="close" size={11} /></button>
          </span>
        )}
      </For>
      <Conversation intern={props.intern} issue={props.issue} onOpenPr={props.onOpenPr} />
      <Dialog open={url() !== null} onOpenChange={open => { if (!open) setUrl(null); }} title="Link pull request">
        <form class="zp-form" onSubmit={link}>
          <label>Address<input type="url" required autofocus aria-label="Pull request URL" placeholder="https://github.com/…/pull/12" value={url() ?? ""} onInput={e => setUrl(e.currentTarget.value)} /></label>
          <div class="zp-form-actions"><Button type="button" onClick={() => setUrl(null)}>Cancel</Button><Button type="submit" variant="primary" disabled={commandState.busy}>Link</Button></div>
        </form>
      </Dialog>
      <Dialog open={!!action()} onOpenChange={open => { if (!open) setAction(null); }} title={action() === "ask" ? "Ask you" : "Close issue"}>
        <form class="zp-form" onSubmit={event => void finish(event)}>
          <Show when={action() === "close"}><label>Outcome<InternSelect label="Close outcome" value={outcome()} onChange={value => setOutcome(value as "merged" | "dropped")} options={[{ value: "merged", label: "Completed / merged" }, { value: "dropped", label: "Dropped" }]} /></label></Show>
          <label>{action() === "ask" ? "Question" : "Closing note"}<textarea required={action() === "ask"} value={note()} onInput={event => setNote(event.currentTarget.value)} /></label>
          <Show when={action() === "ask"}><label>Recommendation<textarea value={recommendation()} onInput={event => setRecommendation(event.currentTarget.value)} /></label></Show>
          <div class="zp-form-actions"><Button type="button" onClick={() => setAction(null)}>Cancel</Button><Button type="submit" variant="primary" disabled={commandState.busy || (action() === "ask" && !note().trim())}>{action() === "ask" ? "Send question" : "Close issue"}</Button></div>
        </form>
      </Dialog>
      <Show when={delegating()}><WorkerDialog intern={props.intern} mode="delegate" issueId={props.issue.id} close={() => setDelegating(false)} /></Show>
    </div>
  );
}
