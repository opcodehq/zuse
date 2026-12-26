// The panel beside an Intern's conversation: its sections, the pages opened from them, and its settings.
import { UsageButton } from "@/features/settings/usage/ScopedUsage";
import { createEffect, For, lazy, Show } from "solid-js";
import { narrowLayout } from "@/core/view";
import type { Intern } from "@/core/intern-types";
import { targetForChat, type Target } from "@/features/workspace/store";
import { Icon } from "@/ui/Icon";
import { StatusIcon } from "@/ui/StatusIcon";
import { IconButton, Menu } from "@/ui/primitives";
import { Drive, driveActions, FileDialogs } from "./Drive";
import { InternSettings } from "./InternSettings";
import { IssuePage } from "./Issue";
import { Overview } from "./Overview";
import { closePage, editingIntern, pageKey, panelFor, setEditingIntern, showPage, type PanelPage } from "./panel";
import { act, dismissError, setInspectorOpen, setTab, tab, workerLabel, type Tab } from "./state";
import { ThreadPage, Threads } from "./Threads";
import { Work } from "./Work";

const Agents = lazy(() => import("@/features/workspace/AgentsPanel").then(module => ({ default: module.Agents })));
const Changes = lazy(() => import("@/features/workspace/Changes").then(module => ({ default: module.Changes })));
const PullRequest = lazy(() => import("@/features/workspace/PullRequest").then(module => ({ default: module.PullRequest })));

const SECTIONS: { id: Tab; label: string; icon: string }[] = [
  { id: "overview", label: "Overview", icon: "widget" },
  { id: "issues", label: "Work", icon: "checklist" },
  { id: "threads", label: "Threads", icon: "chat-round-line" },
  { id: "drive", label: "Drive", icon: "folder-open" },
];

export function InternCost(props: { intern: Intern }) {
  return <UsageButton scope={{ internId: props.intern.id, targetDeviceId: props.intern.config.homeDeviceId }} breakdown="intern" activity={props.intern.activityRevision} />;
}

export function InternPanel(props: { intern: Intern; width: number }) {
  let strip!: HTMLElement;
  const id = () => props.intern.id;
  const panel = () => panelFor(id());
  const editing = () => editingIntern() === id();
  // A page opened past the strip's edge comes into view.
  createEffect(() => (editing() ? "" : `${id()} ${pageKey(panelFor(id()).active)}`), () => { requestAnimationFrame(() => strip.querySelector('[data-active], [aria-current="page"]')?.scrollIntoView({ inline: "nearest", block: "nearest" })); });
  const active = (page: PanelPage) => !editing() && pageKey(panel().active) === pageKey(page);
  const issue = (page: PanelPage) => (page.kind === "issue" ? props.intern.issues.find(i => i.id === page.id) : undefined);
  const label = (page: PanelPage) => {
    switch (page.kind) {
      case "issue": return `ZAP-${issue(page)?.number ?? "?"}`;
      case "file": return page.path.split("/").at(-1)!;
      case "pr": return `#${page.url.split("/").at(-1)}`;
      case "agent": return page.docId === page.chatId ? workerLabel(props.intern, page.chatId) : page.title ?? "Agent";
      case "diff": return "Changes";
      default: return "History";
    }
  };
  const glyph = (page: PanelPage) => ({ issue: "checklist", file: "document", pr: "pull-request", agent: "bot", diff: "git-compare", history: "history", section: "widget" })[page.kind];
  // With pages open the sections fold to icons, so the pages keep their names.
  const folded = () => editing() || panel().open.length > 0;
  const target = (chatId: string): Target => targetForChat(chatId) ?? { chatId, deviceId: props.intern.config.homeDeviceId, targetDeviceId: props.intern.config.homeDeviceId, cwd: null, archived: false, space: null, git: false, local: false, branch: null, repoPath: null };
  const openIssue = (issueId: string) => showPage(id(), { kind: "issue", id: issueId });
  const running = () => props.intern.status === "active";
  const wide = () => !editing() && ["agent", "diff", "pr"].includes(panel().active.kind);
  return (
    <aside class="zp-inspector" aria-label={`${props.intern.config.name} panel`} style={{ width: narrowLayout() ? undefined : `${props.width}px` }}>
      <div class="zp-panel-title">
        <Show when={narrowLayout()}><IconButton size="sm" icon="alt-arrow-left" label="Back to conversation" onClick={() => setInspectorOpen(false)} /></Show>
        <span class="zp-panel-cost"><InternCost intern={props.intern} /></span>
      </div>
      <div class="zp-panel-bar">
        <nav ref={strip} class="zp-tabs" aria-label="Intern sections" data-folded={folded() ? "true" : undefined}>
          <For each={SECTIONS}>
            {section => {
              const current = () => !editing() && tab() === section.id;
              return (
                <button type="button" class="zp-tab" aria-label={section.label} title={folded() && !current() ? section.label : undefined} aria-current={current() ? "page" : undefined} onClick={() => setTab(section.id)}>
                  <Show when={folded()}><Icon name={section.icon} size={14} /></Show>
                  <Show when={!folded() || current()}><span>{section.label}</span></Show>
                </button>
              );
            }}
          </For>
          <Show when={panel().open.length}><span class="zp-tab-sep" aria-hidden="true" /></Show>
          <For each={panel().open}>
            {page => (
              <div class="zp-page-tab" data-active={active(page) ? "true" : undefined} onAuxClick={event => { if (event.button === 1) closePage(id(), page); }}>
                <button type="button" class="zp-page-tab-title" aria-current={active(page) ? "page" : undefined}
                  title={issue(page)?.details.title ?? (page.kind === "file" ? page.path : label(page))} onClick={() => showPage(id(), page)}>
                  <Show when={issue(page)} fallback={<Icon name={glyph(page)} size={13} />}>{i => <StatusIcon status={i().details.status} />}</Show>
                  <span>{label(page)}</span>
                </button>
                <button type="button" class="zp-page-tab-close" aria-label={`Close ${label(page)}`} onClick={() => closePage(id(), page)}><Icon name="close" size={11} /></button>
              </div>
            )}
          </For>
        </nav>
        <div class="zp-panel-actions">
          <Show when={!editing() && tab() === "drive"}>
            <IconButton size="sm" icon="document-add" iconSize={14} label="New file" onClick={() => driveActions.newFile(props.intern)} />
            <IconButton size="sm" icon="folder-add" iconSize={14} label="New folder" onClick={() => driveActions.newFolder(props.intern)} />
          </Show>
          <Menu
            placement="bottom-end"
            trigger={attrs => <IconButton {...attrs} size="sm" icon="more-horizontal" iconSize={14} label="More" />}
            items={[
              { label: running() ? "Pause" : "Resume", icon: running() ? "stop" : "restart", onSelect: () => act(id(), { type: "setStatus", status: running() ? "paused" : "active" }) },
              { label: "History", note: "Document versions", icon: "history", onSelect: () => showPage(id(), { kind: "history" }) },
            ]}
          />
          <IconButton size="sm" icon="pen" iconSize={13} label="Edit Intern" active={editing()} aria-pressed={editing() ? "true" : "false"}
            onClick={() => { dismissError(); setEditingIntern(editing() ? null : id()); }} />
        </div>
      </div>
      <Show when={!editing()} fallback={<InternSettings intern={props.intern} />}>
        <div class="zp-inspector-body" data-workspace={wide() ? "true" : undefined}>
          <Show when={tab() === "overview"}><Overview intern={props.intern} onOpenIssue={openIssue} /></Show>
          <Show when={tab() === "issues"}><Work intern={props.intern} onOpen={openIssue} /></Show>
          <Show when={tab() === "threads"}><Threads intern={props.intern} /></Show>
          <Show when={tab() === "drive"}><Drive intern={props.intern} history={false} onOpen={path => showPage(id(), { kind: "file", path })} /></Show>
          <For each={panel().open}>
            {page => (
              <section class="zp-page-surface" hidden={!active(page)}>
                <Show when={page.kind === "issue"}><IssuePage intern={props.intern} id={page.kind === "issue" ? page.id : ""} onOpen={openIssue} onOpenPr={(url, chatId) => showPage(id(), { kind: "pr", url, chatId })} /></Show>
                <Show when={page.kind === "file"}><Drive intern={props.intern} history={false} path={page.kind === "file" ? page.path : ""} /></Show>
                <Show when={page.kind === "history"}><Drive intern={props.intern} history /></Show>
                <Show when={page.kind === "agent"}>
                  {page.kind === "agent" && (page.docId === page.chatId
                    ? <ThreadPage intern={props.intern} chatId={page.chatId} active={active(page)} />
                    : <Agents chatId={page.chatId} docId={page.docId} active={active(page)} />)}
                </Show>
                <Show when={page.kind === "diff" && active(page)}>{page.kind === "diff" && <Changes target={target(page.chatId)} />}</Show>
                <Show when={page.kind === "pr" && active(page)}>{page.kind === "pr" && <PullRequest target={target(page.chatId)} url={page.url} active onBack={() => closePage(id(), page)} />}</Show>
              </section>
            )}
          </For>
        </div>
      </Show>
      <FileDialogs intern={props.intern} />
    </aside>
  );
}
