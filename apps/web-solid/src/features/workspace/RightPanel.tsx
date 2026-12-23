// The right panel: a strip of open surfaces with a `+` menu, like desktop's right pane
// (crates/ui/src/shell/panel_menu.rs). Open surfaces stay mounted so terminals and editors keep state.
import { requestNumber } from "@/core/code-hosts";
import { setView, view, type RightPanel as Panel } from "@/core/view";
import { Icon } from "@/ui/Icon";
import { Popover } from "@kobalte/core/popover";
import { PrStateIcon } from "./parts";
import { rovingKeys } from "./util";
import { IconButton, Spinner } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, For, lazy, Loading, Match, onCleanup, onSettled, Show, Switch } from "solid-js";
import { closePanelTab, linkedPullRequests, openPanel, openPullRequest, selectedTarget, targetMemoOptions, workspace, type Target } from "./store";
// Surfaces load when first opened; the chat screen does not need them.
const Changes = lazy(() => import("./Changes").then((m) => ({ default: m.Changes })));
const GitPanel = lazy(() => import("./Git").then((m) => ({ default: m.GitPanel })));
const History = lazy(() => import("./History").then((m) => ({ default: m.History })));
const PullRequest = lazy(() => import("./PullRequest").then((m) => ({ default: m.PullRequest })));
const Browser = lazy(() => import("./Browser").then((m) => ({ default: m.Browser })));

const Files = lazy(() => import("./files/Files").then((m) => ({ default: m.Files })));
const Terminal = lazy(() => import("./Terminal").then((m) => ({ default: m.Terminal })));

const Agents = lazy(() => import("./AgentsPanel").then(m => ({ default: m.Agents })));

type Surface = Exclude<Panel, null>;

const SURFACES: Record<Surface, { label: string; icon: string; git?: boolean }> = {
  agents: { label: "Agents", icon: "tool-agent" },
  files: { label: "Files", icon: "folder" },
  pullRequest: { label: "PRs", icon: "pull-request" },
  changes: { label: "Changes", icon: "git-compare", git: true },
  git: { label: "Git", icon: "git-merge", git: true },
  history: { label: "History", icon: "git-branch", git: true },
  terminal: { label: "Terminal", icon: "terminal" },
  browser: { label: "Browser", icon: "globe" },
};
// Desktop order (crates/ui/src/shell/panel_menu.rs), with Git beside Changes and History last.
const ORDER: Surface[] = ["agents", "files", "pullRequest", "changes", "git", "terminal", "browser", "history"];

export function RightPanel() {
  const target = createMemo(selectedTarget, targetMemoOptions);
  const [expanded, setExpanded] = createSignal<number | null>(null);
  const available = (surface: Surface) => !SURFACES[surface].git || !!target()?.git;
  const choices = () => ORDER.filter((s) => available(s) && (s === "pullRequest" || !workspace.tabs.includes(s)));
  // While the panel eases closed it keeps showing the surface it had, like desktop's last frame behind the mask.
  const current = () => view.rightPanel ?? workspace.lastPanel;
  // Tabs scrolled out of the strip fade at that edge (desktop's tab_strip_region).
  let strip: HTMLDivElement | undefined;
  const [fade, setFade] = createSignal({ left: false, right: false });
  const measure = () => {
    if (!strip) return;
    const max = strip.scrollWidth - strip.clientWidth;
    setFade({ left: strip.scrollLeft > 1, right: strip.scrollLeft < max - 1 });
  };
  onSettled(() => {
    const cleanups: (() => void)[] = [];
    if (!strip || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(strip);
    cleanups.push(() => observer.disconnect());

    return () => cleanups.forEach(cleanup => cleanup());
  });
  // Keep the active surface's tab in view when the strip overflows, once a newly added tab has laid out. Only the
  // strip scrolls: scrollIntoView would also scroll the shell's clipping column mid-animation.
  createEffect(() => [view.rightPanel, workspace.tabs.length] as const, ([panel]) => {
    void (requestAnimationFrame(() => {
      const tab = panel && document.getElementById(`ws-tab-${panel}`)?.parentElement;
      if (strip && tab) {
        const box = strip.getBoundingClientRect();
        const chip = tab.getBoundingClientRect();
        if (chip.left < box.left) strip.scrollLeft -= box.left - chip.left;
        else if (chip.right > box.right) strip.scrollLeft += chip.right - box.right;
      }
      measure();
    }));
  });

  // Expanding gives the panel all the width the conversation can spare (the shell keeps its minimum); collapsing
  // returns to the width it had.
  const toggleExpand = () => {
    const previous = expanded();
    if (previous !== null) {
      setView(draft => { draft["preferences"]!["rightPanelWidth"] = previous; });
      setExpanded(null);
    } else {
      setExpanded(view.preferences.rightPanelWidth);
      setView(draft => { draft["preferences"]!["rightPanelWidth"] = window.innerWidth; });
    }
  };

  // Closing the panel unmounts this state, so an expanded panel hands back the width it had. The saved width then
  // stays the one the user dragged, and the next open does not start expanded.
  onCleanup(() => {
    const previous = expanded();
    if (previous !== null) setView(draft => { draft["preferences"]!["rightPanelWidth"] = previous; });
  });

  return (
    <div class="ws-right">
      <div class="ws-right-strip">
        <div
          class="ws-tabs"
          ref={strip}
          role="tablist"
          aria-label="Panel surfaces"
          data-fade-left={fade().left ? "true" : undefined}
          data-fade-right={fade().right ? "true" : undefined}
          onScroll={measure}
        >
          <For each={workspace.tabs.filter(available)}>
            {(surface) => (
              <div class="ws-tab" data-active={current() === surface ? "true" : undefined}>
                <button
                  type="button"
                  role="tab"
                  class="ws-tab-main"
                  id={`ws-tab-${surface}`}
                  aria-selected={(current() === surface) ? "true" : "false"}
                  aria-controls={`ws-surface-${surface}`}
                  aria-label={SURFACES[surface].label}
                  title={SURFACES[surface].label}
                  onClick={() => openPanel(surface)}
                  onAuxClick={(e) => e.button === 1 && closePanelTab(surface)}
                >
                  <Icon name={SURFACES[surface].icon} size={14} class="ws-tab-icon" />
                  <span>{SURFACES[surface].label}</span>
                </button>
                <button type="button" class="ws-tab-close" aria-label={`Close ${SURFACES[surface].label}`} title="Close tab" onClick={() => closePanelTab(surface)}>
                  <Icon name="close" size={12} />
                </button>
              </div>
            )}
          </For>
        </div>
        <Show when={choices().length}>
          <PanelAddMenu choices={choices()} target={target()} />
        </Show>
        <div class="ws-strip-spacer" />
        <IconButton
          icon={expanded() !== null ? "collapse-arrows" : "expand-arrows"}
          label={expanded() !== null ? "Collapse panel" : "Expand panel"}
          size="sm"
          iconSize={14}
          class="ws-strip-btn"
          onClick={toggleExpand}
        />
        <IconButton icon="close" label="Close panel" size="sm" iconSize={14} class="ws-strip-btn" onClick={() => setView(draft => { draft["rightPanel"] = null; })} />
      </div>
      <div class="ws-right-body">
        <Show when={target()?.chatId} fallback={<div class="ws-empty ws-muted">Select a conversation to see its workspace.</div>} keyed>
          {(chatId: string) => (
            <For each={workspace.tabs.filter(available)}>
              {(surface) => (
                <section
                  class="ws-surface"
                  data-chat={chatId}
                  id={`ws-surface-${surface}`}
                  role="tabpanel"
                  aria-labelledby={`ws-tab-${surface}`}
                  hidden={current() !== surface}
                >
                  <Loading fallback={<div class="ws-empty"><Spinner label="Loading" /></div>}>
                    <Switch>
                      <Match when={surface === "agents"}><Agents chatId={chatId} active={view.rightPanel === "agents"} /></Match>
                      <Match when={surface === "files"}><Files target={target()!} /></Match>
                      <Match when={surface === "changes"}><Changes target={target()!} /></Match>
                      <Match when={surface === "git"}><GitPanel target={target()!} /></Match>
                      <Match when={surface === "history"}><History target={target()!} active={view.rightPanel === "history"} /></Match>
                      <Match when={surface === "pullRequest"}><PullRequest target={target()!} active={view.rightPanel === "pullRequest"} /></Match>
                      <Match when={surface === "terminal"}><Terminal target={target()!} active={view.rightPanel === "terminal"} /></Match>
                      <Match when={surface === "browser"}><Browser target={target()!} /></Match>
                    </Switch>
                  </Loading>
                </section>
              )}
            </For>
          )}
        </Show>
      </div>
    </div>
  );
}


function PanelAddMenu(props: { choices: Surface[]; target: Target | null }) {
  const [open, setOpen] = createSignal(false);
  const [prs, setPrs] = createSignal(false);
  const [search, setSearch] = createSignal("");
  let input: HTMLInputElement | undefined;
  const rows = () => props.target ? linkedPullRequests(props.target.chatId, props.target.deviceId) : [];
  const filtered = () => rows().filter(pr => `${pr.title} ${requestNumber(pr.url, pr.number)} ${pr.url}`.toLowerCase().includes(search().trim().toLowerCase()));
  const choose = (url: string) => {
    if (!props.target) return;
    openPullRequest(props.target.chatId, url);
    setOpen(false);
  };
  return <Popover open={open()} onOpenChange={next => { setOpen(next); if (next) { setPrs(false); setSearch(""); } }} placement="bottom-start" gutter={4}>
    <Popover.Trigger type="button" class="ws-strip-add" aria-label="Add to panel" title="Add panel"><Icon name="plus" size={14} /></Popover.Trigger>
    <Popover.Portal>
      <Popover.Content class="ws-popover ws-add-menu" data-pr-picker={prs() ? "true" : undefined} aria-label={prs() ? "Choose pull request" : "Add to panel"}
        onKeyDown={event => { if (event.key === "Escape" && prs()) { event.preventDefault(); event.stopPropagation(); setPrs(false); } }}>
        <Show when={prs()} fallback={
          <div role="menu" aria-label="Panel surfaces" onKeyDown={event => rovingKeys(event, ".ws-add-menu-row")}>
            <For each={props.choices}>{surface => <button type="button" role="menuitem" class="ws-add-menu-row" onClick={() => {
              if (surface === "pullRequest") { setPrs(true); setSearch(""); queueMicrotask(() => input?.focus()); }
              else { openPanel(surface); setOpen(false); }
            }}><Icon name={SURFACES[surface].icon} size={14} /><span class="ws-grow">{surface === "pullRequest" ? "Pull requests" : SURFACES[surface].label}</span>
              <Show when={surface === "pullRequest"}><span class="ws-muted">{rows().length}</span><Icon name="alt-arrow-right" size={12} /></Show>
            </button>}</For>
          </div>
        }>
          <button type="button" class="ws-add-menu-row ws-pr-picker-back" onClick={() => setPrs(false)}><Icon name="alt-arrow-left" size={14} />Pull requests</button>
          <input ref={input} class="ws-pr-picker-search" type="search" placeholder="Search pull requests" aria-label="Search pull requests" value={search()} onInput={event => setSearch(event.currentTarget.value)}
            onKeyDown={event => { if (event.key === "ArrowDown") { event.preventDefault(); event.currentTarget.closest(".ws-add-menu")?.querySelector<HTMLButtonElement>(".ws-pr-picker-row")?.focus(); } else if (event.key === "Enter") { const first = filtered()[0]; if (first) { event.preventDefault(); choose(first.url); } } }} />
          <div class="ws-pr-picker-list" role="menu" aria-label="Pull requests" onKeyDown={event => rovingKeys(event, ".ws-pr-picker-row")}>
            <For each={filtered()} fallback={<div class="ws-menu-note ws-muted">{rows().length ? "No matching pull requests" : "No linked pull requests"}</div>}>
              {pr => <button type="button" role="menuitem" class="ws-add-menu-row ws-pr-picker-row" title={pr.url} onClick={() => choose(pr.url)}
                onKeyDown={event => { if (event.key === "Enter" || event.key === " ") { event.preventDefault(); event.stopPropagation(); choose(pr.url); } }}>
                <PrStateIcon state={pr.state} draft={pr.isDraft} /><span class="ws-grow ws-truncate">{pr.title}</span><span class="ws-muted">{requestNumber(pr.url, pr.number)}</span>
                <Icon name="check" size={14} style={{ visibility: workspace.pullRequestFocus[props.target?.chatId ?? ""] === pr.url ? "visible" : "hidden" }} />
              </button>}
            </For>
          </div>
        </Show>
      </Popover.Content>
    </Popover.Portal>
  </Popover>;
}
