// Git history: a virtualized commit list with the lane graph, refs, search and paging.
// Rows, graph metrics and colours follow crates/ui/src/history.rs; a commit opens its own diff in the Diff tab.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { Icon } from "@/ui/Icon";
import { Button, IconButton } from "@/ui/primitives";
import { createVirtualizer } from "@/ui/virtualizer";
import { createEffect, createMemo, createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import { reviewCommit } from "./Changes";
import { layoutGraph, type GraphRow } from "./graph";
import { Banner, Empty, Loading } from "./parts";
import { errorText, readErrorText, type Target } from "./store";
import type { GitHistoryCommit, GitHistoryPage, GitHistoryRef } from "./types";
import { copyText, timeAgo } from "./util";

const PAGE_SIZE = 100;
const ROW_HEIGHT = 36;
const LANE = 12;
/** Room before the first lane's centre and after the last one's: the HEAD ring clears the edge, the text its header. */
const LANE_START = 16;
const LANE_END = 15;
const NODE_RADIUS = 3;
const HEAD_RING = 2;
const STROKE = 1.5;
const GRAPH_MAX = 120;
const SEARCH_DEBOUNCE = 70;

interface PageMeta {
  headSha: string | null;
  nextCursor: number | null;
  totalCount: number | null;
  comparison: GitHistoryPage["comparison"];
  branchTips: GitHistoryCommit[];
}

export function History(props: { target: Target; active: boolean }) {
  const [loaded, setLoaded] = createSignal<GitHistoryCommit[]>([]);
  const [tips, setTips] = createSignal(false);
  const [meta, setMeta] = createSignal<PageMeta | null>(null);
  const [loading, setLoading] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [query, setQuery] = createSignal("");
  const [applied, setApplied] = createSignal("");
  const [selected, setSelected] = createSignal<string | null>(null);
  const [searching, setSearching] = createSignal(false);
  const [fetching, setFetching] = createSignal(false);
  const [avatars, setAvatars] = createSignal<ReadonlyMap<string, string>>(new Map());
  const [paneWidth, setPaneWidth] = createSignal(520);
  let pane!: HTMLDivElement;
  onSettled(() => {
    const observer = new ResizeObserver(() => pane.clientWidth && setPaneWidth(pane.clientWidth));
    observer.observe(pane);
    return () => observer.disconnect();
  });
  let searchInput: HTMLInputElement | undefined;
  let seq = 0;
  let scroller!: HTMLDivElement;

  const connected = () => state.connection.kind === "connected";
  // Branch tips stand alone, so nothing joins them.
  const commits = createMemo(() => (tips() && !applied() ? (meta()?.branchTips ?? []).map((commit) => ({ ...commit, parentShas: [] })) : loaded()));
  const graph = createMemo(() => layoutGraph(commits(), meta()?.headSha));
  const graphWidth = () => Math.min(GRAPH_MAX, (Math.max(1, graph().maxLaneCount) - 1) * LANE + LANE_START + LANE_END);

  const load = (append: boolean) => {
    const cwd = props.target.cwd;
    if (!cwd) return;
    if (!connected()) {
      setError("Reconnect to load history.");
      return;
    }
    const cursor = append ? meta()?.nextCursor : 0;
    if (append && (cursor === null || cursor === undefined || loading())) return;
    const id = ++seq;
    const search = applied();
    setLoading(true);
    setError(null);
    const params: Record<string, unknown> = { cwd, chatId: props.target.chatId, cursor, limit: PAGE_SIZE, targetDeviceId: props.target.deviceId };
    if (search) params.query = search;
    rpc
      .call<GitHistoryPage>(search ? M.SEARCH_GIT_HISTORY : M.LIST_GIT_HISTORY, params)
      .then(
        (page) => {
          if (id !== seq) return;
          const previous = meta();
          if (append && previous && previous.headSha !== (page.headSha ?? null)) {
            setError("History changed while loading. Showing the refreshed history.");
            queueMicrotask(() => load(false));
            return;
          }
          (() => {
            const seen = new Set(append ? loaded().map((c) => c.sha) : []);
            const fresh = page.commits.filter((c) => !seen.has(c.sha) && (seen.add(c.sha), true));
            setLoaded(append ? [...loaded(), ...fresh] : fresh);
            resolveAvatars(fresh, cursor ?? 0);
            setMeta({
              headSha: page.headSha ?? null,
              nextCursor: page.nextCursor ?? null,
              totalCount: page.totalCount ?? (append ? previous?.totalCount ?? null : null),
              comparison: page.comparison ?? (append ? previous?.comparison : null) ?? null,
              branchTips: page.branchTips ?? (append ? previous?.branchTips : null) ?? [],
            });
          })();
        },
        (e) => id === seq && setError(readErrorText(e, "Couldn't read Git history.", true)),
      )
      .finally(() => id === seq && setLoading(false));
  };

  /** Authors' pictures, one per address; a missing one leaves the initial. */
  const resolveAvatars = (fresh: GitHistoryCommit[], cursor: number) => {
    const authors = new Map<string, { sha: string; email: string }>();
    for (const commit of fresh) {
      const email = commit.authorEmail.trim().toLowerCase();
      if (email && !avatars().has(email) && !authors.has(email)) authors.set(email, { sha: commit.sha, email: commit.authorEmail });
    }
    if (!authors.size) return;
    rpc
      .call<Record<string, string>>(M.RESOLVE_GIT_AVATARS, { cwd: props.target.cwd, chatId: props.target.chatId, targetDeviceId: props.target.deviceId, authors: [...authors.values()], cursor, limit: PAGE_SIZE })
      .then((found) => setAvatars((prev) => {
        const next = new Map(prev);
        for (const [email, data] of Object.entries(found ?? {})) {
          const mime = imageType(data);
          if (mime) next.set(email, `data:${mime};base64,${data}`);
        }
        return next;
      }), () => { /* Initials stand in. */ });
  };

  const fetchAll = () => {
    if (fetching() || !props.target.cwd) return;
    setFetching(true);
    rpc
      .call(M.FETCH_ALL, { repoPath: props.target.cwd, chatId: props.target.chatId, targetDeviceId: props.target.deviceId })
      .then(() => load(false), (e) => setError(`Fetch failed: ${errorText(e)}`))
      .finally(() => setFetching(false));
  };

  const openSearch = () => {
    setSearching(true);
    queueMicrotask(() => searchInput?.focus());
  };
  const closeSearch = () => {
    setQuery("");
    setSearching(false);
  };

  // Reload on open, on a new search, and when the connection returns.
  createEffect(() => [(() => props.active)(), (applied)(), (() => state.epoch)(), (connected)(), (() => props.target.cwd)()] as const, ([active, , , live]) => {
    if (active && live) load(false);
  });

  let searchTimer: ReturnType<typeof setTimeout> | undefined;
  createEffect(query, (q) => {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => setApplied(q.trim()), SEARCH_DEBOUNCE);
  }, { defer: true });
  onCleanup(() => clearTimeout(searchTimer));
  // A new search starts from its first match, not wherever the old list was scrolled.
  createEffect(applied, () => scroller?.scrollTo({ top: 0 }), { defer: true });

  const virtualizer = createVirtualizer({
    get count() {
      return commits().length;
    },
    getScrollElement: () => scroller,
    estimateSize: () => ROW_HEIGHT,
    overscan: 12,
    getItemKey: (index) => commits()[index]?.sha ?? index,
  });

  // Page in as the list nears its end.
  createEffect(() => [virtualizer.getVirtualItems(), commits().length, meta()?.nextCursor, loading()], () => {
    const items = virtualizer.getVirtualItems();
    const last = items[items.length - 1];
    if (last && !(tips() && !applied()) && last.index >= commits().length - 20 && meta()?.nextCursor != null && !loading()) load(true);
  });

  const open = (commit: GitHistoryCommit) => {
    setSelected(commit.sha);
    reviewCommit(props.target.chatId, commit.sha, commit.subject);
  };

  const onKeyDown = (event: KeyboardEvent) => {
    const list = commits();
    if (!list.length) return;
    const index = list.findIndex((c) => c.sha === selected());
    let next = index;
    if (event.key === "ArrowDown") next = Math.min(list.length - 1, index + 1);
    else if (event.key === "ArrowUp") next = Math.max(0, index - 1);
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = list.length - 1;
    else if (event.key === "Enter" && index >= 0) {
      event.preventDefault();
      open(list[index]!);
      return;
    } else return;
    event.preventDefault();
    const commit = list[next];
    if (!commit) return;
    setSelected(commit.sha);
    virtualizer.scrollToIndex(next, { align: "auto" });
    queueMicrotask(() => scroller.querySelector<HTMLElement>(`[data-sha="${commit.sha}"]`)?.focus());
  };

  const comparison = () => {
    const value = meta()?.comparison;
    return value && (value.ahead > 0 || value.behind > 0) ? value : null;
  };
  const count = () => meta()?.totalCount ?? commits().length;

  return (
    <div class="ws-surface-col ws-history" ref={pane}>
      <div class="ws-panel-header ws-history-bar">
        <h2 class="ws-panel-title ws-truncate ws-history-branch">{props.target.archived ? "Saved history" : props.target.branch ?? "HEAD"}</h2>
        <Show when={meta() && !searching()}>
          <span class="ws-history-count">{count().toLocaleString()} {count() === 1 ? "commit" : "commits"}</span>
          <Show when={comparison()}>
            {(c) => (
              <span class="ws-history-compare" title={`Compared with ${c().base}: ${c().ahead} ahead, ${c().behind} behind`}>
                <Show when={c().ahead}><span class="ws-history-ahead">{c().ahead} ahead</span></Show>
                <Show when={c().ahead && c().behind}><span class="ws-faint">·</span></Show>
                <Show when={c().behind}><span class="ws-history-behind">{c().behind} behind</span></Show>
              </span>
            )}
          </Show>
        </Show>
        <div class="ws-grow" />
        <Show when={searching()} fallback={<IconButton icon="magnifer" label="Search commits" size="sm" iconSize={14} onClick={openSearch} />}>
          <div class="ws-search ws-history-search">
            <Icon name="magnifer" size={11} class="ws-faint" />
            <input
              ref={searchInput}
              class="ws-search-input"
              type="search"
              placeholder="Search commits"
              aria-label="Search commits"
              value={query()}
              onInput={(e) => setQuery(e.currentTarget.value)}
              onBlur={() => { if (!query()) closeSearch(); }}
              onKeyDown={(e) => e.key === "Escape" && closeSearch()}
            />
          </div>
        </Show>
        <button type="button" class="ws-history-fetch" disabled={fetching() || !connected()} aria-label="Fetch all" title="Fetch all" onClick={fetchAll}>
          <Icon name="cloud" size={14} class={fetching() ? "ws-history-fetching" : undefined} />
          <Show when={!searching()}><span>{fetching() ? "Fetching…" : "Fetch all"}</span></Show>
        </button>
        <IconButton icon="fold-vertical" label={tips() ? "Show all commits" : "Show branch tips"} size="sm" iconSize={14} active={tips()} aria-pressed={tips() ? "true" : "false"} onClick={() => setTips(!tips())} />
        <IconButton icon="refresh" label="Refresh history" size="sm" iconSize={14} disabled={loading()} class={loading() ? "ws-turning" : undefined} onClick={() => load(false)} />
      </div>
      <Show when={error()}>
        <Banner tone="danger" actions={<Button size="sm" variant="ghost" onClick={() => load(false)}>Retry</Button>}>{error()}</Banner>
      </Show>
      <Show when={props.target.cwd} fallback={<Empty icon="history" title="No checkout" detail="Open a project or thread to see its history." />}>
        <Show when={commits().length || loading()} fallback={<Show when={meta()}><Empty icon="history" title={applied() ? "No matching commits" : tips() ? "No branch tips found" : "No commits found"} /></Show>}>
          <Show when={commits().length}>
            <div class="ws-history-columns" aria-hidden="true">
              <span style={{ width: `${graphWidth()}px` }} />
              <span class="ws-grow">Commit</span>
              <span class="ws-commit-author">Author</span>
              <span class="ws-commit-date">Date</span>
              <span class="ws-commit-sha">SHA</span>
            </div>
          </Show>
          <div class="ws-history-list" ref={scroller} role="listbox" aria-label="Commits" tabindex={-1} onKeyDown={onKeyDown}>
            <div class="ws-tree-sizer" style={{ height: `${virtualizer.getTotalSize()}px` }}>
              <For each={virtualizer.getVirtualItems()}>
                {(item) => {
                  const commit = () => commits()[item.index];
                  const row = () => graph().rows[item.index];
                  return (
                    <Show when={commit()}>
                      {(c) => (
                        <div class="ws-tree-slot" style={{ transform: `translateY(${item.start}px)`, height: `${ROW_HEIGHT}px` }}>
                          <CommitRow
                            commit={c()}
                            row={row()}
                            width={graphWidth()}
                            room={refRoom(paneWidth() - graphWidth() - COLUMNS)}
                            avatar={avatars().get(c().authorEmail.trim().toLowerCase())}
                            selected={selected() === c().sha}
                            focusable={selected() === c().sha || (!selected() && item.index === 0)}
                            onOpen={() => open(c())}
                          />
                        </div>
                      )}
                    </Show>
                  );
                }}
              </For>
            </div>
            <Show when={loading() && !commits().length}>
              <Loading label="Loading history" />
            </Show>
          </div>
        </Show>
      </Show>
    </div>
  );
}

const commitDate = new Intl.DateTimeFormat("en-US", { month: "short", day: "numeric", year: "numeric" });

/** An image's type from the first bytes of its base64 text. */
function imageType(data: string) {
  if (data.startsWith("iVBORw0KGgo")) return "image/png";
  if (data.startsWith("/9j/")) return "image/jpeg";
  if (data.startsWith("R0lGOD")) return "image/gif";
  return data.startsWith("UklGR") ? "image/webp" : null;
}

function CommitRow(props: { commit: GitHistoryCommit; row: GraphRow | undefined; width: number; avatar?: string; room: number; selected: boolean; focusable: boolean; onOpen: () => void }) {
  const short = () => props.commit.sha.slice(0, 7);
  const author = () => props.commit.authorName.trim() || "Unknown";
  const date = () => { const time = Date.parse(props.commit.authoredAt); return Number.isFinite(time) ? commitDate.format(time) : "—"; };
  const fits = () => visibleRefs(props.commit.refs, props.room);
  return (
    <div
      class="ws-commit"
      role="option"
      aria-selected={(props.selected) ? "true" : "false"}
      tabindex={props.focusable ? 0 : -1}
      data-sha={props.commit.sha}
      aria-label={`${props.commit.subject}, ${author()}, ${timeAgo(props.commit.authoredAt)}`}
      onClick={() => props.onOpen()}
    >
      <GraphCell row={props.row} width={props.width} />
      <span class="ws-commit-subject ws-truncate" title={props.commit.subject}>{props.commit.subject || "(no subject)"}</span>
      <Show when={props.commit.refs.length}>
        <span class="ws-commit-refs">
          <For each={props.commit.refs.slice(0, fits())}>{(ref) => <RefBadge reference={ref} />}</For>
          <Show when={props.commit.refs.length > fits()}>
            <span class="ws-ref-more" title={props.commit.refs.slice(fits()).map((ref) => `${refKind(ref)}: ${ref.label}`).join("\n")}>+{props.commit.refs.length - fits()}</span>
          </Show>
        </span>
      </Show>
      <span class="ws-commit-author" title={`${author()} <${props.commit.authorEmail}>`}>
        <span class="ws-commit-avatar">
          <Show when={props.avatar} fallback={[...author()][0]?.toUpperCase() ?? "?"}>{(src) => <img src={src()} alt="" />}</Show>
        </span>
      </span>
      <span class="ws-commit-date" title={new Date(props.commit.authoredAt).toLocaleString()}>{date()}</span>
      <span class="ws-commit-sha">
        <button type="button" tabindex={-1} title="Copy commit SHA" aria-label={`Copy ${short()}`} onClick={(event) => { event.stopPropagation(); void copyText(props.commit.sha, "Commit SHA copied"); }}>{short()}</button>
      </span>
    </div>
  );
}

/** Author, Date and SHA beside the commit, as wide as desktop starts them. */
const COLUMNS = 88 + 88 + 74;
const REF_GAP = 5;
/** Badges take under half of the commit column and always leave its subject readable. */
const refRoom = (column: number) => Math.min((column - 8) * 0.45, column - 8 - 80 - REF_GAP);
const textWidth = (text: string) => text.length * 5.7;

/** How many of a commit's badges fit in `room`, with the count of the others beside them. */
function visibleRefs(refs: GitHistoryRef[], room: number) {
  let visible = 0;
  let badges = 0;
  for (let count = 1; count <= refs.length; count++) {
    badges += Math.min(22 + textWidth(refs[count - 1]!.label), 112);
    const hidden = refs.length - count;
    if (badges + (hidden ? textWidth(`+${hidden}`) : 0) + (count - 1 + (hidden ? 1 : 0)) * REF_GAP <= room) visible = count;
  }
  return visible;
}

const refKind = (ref: GitHistoryRef) => (ref.kind === "tag" ? "Tag" : ref.kind === "remote" ? "Remote branch" : "Branch");

function RefBadge(props: { reference: GitHistoryRef }) {
  const icon = () => (props.reference.kind === "tag" ? "tag" : props.reference.kind === "remote" ? "cloud" : "git-branch");
  return (
    <span class="ws-ref" data-kind={props.reference.kind} title={`${refKind(props.reference)}: ${props.reference.label}`}>
      <Icon name={icon()} size={10} />
      <span class="ws-truncate">{props.reference.label}</span>
    </span>
  );
}

const laneX = (lane: number) => LANE_START + lane * LANE;

function GraphCell(props: { row: GraphRow | undefined; width: number }) {
  const mid = ROW_HEIGHT / 2;
  // A lane change bends over the row's half; straight lanes stay straight.
  const path = (x1: number, y1: number, x2: number, y2: number) => {
    if (x1 === x2) return `M${x1} ${y1}L${x2} ${y2}`;
    const k = (y2 - y1) / 2;
    return `M${x1} ${y1}C${x1} ${y1 + k} ${x2} ${y2 - k} ${x2} ${y2}`;
  };
  return (
    <svg class="ws-graph" width={props.width} height={ROW_HEIGHT} viewBox={`0 0 ${props.width} ${ROW_HEIGHT}`} aria-hidden="true">
      <Show when={props.row}>
        {(row) => (
          <>
            <For keyed={false} each={row().segments}>
              {(segment) => {
                const d = () => {
                  const s = segment();
                  if (s.shape === "through") return path(laneX(s.fromLane), 0, laneX(s.toLane), ROW_HEIGHT);
                  if (s.shape === "incoming") return path(laneX(s.fromLane), 0, laneX(s.toLane), mid);
                  return path(laneX(s.fromLane), mid, laneX(s.toLane), ROW_HEIGHT);
                };
                return <path d={d()} fill="none" stroke-width={STROKE} stroke-linecap="round" class="ws-graph-line" data-color={segment().colorId % 6} />;
              }}
            </For>
            <Show when={row().isHead}>
              <circle cx={laneX(row().nodeLane)} cy={mid} r={NODE_RADIUS + HEAD_RING} fill="none" stroke-width={STROKE} class="ws-graph-line" data-color={row().nodeColorId % 6} />
            </Show>
            <circle cx={laneX(row().nodeLane)} cy={mid} r={NODE_RADIUS} class="ws-graph-node" data-color={row().nodeColorId % 6} />
          </>
        )}
      </Show>
    </svg>
  );
}
