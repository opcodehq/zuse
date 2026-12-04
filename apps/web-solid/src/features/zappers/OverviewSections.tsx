// The Zapper Overview's sections: Needs you, Open issues, Threads and Drive, each under a grey header bar that folds it.
// Mirrors the native Overview in crates/viewport/src/zapper_issues.rs.
import { createSignal, For, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import { openChat } from "@/core/view";
import type { Zapper } from "@/core/zapper-types";
import { Icon } from "@/ui/Icon";
import { StatusIcon } from "@/ui/StatusIcon";
import { Issues, ownerLabel } from "./Issues";
import { overviewFiles, overviewIssues, overviewNeedsYou, overviewThreadShown, shortAge, toggleSection, type NeedsYouRow } from "./issues-model";
import { showPage } from "./panel";
import { resources, setTab, workerLabel, workerMark } from "./state";
import { ThreadMarkIcon } from "./ThreadMark";
import { THREAD_LOOKS } from "./thread-model";

// Folded sections outlive tab switches, like the native panel's.
const [folded, setFolded] = createSignal<string[]>([]);

export function OverviewSection(props: { title: string; count: number; action?: JSX.Element; children: JSX.Element }) {
  const closed = () => folded().includes(props.title);
  return (
    <section class="zp-ov-section" data-section={props.title}>
      <div class="zp-ov-header">
        <button type="button" class="zp-ov-toggle" aria-expanded={closed() ? "false" : "true"} onClick={() => setFolded(toggleSection(folded(), props.title))}>
          <span class="zp-ov-title">{props.title}</span>
          <span class="zp-ov-count">{props.count}</span>
          <Icon name={closed() ? "alt-arrow-right" : "alt-arrow-down"} size={11} />
        </button>
        {props.action}
      </div>
      <Show when={!closed()}><div class="zp-ov-rows">{props.children}</div></Show>
    </section>
  );
}

function Priority(props: { level: string }) {
  const bars = () => (props.level === "low" ? 1 : props.level === "normal" ? 2 : 3);
  return <span class="zp-ov-priority" role="img" aria-label={`${props.level} priority`}><For each={[0, 1, 2]}>{i => <i data-on={i < bars() ? "true" : undefined} />}</For></span>;
}

function NeedsYouItem(props: { zapper: Zapper; row: NeedsYouRow; onOpenIssue: (id: string) => void; onOpenDecision: (id: string) => void }) {
  const issue = () => (props.row.kind === "issue" ? props.row.issue : null);
  const person = () => {
    const i = issue();
    if (!i) return "you";
    const owner = ownerLabel(props.zapper, i);
    return owner === "You" ? "you" : owner;
  };
  return (
    <button type="button" class="zp-ov-needs" data-kind={props.row.kind}
      onClick={() => (props.row.kind === "issue" ? props.onOpenIssue(props.row.issue.id) : props.onOpenDecision(props.row.decision.id))}>
      <span class="zp-ov-glyph"><Show when={issue()} fallback={<Icon name="info-circle" size={13} />}><StatusIcon status="needsYou" /></Show></span>
      <span class="zp-ov-lines">
        <strong>{props.row.kind === "issue" ? props.row.issue.details.title : props.row.decision.question}</strong>
        <small>{issue() ? `ZAP-${issue()!.number}` : "Decision"} · for {person()}</small>
      </span>
      <Show when={issue()}>{i => <span class="zp-ov-side"><Priority level={i().details.priority} /><small>{shortAge(i().updatedAt)}</small></span>}</Show>
    </button>
  );
}

export function OverviewSections(props: { zapper: Zapper; onOpenIssue: (id: string) => void; onOpenDecision: (id: string) => void }) {
  const needs = () => overviewNeedsYou(props.zapper);
  const open = () => overviewIssues(props.zapper.issues);
  const threads = () => props.zapper.workers.filter(w => overviewThreadShown(workerMark(props.zapper, w.chatId)));
  const files = () => (resources.id === props.zapper.id ? overviewFiles(resources.files) : []);
  return (
    <div class="zp-ov">
      <Show when={needs().length}>
        <OverviewSection title="Needs you" count={needs().length}>
          <For each={needs()}>{row => <NeedsYouItem zapper={props.zapper} row={row} onOpenIssue={props.onOpenIssue} onOpenDecision={props.onOpenDecision} />}</For>
        </OverviewSection>
      </Show>
      {/* With nothing waiting or running, Open issues stays to hold the empty state. */}
      <Show when={open().length || (!needs().length && !threads().length)}>
        <OverviewSection title="Open issues" count={open().length} action={<button type="button" class="zp-ov-action" onClick={() => setTab("issues")}>View all</button>}>
          <Issues zapper={props.zapper} compact onOpen={props.onOpenIssue} />
        </OverviewSection>
      </Show>
      <Show when={threads().length}>
        <OverviewSection title="Threads" count={threads().length}>
          <For each={threads()}>{w => {
            const mark = () => workerMark(props.zapper, w.chatId);
            return <button type="button" class="zp-ov-thread" data-mark={mark()} onClick={() => openChat(w.chatId)}><ThreadMarkIcon mark={mark()} /><span class="zp-ov-thread-title">{workerLabel(props.zapper, w.chatId)}</span><small>{THREAD_LOOKS[mark()].label}</small></button>;
          }}</For>
        </OverviewSection>
      </Show>
      <Show when={files().length}>
        <OverviewSection title="Drive" count={files().length}>
          <For each={files()}>{f => <button type="button" class="zp-ov-file" onClick={() => showPage(props.zapper.id, { kind: "file", path: f.path })}><Icon name="document" size={13} /><span>{f.path}</span><small>{f.content.split("\n").map(l => l.replace(/^#+/, "").trim()).find(Boolean)}</small></button>}</For>
        </OverviewSection>
      </Show>
    </div>
  );
}
