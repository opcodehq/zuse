import { Icon } from "@/ui/Icon";
import { ISSUE_STATUS_LABELS, ISSUE_STATUS_ORDER, StatusIcon } from "@/ui/StatusIcon";
import { InternSelect } from "./Controls";
import {
  createMemo,
  createEffect,
  createSignal,
  For,
  Show,
  snapshot,
  untrack,
} from "solid-js";
import { openChat } from "@/core/view";
import { ownerIsIntern } from "@/core/intern-legacy";
import { uuid } from "@/core/util";
import type {
  Intern,
  InternIssue,
  IssueDetails,
  IssueStatus,
  IssuePriority,
} from "@/core/intern-types";
import { Button, Dialog } from "@/ui/primitives";
import { Markdown } from "@/features/transcript/Markdown";
import { WorkerDialog } from "./Threads";
import { Conversation } from "./Conversation";
import { act, command, commandState, workerLabel, workerMark } from "./state";
import { overviewIssues } from "./issues-model";
import { ThreadMarkIcon } from "./ThreadMark";
const statusOptions = () => ISSUE_STATUS_ORDER.map(value => ({ value, label: ISSUE_STATUS_LABELS[value], glyph: () => <StatusIcon status={value} /> }));
const priorities: IssuePriority[] = ["urgent", "high", "normal", "low"];
export function Issues(props: { intern: Intern; compact?: boolean; onOpen?: (id:string)=>void }) {
  const [filter, setFilter] = createSignal("open");
  const [query, setQuery] = createSignal("");
  const [selected, setSelected] = createSignal<string | null>(null);
  const [editing, setEditing] = createSignal(false);
  const [creating, setCreating] = createSignal(false);
  createEffect(() => props.intern.id, () => { setSelected(null); setEditing(false); setCreating(false); setQuery(""); });
  const issue = () => props.intern.issues.find((i) => i.id === selected());
  const filtered = createMemo(() =>
    props.intern.issues
      .filter(
        (i) =>
          (filter() === "all" ||
            (filter() === "open" &&
              !["done", "canceled"].includes(i.details.status)) ||
            filter() === i.details.status) &&
          `${i.number} ${i.details.title} ${i.details.description} ${i.details.labels.join(" ")}`
            .toLowerCase()
            .includes(query().toLowerCase()),
      )
      .sort(
        (a, b) =>
          priorities.indexOf(a.details.priority) -
          priorities.indexOf(b.details.priority),
      ),
  );
  return (
    <>
      <Show when={!props.compact}>
        <div class="zp-section-heading">
          <h3>Issues</h3>
          <Button size="sm" variant="primary" onClick={() => setCreating(true)}>
            New issue
          </Button>
        </div>
        <div class="zp-filters">
          <label class="zp-search"><Icon name="palette-search" size={14} /><input
            aria-label="Search Intern issues"
            placeholder="Search issues…"
            value={query()}
            onInput={(e) => setQuery(e.currentTarget.value)}
          /></label>
          <InternSelect label="Issue status filter" value={filter()} onChange={setFilter} options={[{value:"open",label:"Open issues"},{value:"all",label:"All issues"},...statusOptions()]} />
        </div>
      </Show>
      <Show when={!props.compact}><div class="zp-list-summary">{filtered().length} {filtered().length === 1 ? "issue" : "issues"}<Show when={query() || filter() !== "open"}><button type="button" class="zp-link" onClick={() => { setQuery(""); setFilter("open"); }}>Clear filters</button></Show></div></Show>
      <div class="zp-issue-list"><For each={props.compact ? overviewIssues(props.intern.issues).slice(0, 5) : filtered()} fallback={<div class="zp-list-empty"><Icon name="list" size={24} /><strong>{props.intern.issues.length ? "No matching issues" : "A clear place for the next task"}</strong><p>{props.intern.issues.length ? "Try another search or status." : "Track tasks, decisions, and progress with your Intern."}</p><Show when={!props.compact && !props.intern.issues.length}><Button size="sm" onClick={() => setCreating(true)}>Create an issue</Button></Show></div>}>
        {issue => <button type="button" class="zp-issue-row" onClick={() => { if(props.onOpen) props.onOpen(issue.id); else {setEditing(false);setSelected(issue.id);} }}>
          <span class="zp-issue-status" title={issueStatus(props.intern,issue)}><StatusIcon status={issue.details.status} /></span>
          <div class="zp-issue-content"><div class="zp-issue-title"><span class="zp-issue-number">ZAP-{issue.number}</span><strong>{issue.details.title}</strong></div><div class="zp-issue-meta"><span>{issueStatus(props.intern,issue)}</span><span data-priority={issue.details.priority}>{issue.details.priority}</span><Show when={issue.details.owner || issue.details.assigned}><span>{ownerLabel(props.intern,issue)}</span></Show><Show when={issue.details.dueDate}><span>Due {issue.details.dueDate}</span></Show><For each={issue.details.labels}>{label => <span class="zp-label">{label}</span>}</For></div></div>
          <Icon name="alt-arrow-right" size={12} class="zp-issue-chevron" />
        </button>}
      </For></div>
      <Show when={creating()}>
        <IssueEditor intern={props.intern} close={() => setCreating(false)} onSave={props.onOpen} />
      </Show>
      <Show when={issue()}>
        {(value) => (
          <Dialog
            open
            onOpenChange={(open) => {
              if (!open) { setSelected(null); setEditing(false); }
            }}
            title={editing() ? "Edit issue" : `#${value().number} ${value().details.title}`}
          >
            <Show when={editing()} fallback={<IssueDetail intern={props.intern} issue={value()} edit={() => setEditing(true)} />}>
              <IssueEditor intern={props.intern} issue={value()} embedded close={() => setEditing(false)} />
            </Show>
          </Dialog>
        )}
      </Show>

    </>
  );
}
export function IssuePage(props: { intern: Intern; id: string; onOpen: (id:string)=>void; onOpenPr?: (url:string,chatId:string)=>void }) {
  const [editing,setEditing]=createSignal(false);
  createEffect(()=>props.id,()=>{ setEditing(false); });
  const issue=()=>props.intern.issues.find(issue=>issue.id===props.id);
  return <Show when={issue()} fallback={<p class="zp-muted">This issue is no longer available.</p>}>{issue=><div class="zp-issue-page"><div class="zp-issue-page-title"><span>ZAP-{issue().number}</span><h2>{issue().details.title}</h2></div><Show when={editing()} fallback={<IssueDetail intern={props.intern} issue={issue()} edit={()=>setEditing(true)} onOpen={props.onOpen} onOpenPr={props.onOpenPr} />}><IssueEditor intern={props.intern} issue={issue()} embedded close={()=>setEditing(false)} /></Show></div>}</Show>;
}
function ownerValue(details: IssueDetails) { const owner=details.owner;return owner?.type === "thread" ? `thread:${owner.chatId}` : ownerIsIntern(owner?.type) ? "intern" : owner?.type ?? (details.assigned ? "intern" : "none"); }
export function ownerLabel(intern: Intern, issue: InternIssue) {
  const owner=issue.details.owner;
  return owner?.type === "user" ? "You" : owner?.type === "thread" ? workerLabel(intern,owner.chatId) : ownerIsIntern(owner?.type) || issue.details.assigned ? intern.config.name : "Unassigned";
}
function issueStatus(intern: Intern, issue: InternIssue) {
  const owner=issue.details.owner;
  const worker=owner?.type === "thread" ? intern.workers.find(worker=>worker.chatId===owner.chatId) : undefined;
  return worker?.queuePosition !== undefined ? "Queued" : ISSUE_STATUS_LABELS[issue.details.status];
}
function IssueEditor(props: {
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
            <InternSelect label="Issue priority" value={draft().priority} onChange={value => change("priority", value as IssuePriority)} options={priorities.map(value => ({value,label:value[0]!.toUpperCase()+value.slice(1)}))} />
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
        <label>Owner<InternSelect label="Issue owner" value={ownerValue(draft())} options={[{value:"none",label:"Unassigned"},{value:"user",label:"You"},{value:"intern",label:props.intern.config.name},...props.intern.workers.map(worker=>({value:`thread:${worker.chatId}`,label:workerLabel(props.intern,worker.chatId)}))]} onChange={value => setDraft(draft=>({...draft,owner:value === "none" ? undefined : value.startsWith("thread:") ? {type:"thread",chatId:value.slice(7)} : {type:value as "user"|"intern"},assigned:value === "intern" || value.startsWith("thread:")}))} /></label>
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
          <Button onClick={props.close}>Cancel</Button>
          <Button type="submit" variant="primary" disabled={commandState.busy || !draft().title.trim()}>
            Save issue
          </Button>
        </div>
      </form>
  );
  return <Show when={!props.embedded} fallback={form()}><Dialog open onOpenChange={open => { if (!open) props.close(); }} title={props.issue ? "Edit issue" : "New issue"}>{form()}</Dialog></Show>;
}

function IssueDetail(props: {
  intern: Intern;
  issue: InternIssue;
  edit: () => void;
  onOpen?: (id:string)=>void;
  onOpenPr?: (url:string,chatId:string)=>void;
}) {
  const [link, setLink] = createSignal("");
  const [url, setUrl] = createSignal("");
  const [delegating, setDelegating] = createSignal(false);
  const [action,setAction]=createSignal<"ask"|"close"|null>(null);
  const [note,setNote]=createSignal("");
  const [recommendation,setRecommendation]=createSignal("");
  const [outcome,setOutcome]=createSignal<"merged"|"dropped">("merged");
  return (
    <div class="zp-issue-detail">
      <div class="zp-section-heading">
        <span class="zp-issue-detail-status">
          <StatusIcon status={props.issue.details.status} />
          {issueStatus(props.intern,props.issue)} ·{" "}
          {props.issue.details.priority}
          {` · ${ownerLabel(props.intern,props.issue)}`}
        </span>
        <Button size="sm" onClick={props.edit}>
          Edit issue
        </Button>
      </div>
      <Markdown text={props.issue.details.description} live={false} />
      <Show when={props.issue.details.doneCriteria}><h3>Done when</h3><Markdown text={props.issue.details.doneCriteria!} live={false} /></Show>
      <Show when={props.issue.details.outOfScope}><h3>Out of scope</h3><Markdown text={props.issue.details.outOfScope!} live={false} /></Show>
      <Show when={props.issue.details.dueDate}>
        <p>Due {props.issue.details.dueDate}</p>
      </Show>
      <Show when={props.issue.details.labels.length}>
        <p>{props.issue.details.labels.join(" · ")}</p>
      </Show>
      <For each={props.issue.details.relations}>
        {(id) => (
          <button type="button" class="zp-link" onClick={()=>props.onOpen?.(id)}>Related: {props.intern.issues.find(issue=>issue.id===id)?.details.title ?? id}</button>
        )}
      </For>
      <Show when={props.issue.details.parent}><button type="button" class="zp-link" onClick={()=>props.onOpen?.(props.issue.details.parent!)}>Parent: {props.intern.issues.find(issue=>issue.id===props.issue.details.parent)?.details.title ?? props.issue.details.parent}</button></Show>
      <Show when={!["done","canceled"].includes(props.issue.details.status)}><div class="zp-issue-actions"><Button size="sm" onClick={()=>{setNote("");setRecommendation("");setAction("ask");}}>Ask you</Button><Button size="sm" onClick={()=>{setNote("");setAction("close");}}>Close issue</Button></div></Show>
      <h3>Threads</h3>
      <For each={props.issue.threads}>
        {(id) => (
          <div class="zp-section-heading">
            <button class="zp-link zp-issue-thread" onClick={() => openChat(id)}>
              <ThreadMarkIcon mark={workerMark(props.intern, id)} />
              {workerLabel(props.intern, id)}
            </button>
            <Button
              size="sm"
              onClick={() =>
                act(props.intern.id, {
                  type: "unlinkIssueThread",
                  issueId: props.issue.id,
                  chatId: id,
                })
              }
            >
              Unlink
            </Button>
          </div>
        )}
      </For>
      <div class="zp-filters">
        <InternSelect label="Link issue thread" value={link()} onChange={setLink} options={[{value:"",label:"Choose a worker thread"},...props.intern.workers.filter(worker => !props.issue.threads.includes(worker.chatId)).map(worker => ({value:worker.chatId,label:workerLabel(props.intern,worker.chatId),icon:"chat-round-line"}))]} />
        <Button
          disabled={!link() || commandState.busy}
          onClick={() =>
            act(props.intern.id, {
              type: "linkIssueThread",
              issueId: props.issue.id,
              chatId: link(),
            })
          }
        >
          Link
        </Button>
        <Button
          disabled={!props.issue.details.assigned}
          onClick={() => setDelegating(true)}
        >
          Start task
        </Button>
      </div>
      <h3>Pull requests</h3>
      <For each={props.issue.pullRequests}>
        {(pr) => (
          <div class="zp-section-heading">
            <a
              href={/^https?:\/\//.test(pr.url) ? pr.url : undefined}
              target={props.onOpenPr ? undefined : "_blank"}
              rel="noreferrer"
              onClick={event=>{if(props.onOpenPr && /^https?:\/\//.test(pr.url)){event.preventDefault();props.onOpenPr(pr.url,props.issue.threads[0] ?? props.intern.coordinatorChatId);}}}
            >
              {pr.title || pr.url}
            </a>
            <Button
              size="sm"
              onClick={() =>
                act(props.intern.id, {
                  type: "unlinkIssuePullRequest",
                  issueId: props.issue.id,
                  url: pr.url,
                })
              }
            >
              Unlink
            </Button>
          </div>
        )}
      </For>
      <form
        class="zp-filters"
        onSubmit={(e) => {
          e.preventDefault();
          if (/^https?:\/\//.test(url()))
            act(props.intern.id, {
              type: "linkIssuePullRequest",
              issueId: props.issue.id,
              url: url(),
              title: "",
            });
        }}
      >
        <input
          type="url"
          required
          aria-label="Pull request URL"
          placeholder="Pull request URL"
          value={url()}
          onInput={(e) => setUrl(e.currentTarget.value)}
        />
        <Button type="submit" disabled={commandState.busy}>
          Link PR
        </Button>
      </form>
      <h3>Conversation</h3>
      <Conversation intern={props.intern} issue={props.issue} onOpenPr={props.onOpenPr} />
      <Dialog open={!!action()} onOpenChange={open=>{if(!open)setAction(null);}} title={action() === "ask" ? "Ask you" : "Close issue"}>
        <form class="zp-form" onSubmit={async event=>{event.preventDefault();if(action() === "ask" && !note().trim())return;try {await command(props.intern.id,action() === "ask" ? {type:"askUser",issueId:props.issue.id,question:note().trim(),recommendation:recommendation().trim() || undefined} : {type:"closeIssue",issueId:props.issue.id,outcome:outcome(),note:note().trim()});setAction(null);}catch{/* shared command alert */}}}>
          <Show when={action() === "close"}><label>Outcome<InternSelect label="Close outcome" value={outcome()} onChange={value=>setOutcome(value as "merged"|"dropped")} options={[{value:"merged",label:"Completed / merged"},{value:"dropped",label:"Dropped"}]} /></label></Show>
          <label>{action() === "ask" ? "Question" : "Closing note"}<textarea required={action() === "ask"} value={note()} onInput={event=>setNote(event.currentTarget.value)} /></label>
          <Show when={action() === "ask"}><label>Recommendation<textarea value={recommendation()} onInput={event=>setRecommendation(event.currentTarget.value)} /></label></Show>
          <div class="zp-form-actions"><Button onClick={()=>setAction(null)}>Cancel</Button><Button type="submit" variant="primary" disabled={commandState.busy || (action() === "ask" && !note().trim())}>{action() === "ask" ? "Send question" : "Close issue"}</Button></div>
        </form>
      </Dialog>
      <Show when={delegating()}>
        <WorkerDialog
          intern={props.intern}
          mode="delegate"
          issueId={props.issue.id}
          close={() => setDelegating(false)}
        />
      </Show>
    </div>
  );
}
