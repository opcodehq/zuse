// The global pull-request board (crates/ui/src/pull_requests.rs): title, search, repository, state tabs, then grouped
// rows. A row opens the same detail the conversation panel shows.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import type { Chat, Space } from "@/core/protocol";
import { state } from "@/core/store";
import { view } from "@/core/view";
import { SearchField, Segmented } from "@/features/plugins-cloud/ui";
import { EntriesMenu, type Entry } from "@/features/sidebar/menus";
import { spaceName } from "@/features/sidebar/model";
import { timeAgo } from "@/features/sidebar/util";
import { PageBar } from "@/features/workspace/PageBar";
import { Avatar, Banner, DiffStat, PrStateIcon } from "@/features/workspace/parts";
import { CiLabel, PullRequestDetail } from "@/features/workspace/PullRequest";
import { queued, removal, repositoryQueue } from "@/features/workspace/pull-request-flows";
import { createFlows, QueueList } from "@/features/workspace/PullRequestFlows";
import { readErrorText, sameTarget, targetForChat, targetMemoOptions, workspace, type Target } from "@/features/workspace/store";
import type { ChangeRequestListItem, ChangeRequestPage } from "@/features/workspace/types";
import { Icon } from "@/ui/Icon";
import { Button, IconButton } from "@/ui/primitives";
import { Popover } from "@kobalte/core/popover";
import { createEffect, createMemo, createSignal, For, Show, untrack } from "solid-js";
import { board, statusText, type Group, type Sort } from "./model";
import "./pull-requests.css";

/** The engine's listing filters: `all` is every open request, the last two narrow it to the viewer. */
type Filter = "all" | "merged" | "allStates" | "authored" | "reviewing";
type Tab = "all" | "merged" | "allStates";
const EMPTY: Record<Filter, [string, string]> = {
  all: ["No open pull requests", "This repository has no open pull requests. New ones will appear here."],
  merged: ["No merged pull requests", "Merged pull requests in this repository will appear here."],
  allStates: ["No pull requests", "Pull requests in this repository will appear here."],
  authored: ["No pull requests authored by you", "Your open pull requests in this repository will appear here."],
  reviewing: ["No reviews requested", "Pull requests waiting for your review will appear here."],
};

function projectTarget(space: Space): Target {
  const selected = view.selectedChatId ? state.chats[view.selectedChatId] : undefined;
  const chat: Chat | undefined = selected?.spaceId === space.id ? selected : Object.values(state.chats).find(row => row.spaceId === space.id && row.deviceId === space.deviceId && !row.archived && !row.parentChatId);
  return chat ? targetForChat(chat.id)! : {
    chatId: "", deviceId: space.deviceId, targetDeviceId: space.deviceId === state.localDeviceId ? null : space.deviceId,
    cwd: space.path, archived: false, space, git: space.gitDetected,
    local: space.deviceId === state.localDeviceId, branch: null, repoPath: space.path,
  };
}

export function PullRequestsPage() {
  /** A repository typed in; empty follows the project. */
  const [repository, setRepository] = createSignal("");
  const [project, setProject] = createSignal<string | null>(null);
  const [open, setOpen] = createSignal<string | null>(null);
  const projects = createMemo(() => Object.values(state.spaces).filter(space => space.gitDetected).sort((a, b) => spaceName(a).localeCompare(spaceName(b))));
  const space = () => {
    const selected = view.selectedChatId ? state.chats[view.selectedChatId]?.spaceId : null;
    return projects().find(row => row.id === (project() ?? selected)) ?? projects()[0];
  };
  const target = createMemo(() => { const selected = space(); return selected ? projectTarget(selected) : state.localDeviceId ? { chatId: "", deviceId: state.localDeviceId, targetDeviceId: null, cwd: null, archived: false, space: null, git: false, local: true, branch: null, repoPath: null } : null; }, targetMemoOptions);
  const selection = createMemo(() => ({ target: target(), repository: repository() }), { equals: (a, b) => sameTarget(a.target, b.target) && a.repository === b.repository });
  const own = (chatId: string) => workspace.changeRequests[chatId]?.changeRequest?.url ?? null;
  return (
    <>
      <PageBar />
      <section class="pr-page" aria-label="Pull requests">
        <Show when={selection().target && selection()} keyed fallback={<Message title="Choose a Git project" detail="Pull requests from your projects appear here." />}>
          {selected => {
            const at = selected.target!;
            // The board stays mounted under an open request, so going back keeps the search, tab and scroll position.
            return <>
              <div class="pr-board" hidden={!!open()}>
                <Board target={at} repository={selected.repository || null} own={own(at.chatId)} onOpen={setOpen}
                  projects={projects()} project={space() ?? null}
                  onProject={id => { setProject(id); setRepository(""); }} onRepository={setRepository} />
              </div>
              <Show when={open()} keyed>
                {url => <div class="pr-detail ws-surface-col ws-pr"><PullRequestDetail target={at} url={url} own={url === own(at.chatId)} onBack={() => setOpen(null)} /></div>}
              </Show>
            </>;
          }}
        </Show>
      </section>
    </>
  );
}

function Board(props: {
  target: Target; repository: string | null; own: string | null; onOpen: (url: string) => void;
  projects: Space[]; project: Space | null; onProject: (id: string) => void; onRepository: (repository: string) => void;
}) {
  const [repository, setRepository] = createSignal<string | null>(untrack(() => props.repository));
  const [filter, setFilter] = createSignal<Filter>("all");
  const [sort, setSort] = createSignal<Sort>("updated");
  const [query, setQuery] = createSignal("");
  const [closed, setClosed] = createSignal<Group[]>([]);
  const [items, setItems] = createSignal<ChangeRequestListItem[]>([]);
  const [next, setNext] = createSignal<string | null>(null);
  const [total, setTotal] = createSignal<number | null>(null);
  const [loading, setLoading] = createSignal(false);
  const [loaded, setLoaded] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [pickerOpen, setPickerOpen] = createSignal(false);
  let seq = 0;
  const connected = () => state.connection.kind === "connected";
  const cwd = () => (props.target.archived ? props.target.space?.path ?? props.target.cwd : props.target.cwd);
  const flows = createFlows(() => props.target);
  /** What waits to merge leads the open requests, as on desktop. A search looks through every row instead. */
  const waiting = createMemo(() => { const value = flows(), repo = repository(); return value && repo && loaded() && filter() === "all" && !query().trim() ? repositoryQueue(value, repo) : []; });
  /** Merged from the queue since the open ones were read. */
  const landed = createMemo(() => { const value = flows(); return value && filter() === "all" ? items().filter(item => queued(value, item.url)?.state === "merged").map(item => item.url) : []; });
  const rest = createMemo(() => { const urls = new Set([...waiting().map(entry => entry.url), ...landed()]); return items().filter(item => !urls.has(item.url)); });
  const left = (item: ChangeRequestListItem) => { const value = flows(); return value ? removal(value, item.url, item.headRefOid) : null; };
  const groups = createMemo(() => board(rest(), query().trim(), sort()));
  const shown = () => groups().reduce((sum, entry) => sum + entry.items.length, 0);
  const count = () => {
    if (query().trim()) return `${shown()} of ${items().length} pull requests`;
    const all = (total() ?? items().length) - landed().length;
    return `${all} pull request${all === 1 ? "" : "s"}`;
  };

  const page = (append: boolean, repo = repository()) => {
    if (!repo) return;
    const id = ++seq;
    setLoading(true);
    rpc
      .call<ChangeRequestPage>(M.LIST_CHANGE_REQUEST_PAGE, { repository: repo, filter: filter(), after: append ? next() : null, refresh: true, targetDeviceId: props.target.deviceId })
      .then(
        result => {
          if (id !== seq) return;
          const seen = new Set(append ? items().map(item => item.url) : []);
          setItems([...(append ? items() : []), ...result.items.filter(item => !seen.has(item.url))]);
          setNext(result.nextCursor ?? null);
          setTotal(result.totalCount ?? null);
          setError(null);
          setLoaded(true);
        },
        e => id === seq && setError(readErrorText(e, "Couldn't list pull requests.", true)),
      )
      .finally(() => id === seq && setLoading(false));
  };

  const refresh = () => {
    const path = cwd();
    if (!connected()) return setError("Reconnect to read pull requests.");
    if (repository()) return page(false);
    if (!path) return void setLoaded(true);
    const id = ++seq;
    setLoading(true);
    rpc.call<string | null>(M.GET_CHANGE_REQUEST_REPOSITORY, { cwd: path, targetDeviceId: props.target.deviceId }).then(
      repo => {
        if (id !== seq) return;
        setLoading(false);
        setError(null);
        if (!repo) return void setLoaded(true);
        setRepository(repo);
        page(false, repo);
      },
      e => {
        if (id !== seq) return;
        setLoading(false);
        setError(readErrorText(e, "Couldn't find this project's repository.", true));
      },
    );
  };

  createEffect(() => [connected(), state.epoch] as const, ([live]) => { if (live) refresh(); });
  createEffect(() => landed().join(), urls => { if (urls) page(false); });
  createEffect(filter, () => { setItems([]); setNext(null); setTotal(null); setLoaded(false); page(false); }, { defer: true });

  const toggleGroup = (group: Group) => setClosed(now => now.includes(group) ? now.filter(entry => entry !== group) : [...now, group]);
  const choice = (label: string, icon: string, current: () => boolean, onSelect: () => void): Entry => ({ kind: "item", label, icon, get checked() { return current(); }, onSelect });
  const viewEntries = (): Entry[] => [
    { kind: "heading", label: "Show" },
    choice("Everything", "list", () => filter() !== "authored" && filter() !== "reviewing", () => setFilter("all")),
    choice("Created by you", "pen", () => filter() === "authored", () => setFilter("authored")),
    choice("Waiting for your review", "eye", () => filter() === "reviewing", () => setFilter("reviewing")),
    { kind: "separator" },
    { kind: "heading", label: "Sort" },
    choice("Last updated", "clock-circle", () => sort() === "updated", () => setSort("updated")),
    choice("Created", "calendar", () => sort() === "opened", () => setSort("opened")),
    choice("Changes", "git-branch", () => sort() === "changes", () => setSort("changes")),
  ];

  return (
    <>
      <header class="pr-head">
        <h1>Pull requests</h1>
        <p>Review and manage pull requests across your repositories.</p>
        <div class="pr-toolbar">
          <SearchField value={query()} width={224} placeholder="Search pull requests" label="Search pull requests" onInput={setQuery} />
          <span class="ws-grow" />
          <IconButton icon="refresh" label="Refresh pull requests" size="sm" iconSize={14} disabled={loading()} class={loading() ? "ws-turning" : undefined} onClick={refresh} />
          <Popover open={pickerOpen()} onOpenChange={setPickerOpen} placement="bottom-end" gutter={4}>
            <Popover.Trigger class="pr-repository" aria-label="Choose repository" title={repository() ?? undefined}>
              <Icon name="folder-with-files" size={14} />
              <span>{repository()?.split("/").pop() ?? (loading() && !loaded() ? "Detecting repository…" : "Choose repository")}</span>
              <Icon name="alt-arrow-down" size={12} />
            </Popover.Trigger>
            <Popover.Portal>
              <Popover.Content class="ws-popover pr-picker" aria-label="Choose repository">
                <RepositoryPicker projects={props.projects} current={props.repository ? null : props.project?.id ?? null}
                  onProject={id => { setPickerOpen(false); props.onProject(id); }}
                  onRepository={value => { setPickerOpen(false); props.onRepository(value); }} />
              </Popover.Content>
            </Popover.Portal>
          </Popover>
          <EntriesMenu label="View options" entries={viewEntries} trigger={attrs => <button {...attrs} type="button" class="icon-btn" data-size="sm" title="View options"><Icon name="list" size={14} /></button>} />
        </div>
        <div class="pr-tabs">
          <Segmented<Tab> label="Pull requests to show" class="pr-states" value={filter() === "merged" ? "merged" : filter() === "allStates" ? "allStates" : "all"} onChange={setFilter}
            items={[{ value: "all", label: "Open" }, { value: "merged", label: "Merged" }, { value: "allStates", label: "All" }]} />
          <span class="ws-grow" />
          <Show when={loaded()}><span class="pr-count" role="status">{count()}</span></Show>
        </div>
      </header>
      <div class="pr-scroll">
        <Show when={error()}>
          <Banner tone="danger" actions={<Button size="sm" variant="ghost" onClick={refresh}>Retry</Button>}>{error()}</Banner>
        </Show>
        <Show when={loading() && !items().length && !error()}>
          <div class="pr-card pr-skeleton" role="status" aria-label="Loading pull requests"><For each={[0, 1, 2, 3]}>{() => <span />}</For></div>
        </Show>
        <Show when={loaded() && !loading() && !error() && !items().length}>
          <Show when={repository()} fallback={
            <Message title="Choose a repository" detail="No GitHub repository was found for this project. Choose one to load your open pull requests.">
              <Button variant="outline" onClick={() => setPickerOpen(true)}>Choose repository</Button>
            </Message>
          }>
            <Message title={EMPTY[filter()][0]} detail={EMPTY[filter()][1]}>
              <Show when={filter() !== "allStates"}><Button variant="outline" onClick={() => setFilter("allStates")}>Show all pull requests</Button></Show>
            </Message>
          </Show>
        </Show>
        <Show when={rest().length && !shown()}>
          <div class="pr-none"><span>No matching pull requests</span><Button variant="outline" onClick={() => setQuery("")}>Clear search</Button></div>
        </Show>
        <QueueList target={props.target} rows={waiting()} onOpen={props.onOpen} />
        <For each={groups()} keyed={entry => entry.group}>
          {entry => {
            const isOpen = () => !closed().includes(entry().group);
            return (
              <section class="pr-group" aria-label={entry().group}>
                <button type="button" class="pr-group-head" aria-expanded={isOpen() ? "true" : "false"} onClick={() => toggleGroup(entry().group)}>
                  <Icon name="alt-arrow-right" size={14} /><span>{entry().group}</span><span class="pr-group-count">{entry().items.length}</span>
                </button>
                <Show when={isOpen()}>
                  <div class="pr-card" role="list" aria-label={`${entry().group} pull requests`}>
                    <For each={entry().items}>{item => <div role="listitem"><BoardRow item={item} own={item.url === props.own} opened={sort() === "opened"} left={left(item)} onOpen={() => props.onOpen(item.url)} /></div>}</For>
                  </div>
                </Show>
              </section>
            );
          }}
        </For>
        <Show when={next()}>
          <div class="ws-pr-more"><Button size="sm" variant="ghost" disabled={loading()} onClick={() => page(true)}>{loading() ? "Loading…" : "Load more"}</Button></div>
        </Show>
      </div>
    </>
  );
}

function BoardRow(props: { item: ChangeRequestListItem; own: boolean; opened: boolean; left: string | null; onOpen: () => void }) {
  const at = () => (props.opened ? props.item.createdAt : null) ?? props.item.updatedAt;
  const status = () => statusText(props.item);
  return (
    <button type="button" class="pr-row" onClick={() => props.onOpen()}>
      <span class="pr-row-line">
        <PrStateIcon state={props.item.state} draft={props.item.isDraft} size={16} />
        <span class="pr-row-title">{props.item.title}</span>
        <Show when={props.own}><span class="ws-chip">This branch</span></Show>
        <span class="pr-row-date" title={`${props.opened ? "Opened" : "Updated"} ${new Date(at()).toLocaleString()}`}>{timeAgo(Date.parse(at()))}</span>
      </span>
      <span class="pr-row-line pr-row-meta">
        <Avatar login={props.item.author.login} />
        <span class="pr-row-author">{props.item.author.login || "Unknown author"}</span>
        <span>#{props.item.number}</span>
        <Show when={props.item.ci && props.item.ci.state !== "unknown"}><CiLabel state={props.item.ci!.state} /></Show>
        <Show when={props.left} fallback={<Show when={status()}><span class="pr-row-status">· {status()}</span></Show>}>
          {text => <span class="pr-row-status ws-danger" title={`Left the queue: ${text()}`}>· {text()}</span>}
        </Show>
        <span class="ws-grow" />
        <DiffStat additions={props.item.additions} deletions={props.item.deletions} />
      </span>
    </button>
  );
}

function RepositoryPicker(props: { projects: Space[]; current: string | null; onProject: (id: string) => void; onRepository: (repository: string) => void }) {
  const [value, setValue] = createSignal("");
  return (
    <>
      <Show when={props.projects.length}>
        <div class="menu-label">Projects</div>
        <div class="pr-picker-list">
          <For each={props.projects}>
            {row => (
              <button type="button" class="menu-item pr-picker-row" data-current={props.current === row.id ? "true" : undefined} aria-pressed={props.current === row.id ? "true" : "false"} onClick={() => props.onProject(row.id)}>
                <Icon name="folder" size={14} /><span>{spaceName(row)}</span><Show when={props.current === row.id}><Icon name="check" size={14} /></Show>
              </button>
            )}
          </For>
        </div>
        <div class="menu-sep" />
      </Show>
      <form onSubmit={event => { event.preventDefault(); const next = value().trim(); if (/^[^/\s]+\/[^/\s]+$/.test(next)) props.onRepository(next); }}>
        <label for="pr-repository">Any GitHub repository</label>
        <input id="pr-repository" class="field" aria-label="Repository owner/name" placeholder="owner/repository" value={value()} onInput={event => setValue(event.currentTarget.value)} required pattern="\s*[^\/\s]+\/[^\/\s]+\s*" />
        <Button type="submit" size="sm">Open repository</Button>
      </form>
    </>
  );
}

function Message(props: { title: string; detail: string; children?: import("@solidjs/web").JSX.Element }) {
  return <div class="pr-message"><Icon name="pull-request" size={24} /><h2>{props.title}</h2><p>{props.detail}</p>{props.children}</div>;
}
