// The Intern's Overview: who it is, what needs the person, how far the work is, then what it is working on.
// Mirrors the native Overview in crates/ui/src/shell/interns/overview.rs.
import { createSignal, For, Show } from "solid-js";
import { state } from "@/core/store";
import type { Intern } from "@/core/intern-types";
import { now } from "@/features/sidebar/util";
import { Icon } from "@/ui/Icon";
import { Automations } from "./Automations";
import { Avatar, avatarOf, moodOf } from "./Avatar";
import { onOwnColor } from "./mascot-motion";
import { computerOf } from "./cloud";
import { needsCount, overviewStatus } from "./cloud-model";
import { documentPreview } from "./files-model";
import { IssueEditor } from "./Issue";
import { overviewIssues, overviewThreadShown, progressOf } from "./issues-model";
import { Chip, Heading, Progress } from "./panel-parts";
import { openThread, statusLabel, workerLabel, workerMark } from "./state";
import { THREAD_LOOKS } from "./thread-model";
import { ThreadMarkIcon } from "./ThreadMark";
import { IssueRow, showWork } from "./Work";

const SHOWN = 5;

function Stage(props: { intern: Intern }) {
  const working = () => props.intern.workers.filter(w => w.queuePosition === undefined && state.sessions[w.chatId]?.status === "working").length;
  const line = () => overviewStatus(props.intern, working(), statusLabel(props.intern.status), computerOf(props.intern.id));
  return (
    <div class="zp-front">
      <div class="zp-front-face"><Avatar avatar={avatarOf(props.intern)} image={props.intern.config.avatarImage} size={148} mood={onOwnColor(moodOf(props.intern, now()))} /></div>
      <h2 title={props.intern.config.name}>{props.intern.config.name}</h2>
      <p>{line().text || documentPreview(props.intern.config.purpose)}</p>
    </div>
  );
}

export function Overview(props: { intern: Intern; onOpenIssue: (id: string) => void }) {
  const [adding, setAdding] = createSignal(false);
  const needs = () => needsCount(props.intern);
  const progress = () => progressOf(props.intern.issues);
  const open = () => overviewIssues(props.intern.issues);
  // A thread on open work is already told by its issue.
  const threads = () => props.intern.workers.filter(w => overviewThreadShown(workerMark(props.intern, w.chatId)) && !open().some(i => i.threads.includes(w.chatId)));
  const add = () => <Chip icon="plus" label="New task" onClick={() => setAdding(true)} />;
  return (
    <>
      <Stage intern={props.intern} />
      <div class="zp-ov">
        <Show when={needs() || progress().total} fallback={
          <div class="zp-tile zp-start"><p>Ask in chat or add a task here, and follow it as {props.intern.config.name} works.</p>{add()}</div>
        }>
          <div class="zp-two">
            <button type="button" class="zp-tile zp-needs" data-count={needs()} aria-label={`Needs you, ${needs()}`} onClick={() => showWork(props.intern.id, needs() > 0)}>
              <span class="zp-tile-label">Needs you</span><b class="zp-huge">{needs()}</b><Show when={needs()}><Icon name="arrow-right" size={18} /></Show>
            </button>
            <button type="button" class="zp-tile zp-done" aria-label={`Done, ${progress().done} of ${progress().total}`} onClick={() => showWork(props.intern.id, false)}>
              <span class="zp-tile-label">Done</span><b class="zp-huge">{progress().done}<small>/{progress().total}</small></b><Progress of={progress()} />
            </button>
          </div>
          <section data-section="Work">
            <Heading title="Working on">{add()}</Heading>
            <Show when={open().length} fallback={<p class="zp-hint">No open work.</p>}>
              <div class="zp-box">
                <For each={open().slice(0, SHOWN)}>{issue => <IssueRow intern={props.intern} issue={issue} onOpen={props.onOpenIssue} />}</For>
                <Show when={open().length > SHOWN}><button type="button" class="zp-line zp-more" onClick={() => showWork(props.intern.id, false)}><span class="zp-line-title">{open().length - SHOWN} more</span><Icon name="alt-arrow-right" size={11} /></button></Show>
              </div>
            </Show>
          </section>
        </Show>
        <Show when={threads().length}>
          <section data-section="Threads">
            <Heading title="Threads" />
            <div class="zp-box">
              <For each={threads()}>{w => {
                const mark = () => workerMark(props.intern, w.chatId);
                return <button type="button" class="zp-line" data-mark={mark()} onClick={() => openThread(props.intern, w.chatId)}><ThreadMarkIcon mark={mark()} /><span class="zp-line-title">{workerLabel(props.intern, w.chatId)}</span><small>{THREAD_LOOKS[mark()].label}</small></button>;
              }}</For>
            </div>
          </section>
        </Show>
        <Automations intern={props.intern} />
      </div>
      <Show when={adding()}><IssueEditor intern={props.intern} close={() => setAdding(false)} onSave={props.onOpenIssue} /></Show>
    </>
  );
}
