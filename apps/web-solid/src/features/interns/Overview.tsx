// The Intern's Overview: who it is, then what needs the person, its work, its live threads and its files, each folding on its own.
// Mirrors the native Overview in crates/viewport/src/intern_issues.rs.
import { createSignal, For, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import { state } from "@/core/store";
import type { Intern } from "@/core/intern-types";
import { now } from "@/features/sidebar/util";
import { Icon } from "@/ui/Icon";
import { Dialog } from "@/ui/primitives";
import { Automations } from "./Automations";
import { Avatar, avatarOf, moodOf } from "./Avatar";
import { computerOf } from "./cloud";
import { overviewStatus } from "./cloud-model";
import { Decision } from "./Decision";
import { IssueEditor } from "./Issue";
import { overviewFiles, overviewIssues, overviewNeedsYou, overviewThreadShown, toggleSection } from "./issues-model";
import { showPage } from "./panel";
import { openThread, resources, setTab, statusLabel, workerLabel, workerMark } from "./state";
import { THREAD_LOOKS } from "./thread-model";
import { ThreadMarkIcon } from "./ThreadMark";
import { IssueRow } from "./Work";

const SHOWN = 5;
// Folded sections outlive tab switches, like the native panel's.
const [folded, setFolded] = createSignal<string[]>([]);

function Section(props: { title: string; count: number; action?: JSX.Element; children: JSX.Element }) {
  const closed = () => folded().includes(props.title);
  return (
    <section class="zp-ov-section" data-section={props.title}>
      <div class="zp-ov-header">
        <button type="button" class="zp-ov-toggle" aria-expanded={closed() ? "false" : "true"} onClick={() => setFolded(toggleSection(folded(), props.title))}>
          <span>{props.title}</span>
          <span class="zp-ov-count">{props.count}</span>
          <Icon name={closed() ? "alt-arrow-right" : "alt-arrow-down"} size={11} />
        </button>
        {props.action}
      </div>
      <Show when={!closed()}><div class="zp-ov-rows">{props.children}</div></Show>
    </section>
  );
}

function Hero(props: { intern: Intern }) {
  const working = () => props.intern.workers.filter(w => w.queuePosition === undefined && state.sessions[w.chatId]?.status === "working").length;
  const line = () => overviewStatus(props.intern, working(), statusLabel(props.intern.status), computerOf(props.intern.id));
  return (
    <div class="zp-hero">
      <Avatar avatar={avatarOf(props.intern)} image={props.intern.config.avatarImage} size={64} mood={moodOf(props.intern, now())} />
      <h2>{props.intern.config.name}</h2>
      <Show when={line().text}>
        <span class="zp-overview-status" data-status={props.intern.status} data-danger={line().danger ? "true" : undefined}><Show when={line().dot}><i /></Show>{line().text}</span>
      </Show>
      <Show when={props.intern.config.purpose.trim()}><p title={props.intern.config.purpose}>{props.intern.config.purpose}</p></Show>
      <Show when={props.intern.config.repositories.length}>
        <div class="zp-repository-chips">
          <For each={props.intern.config.repositories}>{repo => <span><Icon name="folder" size={13} />{state.spaces[repo.spaceId]?.name ?? state.spaces[repo.spaceId]?.path ?? repo.spaceId}</span>}</For>
        </div>
      </Show>
    </div>
  );
}

export function Overview(props: { intern: Intern; onOpenIssue: (id: string) => void }) {
  const [decision, setDecision] = createSignal<string | null>(null);
  const [adding, setAdding] = createSignal(false);
  const needs = () => overviewNeedsYou(props.intern);
  const open = () => overviewIssues(props.intern.issues);
  // A thread on open work is already told by its issue.
  const threads = () => props.intern.workers.filter(w => overviewThreadShown(workerMark(props.intern, w.chatId)) && !open().some(i => i.threads.includes(w.chatId)));
  const files = () => (resources.id === props.intern.id ? overviewFiles(resources.files) : []);
  return (
    <>
      <Hero intern={props.intern} />
      <div class="zp-ov">
        <Show when={needs().length}>
          <Section title="Needs you" count={needs().length}>
            <For each={needs()}>
              {row => row.kind === "issue" ? <IssueRow intern={props.intern} issue={row.issue} onOpen={props.onOpenIssue} /> : (
                <button type="button" class="zp-line" data-kind="decision" onClick={() => setDecision(row.decision.id)}>
                  <Icon name="alert-circle-filled" size={13} class="zp-needs-glyph" /><span class="zp-line-title">{row.decision.question}</span>
                </button>
              )}
            </For>
          </Section>
        </Show>
        <Section title="Work" count={open().length} action={<>
          <button type="button" class="zp-ov-action" onClick={() => setTab("issues")}>View all</button>
          <button type="button" class="zp-ov-action" aria-label="New task" title="New task" onClick={() => setAdding(true)}><Icon name="plus" size={13} /></button>
        </>}>
          <For each={open().slice(0, SHOWN)} fallback={<p class="zp-ov-empty">{props.intern.issues.length ? "No open work." : "Ask in chat or add a task here."}</p>}>
            {issue => <IssueRow intern={props.intern} issue={issue} onOpen={props.onOpenIssue} />}
          </For>
        </Section>
        <Show when={threads().length}>
          <Section title="Threads" count={threads().length}>
            <For each={threads()}>{w => {
              const mark = () => workerMark(props.intern, w.chatId);
              return <button type="button" class="zp-line" data-mark={mark()} onClick={() => openThread(props.intern, w.chatId)}><ThreadMarkIcon mark={mark()} /><span class="zp-line-title">{workerLabel(props.intern, w.chatId)}</span><small>{THREAD_LOOKS[mark()].label}</small></button>;
            }}</For>
          </Section>
        </Show>
        <Show when={files().length}>
          <Section title="Drive" count={files().length}>
            <For each={files()}>{f => <button type="button" class="zp-line" onClick={() => showPage(props.intern.id, { kind: "file", path: f.path })}><Icon name="document" size={13} /><span class="zp-line-title">{f.path}</span></button>}</For>
          </Section>
        </Show>
      </div>
      <Automations intern={props.intern} />
      <Show when={adding()}><IssueEditor intern={props.intern} close={() => setAdding(false)} onSave={props.onOpenIssue} /></Show>
      <Show when={props.intern.decisions.find(item => item.id === decision() && item.answer === null)}>
        {item => <Dialog open onOpenChange={next => { if (!next) setDecision(null); }} title="Needs your decision"><Decision intern={props.intern} decision={item()} onDone={() => setDecision(null)} /></Dialog>}
      </Show>
    </>
  );
}
