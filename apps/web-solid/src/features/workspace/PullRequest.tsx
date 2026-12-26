// Linked pull requests for a conversation, the repository board, and PR details with checks,
// discussion, files, diffs and status actions. Reads follow crates/ui/src/pull_request_detail.rs; updates are explicit and never resent.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { RpcError } from "@/core/rpc";
import { state } from "@/core/store";
import { openChat, setView } from "@/core/view";
import { internForChat } from "@/core/interns";
import { setCatalog } from "@/features/composer/catalog";
import { draftFor, focusComposer, setDraft } from "@/features/composer/drafts";
import { chatReferences, decorateReferences, referenceClick } from "@/features/transcript/ReferenceMarkdown";
import { issueLabel, type ReferenceCatalog } from "@/features/transcript/references";
import { Icon } from "@/ui/Icon";
import { TerminalSpinner } from "@/ui/loaders";
import { providerMarkdownHtml } from "@/ui/markdown";
import { Button, IconButton, Menu, Tabs, toast, type MenuItem } from "@/ui/primitives";
import { type JSX } from "@solidjs/web";
import { createEffect, createMemo, createSignal, For, Match, Show, Switch } from "solid-js";
import { createAvatar } from "@/core/avatar";
import { parsePatch } from "./diff";
import { addPrompt, checksSummary, checksTone, checkTone, cleanBody, fixAllPrompt, fixPrompt, groupFeedback, sortChecks, statusLine, type CheckTone, type FeedbackItem } from "./feedback";
import { type DiffFocus } from "./placement";
import { PatchDiff } from "./PatchDiff";
import { PullRequestReview } from "../reviews/PullRequestReview";
import { Banner, DiffStat, Empty, Loading, PrStateIcon, SectionHead } from "./parts";
import { errorText, linkedPrMetadataFor, linkedPullRequests, linkRoute, liveSubscribe, readErrorText, setWorkspace, workspace, type Target } from "./store";
import { createFlowRequest, createFlows, createStack, MERGE_METHODS as METHODS, QueueList, QueueRow, queueItem, StackSection, StartOnTop, type MergeMethod as Method } from "./PullRequestFlows";
import { canQueue, queued, removal, repositoryQueue } from "./pull-request-flows";
import type { PullRequestEventAction, PullRequestPolicy } from "./types";
import type { ChangeRequestCheck, ChangeRequestComment, ChangeRequestDetail, ChangeRequestListItem, ChangeRequestPage, ChangeRequestUpdate, SourceControlFrame } from "./types";
import { copyText, plural, timeAgo } from "./util";

type Filter = "authored" | "all" | "reviewing";
const FILTERS: { value: Filter; label: string }[] = [
  { value: "authored", label: "Mine" },
  { value: "reviewing", label: "Reviewing" },
  { value: "all", label: "All" },
];

const openExternal = (url: string) => window.open(url, "_blank", "noopener,noreferrer");

export function PullRequest(props: { target: Target; active: boolean; url?: string; onBack?: ()=>void; listFirst?: boolean; repository?: string }) {
  const own = () => workspace.changeRequests[props.target.chatId]?.changeRequest ?? null;
  const [picked, setPicked] = createSignal<string | null>(null);
  // Start with every linked PR; explicit links can still open a detail directly.
  const focus = () => workspace.pullRequestFocus[props.target.chatId] ?? null;
  const url = () => props.url ?? focus() ?? picked();
  const clearFocus = () => {
    const chatId = props.target.chatId;
    if (focus()) setWorkspace(draft => { draft["pullRequestFocus"]![chatId] = null; });
  };

  return (
    <div class="ws-surface-col ws-pr">
      <Show
        when={url()}
        keyed
        fallback={
          <Show when={!props.listFirst} fallback={
            <PullRequestList
              target={props.target}
              active={props.active}
              ownUrl={own()?.url ?? null}
              repository={props.repository}
              onOpen={setPicked}
            />
          }>
            <LinkedPullRequestList target={props.target} onOpen={setPicked} />
          </Show>
        }
      >
        {(current) => (
          <PullRequestDetail
            target={props.target}
            url={current}
            own={current === own()?.url}
            onBack={() => {
              if(props.url) {props.onBack?.();return;}
              setPicked(null);
              clearFocus();
            }}
          />
        )}
      </Show>
    </div>
  );
}

function LinkedPullRequestList(props: { target: Target; onOpen: (url: string) => void }) {
  const rows = () => linkedPullRequests(props.target.chatId, props.target.deviceId);
  return <>
    <div class="ws-pr-list ws-linked-pr-list" role="list" aria-label="Linked pull requests">
      <For each={rows()} fallback={<Empty icon="pull-request" title="No linked pull requests" detail="Pull requests linked to this conversation appear here." />}>
        {pr => <div role="listitem">
          <button type="button" class="ws-pr-row ws-linked-pr-row"
            title={`${pr.title} · ${pr.url} · ${pr.isDraft ? "Draft" : pr.state}`}
            onClick={() => props.onOpen(pr.url)}>
            <PrStateIcon state={pr.state} draft={pr.isDraft} />
            <span class="ws-linked-pr-number">#{pr.number}</span>
            <span class="ws-linked-pr-title">{pr.title}</span>
            <Show when={linkedPrMetadataFor(pr.url, props.target.deviceId)}>{detail => <DiffStat additions={detail().additions} deletions={detail().deletions} />}</Show>
          </button>
        </div>}
      </For>
    </div>
  </>;
}

function PullRequestList(props: { target: Target; active: boolean; ownUrl: string | null; repository?: string; onOpen: (url: string) => void }) {
  const [repository, setRepository] = createSignal<string | null>(props.repository ?? null);
  const [filter, setFilter] = createSignal<Filter>("authored");
  const [items, setItems] = createSignal<ChangeRequestListItem[]>([]);
  const [next, setNext] = createSignal<string | null>(null);
  const [total, setTotal] = createSignal<number | null>(null);
  const [loading, setLoading] = createSignal(false);
  const [loaded, setLoaded] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const flows = createFlows(() => props.target);
  const waiting = () => { const value = flows(), repo = repository(); return value && repo && filter() === "all" ? repositoryQueue(value, repo) : []; };
  /** One waiting in the queue is already listed there. */
  const rest = () => { const urls = new Set(waiting().map((entry) => entry.url)); return items().filter((item) => !urls.has(item.url)); };
  const removed = (item: ChangeRequestListItem) => { const value = flows(); return value ? removal(value, item.url, item.headRefOid) : null; };
  let seq = 0;
  const connected = () => state.connection.kind === "connected";
  const cwd = () => (props.target.archived ? props.target.space?.path ?? props.target.cwd : props.target.cwd);

  const page = (append: boolean, repo = repository()) => {
    if (!repo) return;
    const id = ++seq;
    setLoading(true);
    rpc
      .call<ChangeRequestPage>(M.LIST_CHANGE_REQUEST_PAGE, {
        repository: repo,
        filter: filter(),
        after: append ? next() : null,
        refresh: true,
        targetDeviceId: props.target.deviceId,
      })
      .then(
        (result) => {
          if (id !== seq) return;
          (() => {
            const seen = new Set(append ? items().map((i) => i.url) : []);
            setItems([...(append ? items() : []), ...result.items.filter((i) => !seen.has(i.url))]);
            setNext(result.nextCursor ?? null);
            setTotal(result.totalCount ?? null);
            setError(null);
            setLoaded(true);
          })();
        },
        (e) => id === seq && setError(readErrorText(e, "Couldn't list pull requests.", true)),
      )
      .finally(() => id === seq && setLoading(false));
  };

  const refresh = () => {
    const path = cwd();
    if (!connected()) return setError("Reconnect to read pull requests.");
    if (repository()) return page(false);
    if (!path) return setError("Select a project to browse its pull requests.");
    const id = ++seq;
    setLoading(true);
    rpc.call<string | null>(M.GET_CHANGE_REQUEST_REPOSITORY, { cwd: path, targetDeviceId: props.target.deviceId }).then(
      (repo) => {
        if (id !== seq) return;
        setLoading(false);
        if (!repo) {
          setLoaded(true);
          setError(null);
          return;
        }
        setRepository(repo);
        page(false, repo);
      },
      (e) => {
        if (id !== seq) return;
        setLoading(false);
        setError(readErrorText(e, "Couldn't find this project's repository.", true));
      },
    );
  };

  createEffect(() => [(() => props.active)(), (connected)(), (() => state.epoch)()] as const, ([active, live]) => { void (active && live && refresh()); });
  createEffect(filter, () => page(false), { defer: true });

  return (
    <>
      <div class="ws-panel-header">
        <Icon name="pull-request" size={14} class="ws-muted" />
        <h2 class="ws-panel-title ws-truncate" title={repository() ?? undefined}>{repository() ?? "Pull requests"}</h2>
        <Show when={total() !== null}>
          <span class="ws-faint ws-small">{total()}</span>
        </Show>
        <div class="ws-grow" />
        <IconButton icon="refresh" label="Refresh pull requests" size="sm" iconSize={14} disabled={loading()} class={loading() ? "ws-turning" : undefined} onClick={refresh} />
      </div>
      <Show when={repository()}>
        <div class="ws-subbar">
          <Tabs label="Filter pull requests" value={filter()} items={FILTERS} onChange={setFilter} />
        </div>
      </Show>
      <Show when={error()}>
        <Banner tone="danger" actions={<Button size="sm" variant="ghost" onClick={refresh}>Retry</Button>}>{error()}</Banner>
      </Show>
      <Show when={loaded() && !repository() && !error()}>
        <Empty icon="pull-request" title="No GitHub repository" detail="This project has no GitHub remote, so it has no pull requests to show." />
      </Show>
      <Show when={repository()}>
        <div class="ws-pr-list" role="list" aria-label="Pull requests">
          <QueueList target={props.target} rows={waiting()} onOpen={props.onOpen} />
          <For
            each={rest()}
            fallback={
              <Show when={loaded() && !loading() && !waiting().length}>
                <Empty icon="pull-request" title="No pull requests" detail={filter() === "authored" ? "You have no open pull requests here." : filter() === "reviewing" ? "Nothing is waiting for your review." : "This repository has no open pull requests."} />
              </Show>
            }
          >
            {(item) => (
              <div role="listitem">
                <button type="button" class="ws-pr-row" onClick={() => props.onOpen(item.url)}>
                  <PrStateIcon state={item.state} draft={item.isDraft} />
                  <div class="ws-pr-row-main">
                    <div class="ws-pr-row-title ws-truncate">
                      {item.title}
                      <Show when={item.url === props.ownUrl}>
                        <span class="ws-chip">This branch</span>
                      </Show>
                    </div>
                    <div class="ws-faint ws-small ws-truncate">
                      #{item.number} · {item.author.login} ·{" "}
                      <Show when={removed(item)} fallback={
                        <>
                          updated {timeAgo(item.updatedAt)}
                          <Show when={item.ci && item.ci.state !== "unknown" && item.ci.state !== "noChecks"}> · <CiLabel state={item.ci!.state} /></Show>
                        </>
                      }>
                        {(text) => <span class="ws-danger" title={`Left the queue: ${text()}`}>{text()}</span>}
                      </Show>
                    </div>
                  </div>
                  <DiffStat additions={item.additions} deletions={item.deletions} />
                </button>
              </div>
            )}
          </For>
          <Show when={next()}>
            <div class="ws-pr-more">
              <Button size="sm" variant="ghost" disabled={loading()} onClick={() => page(true)}>{loading() ? "Loading…" : "Load more"}</Button>
            </div>
          </Show>
        </div>
      </Show>
    </>
  );
}

function CiLabel(props: { state: string }) {
  const text = () =>
    ({ pending: "CI pending", passed: "CI passed", skipped: "CI skipped", failed: "CI failing", noChecks: "No checks reported" })[props.state] ?? "CI unavailable";
  return <span data-tone={props.state === "failed" ? "danger" : props.state === "passed" ? "success" : undefined} class="ws-ci">{text()}</span>;
}

type DetailTab = "overview" | "activity" | "files";

/** Comment drafts survive switching between pull requests in this tab. */
const drafts = new Map<string, string>();
/** Pull requests whose last comment post lost its receipt. */
const uncertain = new Set<string>();

/** Kinds of pull request activity, grouped as the settings menu shows them; defaults match the engine's. */
const POLICY_GROUPS: { label: string; kinds: string[]; fallback: PullRequestEventAction; bots?: boolean }[] = [
  { label: "Comments and reviews", kinds: ["comment", "review", "review-comment"], fallback: "wake" },
  { label: "Failed checks", kinds: ["checks-failed"], fallback: "wake" },
  { label: "Checks passing again", kinds: ["checks-passed"], fallback: "wake" },
  { label: "Merge conflicts", kinds: ["conflict"], fallback: "wake" },
  { label: "Merged, closed or reopened", kinds: ["merged", "closed", "reopened"], fallback: "context" },
  { label: "Bot comments", kinds: [], fallback: "ignore", bots: true },
];
const ACTION_LABELS: Record<PullRequestEventAction, string> = { wake: "Start a turn", context: "Note for next turn", ignore: "Ignore" };
const NEXT_ACTION: Record<PullRequestEventAction, PullRequestEventAction> = { wake: "context", context: "ignore", ignore: "wake" };

/** One row per group showing what it does now; choosing a row moves it to the next choice. */
function policyItems(policy: PullRequestPolicy, save: (policy: PullRequestPolicy) => void): MenuItem[] {
  return POLICY_GROUPS.map((group) => {
    const current = group.bots ? policy.bots ?? group.fallback : policy.actions?.[group.kinds[0]!] ?? group.fallback;
    const next = NEXT_ACTION[current];
    return {
      label: `${group.label}: ${ACTION_LABELS[current]}`,
      onSelect: () => {
        if (group.bots) return save({ ...policy, bots: next });
        const actions = { ...(policy.actions ?? {}) };
        for (const kind of group.kinds) actions[kind] = next;
        save({ ...policy, actions });
      },
    };
  });
}

/** Which chat this pull request is linked to: that chat hears its comments, reviews and check results. */
function LinkRow(props: { target: Target; url: string }) {
  const [busy, setBusy] = createSignal(false);
  const [failed, setFailed] = createSignal<string | null>(null);
  const owner = () => workspace.ownedPullRequests.find((pr) => pr.url === props.url) ?? null;
  const mine = () => owner()?.chatKey === `chat:${props.target.chatId}`;
  const otherTitle = () => {
    const id = owner()?.chatKey.slice(5);
    return id ? state.chats[id]?.title || "another chat" : null;
  };
  const act = (method: string, params: Record<string, unknown>) => {
    setBusy(true);
    setFailed(null);
    rpc
      .call(method, { chatId: props.target.chatId, url: props.url, ...linkRoute(props.target), ...params })
      .catch((e) => setFailed(errorText(e)))
      .finally(() => setBusy(false));
  };
  return (
    <div class="ws-pr-meta ws-small">
      <Icon name="link" size={12} />
      <Switch fallback={<span class="ws-muted">Not linked to a chat</span>}>
        <Match when={mine()}>
          <span title="Comments, reviews and check results on this pull request come to this chat.">Linked to this chat</span>
        </Match>
        <Match when={owner()}>
          <span class="ws-muted ws-truncate">Linked to {otherTitle()}</span>
        </Match>
      </Switch>
      <div class="ws-grow" />
      <Show
        when={mine()}
        fallback={<Button size="sm" variant="ghost" disabled={busy()} onClick={() => act(M.CLAIM_PULL_REQUEST, { source: "manual" })}>{owner() ? "Link here instead" : "Link to this chat"}</Button>}
      >
        <Menu
          placement="bottom-end"
          trigger={(p) => (
            <button {...p} type="button" class="icon-btn" data-size="sm" aria-label="What reaches this chat" title="What reaches this chat" disabled={busy()}>
              <Icon name="settings" size={12} />
            </button>
          )}
          items={policyItems(owner()?.policy ?? {}, (policy) => act(M.SET_PULL_REQUEST_POLICY, { policy }))}
        />
        <Button size="sm" variant="ghost" disabled={busy()} onClick={() => act(M.RELEASE_PULL_REQUEST, {})}>Unlink</Button>
      </Show>
      <Show when={failed()}>
        <span class="ws-danger ws-truncate" title={failed() ?? undefined}>{failed()}</span>
      </Show>
    </div>
  );
}

function PullRequestDetail(props: { target: Target; url: string; own: boolean; onBack: () => void }) {
  const [detail, setDetail] = createSignal<ChangeRequestDetail | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  // Keyed by URL in the parent, so these seeds are read once per pull request.
  // eslint-disable-next-line solid/reactivity
  const [notice, setNotice] = createSignal<string | null>(uncertain.has(props.url) ? "Comment delivery was uncertain. Check the discussion before posting again." : null);
  const [loading, setLoading] = createSignal(false);
  const [tab, setTab] = createSignal<DetailTab>("overview");
  const [diffFocus, setDiffFocus] = createSignal<DiffFocus | null>(null);
  const [updating, setUpdating] = createSignal<string | null>(null);
  const [patch, setPatch] = createSignal<string | null>(null);
  const [patchError, setPatchError] = createSignal<string | null>(null);
  // eslint-disable-next-line solid/reactivity
  const [comment, setComment] = createSignal(drafts.get(props.url) ?? "");
  const [posting, setPosting] = createSignal(false);
  const [starting, setStarting] = createSignal(false);
  const [refreshed, setRefreshed] = createSignal(0);
  const flows = createFlows(() => props.target);
  const stack = createStack(() => props.target, () => props.url, () => { const d = detail(); return d && `${d.state} ${d.headRefOid} ${d.baseRefName} ${refreshed()}`; }, flows);
  const flow = createFlowRequest(() => props.target, setNotice);
  const queueEntry = () => { const value = flows(); return value ? queued(value, props.url) : undefined; };
  /** Merged, its status says so; why its stack stopped is under the stack. */
  const queueShown = () => { const entry = queueEntry(); return entry && entry.state !== "merged" && !(entry.stack && entry.state === "removed") ? entry : undefined; };
  // Just merged by it counts too: the page hasn't read that yet.
  const inQueue = () => { const entry = queueEntry(); return !!entry && entry.state !== "removed"; };
  const connected = () => state.connection.kind === "connected";
  let seq = 0;

  const host = (params: Record<string, unknown>) => ({ ...params, targetDeviceId: props.target.deviceId });

  const read = (refresh = true) => {
    if (!connected()) return setError("Reconnect to read this pull request.");
    const id = ++seq;
    setLoading(true);
    rpc
      .call<ChangeRequestDetail>(M.GET_CHANGE_REQUEST, host({ url: props.url, refresh }))
      .then(
        (value) => {
          if (id !== seq) return;
          setDetail(value);
          setError(null);
        },
        (e) => id === seq && setError(readErrorText(e, "Couldn't read this pull request.", true)),
      )
      .finally(() => id === seq && setLoading(false));
  };

  // A live watch keeps the detail current; a first read seeds it quickly.
  createEffect(() => [(connected)(), (() => state.epoch)()] as const, ([live]) => {
    const cleanups: (() => void)[] = [];
    if (!live) return;
    read(false);
    // Watch frames carry the summary, which has no inline review threads (desktop's
    // pull_request_detail.rs): the first frame only seeds an empty view, and threads carry over.
    let seen: string | null = null;
    let seeded = false;
    const sub = liveSubscribe<SourceControlFrame>(
      M.WATCH_CHANGE_REQUEST,
      host({ url: props.url }),
      (frame) => {
        if (frame.reset) (() => (setDetail(null), setPatch(null)))();
        if (frame.error) setError(frame.error);
        const snapshot = frame.snapshot as unknown as ChangeRequestDetail | null | undefined;
        if (frame.refreshing || !snapshot || typeof snapshot !== "object" || !("url" in snapshot)) return;
        const key = JSON.stringify(snapshot);
        if (key === seen) return void setError(null);
        if (!seeded) {
          seeded = true;
          if (detail()) return;
        }
        seen = key;
        const old = detail();
        setDetail(old && old.headRefOid === snapshot.headRefOid ? { ...snapshot, reviewThreads: old.reviewThreads } : snapshot);
        setError(null);
      },
    );
    cleanups.push(() => sub.cancel());

    return () => cleanups.forEach(cleanup => cleanup());
  });

  const loadPatch = () => {
    const d = detail();
    if (!d) return;
    setPatchError(null);
    rpc.call<string | { patch?: string }>(M.GET_CHANGE_REQUEST_DIFF, host({ url: d.url, headRefOid: d.headRefOid, baseRefOid: d.baseRefOid })).then(
      (value) => {
        if (detail()?.headRefOid !== d.headRefOid) return;
        setPatch(typeof value === "string" ? value : value?.patch ?? "");
      },
      (e) => setPatchError(readErrorText(e, "Couldn't read the diff.")),
    );
  };
  createEffect(() => [(tab)(), (() => detail()?.headRefOid)()] as const, ([t, head]) => { void (t === "files" && head && patch() === null && loadPatch()); });
  createEffect(() => detail()?.headRefOid, () => { void (setPatch(null)); }, { defer: true });

  const update = (change: ChangeRequestUpdate, label: string) => {
    const d = detail();
    if (!d || updating()) return;
    const merging = change.kind === "merge" || change.kind === "enableAutoMerge";
    setUpdating(label);
    setNotice(null);
    rpc
      .call<{ refusal?: string | null }>(merging ? M.UPDATE_CHANGE_REQUEST_AT_HEAD : M.UPDATE_CHANGE_REQUEST, host({ url: d.url, update: change, headRefOid: d.headRefOid }))
      .then(
        (result) => {
          if (result?.refusal) setNotice(result.refusal);
          read();
        },
        (e) => {
          if (e instanceof RpcError && e.outcomeUnknown) setNotice("The connection dropped. Refresh the pull request before trying again; the change may have been made.");
          else setNotice(errorText(e, "GitHub refused the change."));
        },
      )
      .finally(() => setUpdating(null));
  };

  const post = () => {
    const body = comment();
    if (!body.trim() || posting()) return;
    if (new TextEncoder().encode(body).length > 60000) return setNotice("Enter a comment of at most 60,000 bytes.");
    setPosting(true);
    setNotice(null);
    rpc
      .call(M.POST_CHANGE_REQUEST_COMMENT, host({ url: props.url, body }))
      .then(
        () => {
          uncertain.delete(props.url);
          drafts.delete(props.url);
          setComment("");
          read();
        },
        (e) => {
          if (e instanceof RpcError && e.outcomeUnknown) {
            uncertain.add(props.url);
            setNotice("Comment delivery is uncertain. Refresh the discussion before posting again.");
          } else setNotice(errorText(e, "Couldn't post the comment."));
        },
      )
      .finally(() => setPosting(false));
  };

  createEffect(() => [comment(), props.url], () => {
    const text = comment();
    if (text) drafts.set(props.url, text);
    else drafts.delete(props.url);
  });

  const open = () => detail()?.state.toUpperCase() === "OPEN";
  const merged = () => detail()?.state.toUpperCase() === "MERGED";
  const activity = createMemo(() => {
    const d = detail();
    if (!d) return [];
    const all = [...d.comments, ...d.reviews, ...(d.reviewThreads ?? []).flatMap((t) => t.comments)].filter((c) => c.body.trim() || c.state);
    const seen = new Set<string>();
    return all
      .filter((c) => (c.id ? !seen.has(c.id) && (seen.add(c.id), true) : true))
      .sort((a, b) => Date.parse(a.submittedAt || a.createdAt) - Date.parse(b.submittedAt || b.createdAt));
  });
  const references = chatReferences({ get chatId() { return props.target.chatId; } });
  const chat = () => state.chats[props.target.chatId];
  const issue = () => {
    const url = detail()?.url.replace(/\/$/, "");
    return internForChat(props.target.chatId)?.issues.find((i) => i.pullRequests.some((pr) => pr.url.replace(/\/$/, "") === url));
  };

  /** Puts a fix prompt into the linked chat's composer, or the current chat's, without sending it. */
  const addToChat = (text: string, what: string, replaces: string[] = []) => {
    const linked = workspace.ownedPullRequests.find(pr => pr.url.replace(/\/$/, "") === props.url.replace(/\/$/, ""))?.chatKey;
    const linkedId = linked?.startsWith("chat:") ? linked.slice(5) : undefined;
    const chatId = (linkedId && state.chats[linkedId] ? linkedId : chat()?.id) ?? "";
    setDraft(chatId, { text: addPrompt(draftFor(chatId).text, text, replaces) });
    if (chatId) openChat(chatId);
    else {
      setCatalog(draft => {
        Object.assign(draft.draft, { deviceId: props.target.deviceId, noProject: !props.target.space, accountId: undefined, accountDeviceId: undefined, accountHarness: undefined });
      });
      setView(draft => {
        draft.selectedChatId = null;
        draft.draftProjectPath = props.target.space?.path ?? null;
        draft.route = { kind: "chat" };
      });
    }
    queueMicrotask(focusComposer);
    toast(`${what} added to the chat`);
  };

  const statusItems = (): MenuItem[] => {
    const d = detail();
    if (!d) return [];
    const items: MenuItem[] = [];
    if (open()) {
      items.push(d.isDraft ? { label: "Mark ready for review", icon: "eye", onSelect: () => update({ kind: "markReady" }, "Marking ready") } : { label: "Convert to draft", icon: "git-state-draft", onSelect: () => update({ kind: "markDraft" }, "Converting to draft") });
      if (d.autoMergeRequest) items.push({ label: "Disable auto-merge", icon: "close", onSelect: () => update({ kind: "disableAutoMerge" }, "Disabling auto-merge") });
      else for (const m of METHODS) items.push({ label: `Auto-merge: ${m.label.toLowerCase()}`, icon: "clock-circle", onSelect: () => update({ kind: "enableAutoMerge", method: m.value }, "Enabling auto-merge") });
      if (flows()) items.push({ label: "Start a pull request on top", icon: "git-branch", onSelect: () => setStarting(true) });
      items.push({ label: "", separator: true }, { label: "Close pull request", icon: "git-state-closed", danger: true, onSelect: () => update({ kind: "close" }, "Closing") });
    } else if (!merged()) items.push({ label: "Reopen pull request", icon: "git-state-open", onSelect: () => update({ kind: "reopen" }, "Reopening") });
    items.push({ label: "", separator: true }, { label: "Copy link", icon: "copy", onSelect: () => void copyText(d.url, "Link copied") }, { label: "Open on GitHub", icon: "arrow-up-right", onSelect: () => openExternal(d.url) });
    return items;
  };

  return (
    <>
      <div class="ws-panel-header">
        <IconButton icon="alt-arrow-left" label="All pull requests" size="sm" iconSize={14} onClick={() => props.onBack()} />
        <Show when={detail()} fallback={<h2 class="ws-panel-title ws-truncate">Pull request</h2>}>
          {(d) => (
            <>
              <PrStateIcon state={d().state} draft={d().isDraft} />
              <h2 class="ws-panel-title ws-truncate" title={d().title}>#{d().number}</h2>
            </>
          )}
        </Show>
        <div class="ws-grow" />
        <Show when={updating()}>
          <span class="ws-muted ws-small">{updating()}…</span>
        </Show>
        <Show when={open() && detail()}>
          {(d) => <MergeControl detail={d()} busy={!!updating() || flow.busy()} queued={inQueue()} queue={stack() && flows() && canQueue(stack()!, flows()!, props.url) ? queueItem(stack()!, (method) => void flow.send(M.ADD_TO_MERGE_QUEUE, { url: d().url, method })) : undefined} onMerge={(method) => update({ kind: "merge", method }, "Merging")} onReady={() => update({ kind: "markReady" }, "Marking ready")} />}
        </Show>
        <IconButton icon="refresh" label="Refresh pull request" size="sm" iconSize={14} disabled={loading()} class={loading() ? "ws-turning" : undefined} onClick={() => { read(); setRefreshed((n) => n + 1); }} />
        <Show when={detail()}>
          <Menu
            placement="bottom-end"
            trigger={(p) => (
              <button {...p} type="button" class="icon-btn" data-size="sm" aria-label="Pull request actions" title="Pull request actions" disabled={!!updating()}>
                <Icon name="more-horizontal" size={14} />
              </button>
            )}
            items={statusItems()}
          />
        </Show>
      </div>
      <Show when={error()}>
        <Banner tone="danger" actions={<Button size="sm" variant="ghost" onClick={() => read()}>Retry</Button>}>{error()}</Banner>
      </Show>
      <Show when={notice()}>
        <Banner tone="warning">{notice()}</Banner>
      </Show>
      <Show when={detail()} fallback={<Show when={!error()}><Loading label="Loading pull request" /></Show>}>
        {(d) => (
          <div class="ws-pr-detail">
            <div class="ws-subbar">
              <Tabs
                label="Pull request sections"
                value={tab()}
                onChange={setTab}
                items={[
                  { value: "overview", label: "Overview" },
                  { value: "activity", label: activity().length ? `Activity ${activity().length}` : "Activity" },
                  { value: "files", label: `Files ${d().files.length}` },
                ]}
              />
            </div>
            <Switch>
              <Match when={tab() === "overview"}>
                <div class="ws-pr-scroll">
                  <div class="ws-pr-head">
                    <h3 class="ws-pr-title">{d().title}</h3>
                    <div class="ws-pr-meta">
                      <Avatar login={d().author.login} />
                      <span class="ws-pr-author">{d().author.login}</span>
                      <span class="ws-faint">· #{d().number}</span>
                      <Show when={props.own}>
                        <span class="ws-chip">This branch</span>
                      </Show>
                    </div>
                  </div>
                  <dl class="ws-pr-props">
                    <Property icon="git-branch" label="Branch">
                      <span class="ws-truncate ws-pr-branch" title={d().headRefName}>{d().headRefName}</span>
                      <Icon name="alt-arrow-right" size={12} class="ws-faint" />
                      <span class="ws-pr-branch">{d().baseRefName}</span>
                      <span class="ws-faint ws-nowrap">{plural(d().files.length, "file")}</span>
                      <DiffStat additions={d().additions} deletions={d().deletions} />
                    </Property>
                    <Property icon="pull-request" label="Status">
                      <StatusText detail={d()} />
                    </Property>
                    <Show when={queueShown()}>
                      {(entry) => <Property icon="clock-circle" label="Queue"><QueueRow entry={entry()} request={flow} /></Property>}
                    </Show>
                    <Property icon="eye" label="Reviews">
                      <span class="ws-truncate">{reviewsText(d())}</span>
                    </Property>
                    <Property icon="link" label="Chat">
                      <Show when={chat()}><LinkRow target={props.target} url={props.url} /></Show>
                    </Property>
                    <Show when={d().statusCheckRollup.length}>
                      <Property icon="pr-checks" label="Checks">
                        <CheckMark tone={checksTone(d().statusCheckRollup)} />
                        <span class="ws-truncate">{checksSummary(d().statusCheckRollup)}</span>
                      </Property>
                    </Show>
                    <Show when={chat()}>
                      <Property icon="chat-round-line" label="Thread">
                        <ReferenceText text={props.target.chatId} references={references()} chatId={props.target.chatId} />
                      </Property>
                    </Show>
                    <Show when={issue()}>
                      {(found) => (
                        <Property icon="checklist" label="Issue">
                          <ReferenceText text={`${issueLabel(found().number)} ${found().details.title}`} references={references()} chatId={props.target.chatId} />
                        </Property>
                      )}
                    </Show>
                  </dl>
                  <Description body={d().body} references={references()} chatId={props.target.chatId} />
                  <Show when={flows() && (stack()?.entries.length ?? 0) + (queueEntry()?.stack ? 1 : 0) > 1 && stack()}>
                    {(value) => <StackSection target={props.target} url={props.url} stack={value()} flows={flows()!} request={flow} />}
                  </Show>
                  <Show when={d().statusCheckRollup.length}>
                    <ChecksSection checks={d().statusCheckRollup} />
                  </Show>
                  <PullRequestReview
                    url={props.url}
                    deviceId={props.target.deviceId}
                    head={d().headRefOid}
                    threads={d().reviewThreads}
                    onPosted={() => read(true)}
                    onOpenFinding={(f) => {
                      setDiffFocus({ path: f.path, line: f.startLine, end: f.endLine, side: f.side, key: Date.now() });
                      setTab("files");
                    }}
                  />
                  <FeedbackSection detail={d()} onAdd={addToChat} />
                </div>
              </Match>
              <Match when={tab() === "activity"}>
                <div class="ws-pr-scroll">
                  <For each={activity()} fallback={<Empty icon="chat-round-line" title="No discussion yet" />}>
                    {(c) => <CommentView comment={c} />}
                  </For>
                </div>
                <form
                  class="ws-pr-compose"
                  onSubmit={(e) => {
                    e.preventDefault();
                    post();
                  }}
                >
                  <textarea
                    class="field ws-textarea"
                    rows={3}
                    placeholder="Write a comment…"
                    aria-label="Comment"
                    value={comment()}
                    onInput={(e) => setComment(e.currentTarget.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                        e.preventDefault();
                        post();
                      }
                    }}
                  />
                  <div class="ws-form-row">
                    <span class="ws-faint ws-small ws-grow">Posts to GitHub as you.</span>
                    <Button size="sm" variant="primary" type="submit" disabled={!comment().trim() || posting() || !connected()}>{posting() ? "Posting…" : "Comment"}</Button>
                  </div>
                </form>
              </Match>
              <Match when={tab() === "files"}>
                <Show when={patchError()}>
                  <Banner tone="danger" actions={<Button size="sm" variant="ghost" onClick={loadPatch}>Retry</Button>}>{patchError()}</Banner>
                </Show>
                <Show when={patch() !== null} fallback={<Show when={!patchError()}><Loading label="Loading diff" /></Show>}>
                  <PatchView patch={patch() ?? ""} label={`${plural(d().files.length, "changed file")}`} threads={d().reviewThreads} focus={diffFocus()} />
                </Show>
              </Match>
            </Switch>
          </div>
        )}
      </Show>
      <Show when={starting() && detail()}>
        {(d) => <StartOnTop target={props.target} url={d().url} number={d().number} branch={d().headRefName} onClose={() => setStarting(false)} />}
      </Show>
    </>
  );
}

function PatchView(props: { patch: string; label: string; threads?: ChangeRequestDetail["reviewThreads"]; focus?: DiffFocus | null }) {
  const empty = createMemo(() => parsePatch(props.patch).length === 0);
  return (
    <Show when={!empty()} fallback={<Empty icon="document" title="No file changes" />}>
      <PatchDiff patch={props.patch} label={props.label} threads={props.threads} focus={props.focus} />
    </Show>
  );
}

function reviewLabel(decision: string) {
  switch (decision.toUpperCase()) {
    case "APPROVED":
      return "Approved";
    case "CHANGES_REQUESTED":
      return "Changes requested";
    case "REVIEW_REQUIRED":
      return "Awaiting review";
    default:
      return "";
  }
}

function reviewsText(detail: ChangeRequestDetail) {
  const reviewers = [...new Set(detail.reviews.filter((r) => r.author.login && r.author.login !== detail.author.login).map((r) => r.author.login))];
  const decision = reviewLabel(detail.reviewDecision);
  if (!reviewers.length) return decision || "No reviews";
  return decision ? `${decision} · ${reviewers.join(", ")}` : reviewers.join(", ");
}

function Property(props: { icon: string; label: string; children: JSX.Element }) {
  return (
    <div class="ws-pr-prop">
      <dt><Icon name={props.icon} size={14} class="ws-pr-prop-icon" />{props.label}</dt>
      <dd>{props.children}</dd>
    </div>
  );
}

function StatusText(props: { detail: ChangeRequestDetail }) {
  const status = () => statusLine(props.detail);
  return (
    <span class="ws-pr-status ws-truncate">
      <PrStateIcon state={props.detail.state} draft={props.detail.isDraft} />
      <span class="ws-pr-state" data-tone={status().tone}>{status().state}</span>
      <Show when={status().detail}>
        <span class="ws-faint">·</span>
        <span class="ws-muted">{status().detail}</span>
      </Show>
    </span>
  );
}

/** A quiet merge button that turns primary only once merging it is the next step. */
function MergeControl(props: { detail: ChangeRequestDetail; busy: boolean; queued: boolean; queue?: MenuItem; onMerge: (method: Method) => void; onReady: () => void }) {
  const conflicted = () => props.detail.mergeable.toUpperCase() === "CONFLICTING";
  return (
    <div class="ws-pr-merge">
      <Show when={!props.detail.isDraft} fallback={<Button size="sm" disabled={props.busy} onClick={() => props.onReady()}>Ready for review</Button>}>
        <Menu
          placement="bottom-end"
          trigger={(p) => (
            <button {...p} type="button" class="btn" data-variant={statusLine(props.detail).ready && !props.queued ? "primary" : "default"} data-size="sm" title={props.queued ? "In the merge queue" : undefined} disabled={props.busy || props.queued || conflicted()}>
              <Icon name="git-merge" size={14} />
              Merge
              <Icon name="alt-arrow-down" size={12} />
            </button>
          )}
          items={[...METHODS.map((m) => ({ label: m.label, onSelect: () => props.onMerge(m.value) })), ...(props.queue ? [{ label: "", separator: true }, props.queue] : [])]}
        />
      </Show>
    </div>
  );
}

const escapeHtml = (text: string) => text.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

/** Plain text with issue, pull request and thread references drawn as the transcript's chips. */
function ReferenceText(props: { text: string; references: ReferenceCatalog; chatId: string }) {
  return (
    // eslint-disable-next-line solid/no-innerhtml -- escaped text; decorateReferences only adds chip anchors
    <span class="ws-pr-ref ws-truncate" innerHTML={decorateReferences(escapeHtml(props.text), props.references)} onClick={(event) => referenceClick(event, props.references, props.chatId)} />
  );
}

function Description(props: { body: string; references: ReferenceCatalog; chatId: string }) {
  const [expanded, setExpanded] = createSignal(false);
  const long = () => props.body.length > 360 || props.body.split("\n").length > 8;
  return (
    <section class="ws-pr-section" aria-label="Description">
      <div class="ws-section-label">Description</div>
      <Show when={props.body.trim()} fallback={<div class="ws-faint ws-small">No description provided.</div>}>
        <div class="ws-pr-desc" data-clamped={long() && !expanded() ? "" : undefined}>
          <MarkdownBody text={props.body} references={props.references} chatId={props.chatId} />
        </div>
        <Show when={long()}>
          <button type="button" class="ws-pr-link" aria-expanded={expanded() ? "true" : "false"} onClick={() => setExpanded(!expanded())}>{expanded() ? "Show less" : "Show more"}</button>
        </Show>
      </Show>
    </section>
  );
}

const CHECK_LABELS: Record<CheckTone, string> = { running: "Running", failed: "Failed", passed: "Passed", skipped: "Skipped" };

function CheckMark(props: { tone: CheckTone }) {
  return (
    <span class="ws-check-mark" data-tone={props.tone}>
      <Switch fallback={<Icon name="check" size={14} label={CHECK_LABELS[props.tone]} />}>
        <Match when={props.tone === "running"}><TerminalSpinner size={13} label={CHECK_LABELS.running} /></Match>
        <Match when={props.tone === "failed"}><Icon name="close" size={14} label={CHECK_LABELS.failed} /></Match>
        <Match when={props.tone === "skipped"}><span class="ws-check-skip" role="img" aria-label={CHECK_LABELS.skipped} /></Match>
      </Switch>
    </span>
  );
}

function ChecksSection(props: { checks: ChangeRequestCheck[] }) {
  const [open, setOpen] = createSignal(true);
  return (
    <section class="ws-pr-section" aria-label="Checks">
      <SectionHead label="Checks" count={props.checks.length} open={open()} onToggle={() => setOpen(!open())} />
      <Show when={open()}>
        <For each={sortChecks(props.checks)}>{(check) => <CheckRow check={check} />}</For>
      </Show>
    </section>
  );
}

function CheckRow(props: { check: ChangeRequestCheck }) {
  const tone = () => checkTone(props.check);
  const name = () => props.check.name || props.check.context;
  const link = () => props.check.detailsUrl || props.check.targetUrl;
  return (
    <div class="ws-check-row" data-tone={tone()}>
      <CheckMark tone={tone()} />
      <span class="ws-truncate ws-grow">{name()}</span>
      <span class="ws-faint">{CHECK_LABELS[tone()]}</span>
      <Show when={link()} fallback={<span class="ws-check-link" />}>
        {(href) => <IconButton class="ws-check-link" icon="arrow-up-right" label={`Open ${name()}`} size="sm" iconSize={12} onClick={() => openExternal(href())} />}
      </Show>
    </div>
  );
}

function FeedbackSection(props: { detail: ChangeRequestDetail; onAdd: (text: string, what: string, replaces?: string[]) => void }) {
  const groups = createMemo(() => groupFeedback(props.detail));
  const [open, setOpen] = createSignal(true);
  const [showClosed, setShowClosed] = createSignal(false);
  return (
    <Show when={groups().open.length || groups().closed.length}>
      <section class="ws-pr-section" aria-label="Feedback">
        <SectionHead label="Feedback" count={groups().open.length} open={open()} onToggle={() => setOpen(!open())}>
          <Show when={groups().open.length}>
            <Button size="sm" variant="ghost" icon="pr-add-to-chat" class="ws-fb-add-all" onClick={() => props.onAdd(fixAllPrompt(groups().open, props.detail), plural(groups().open.length, "comment"), groups().open.map(fixPrompt))}>Add all</Button>
          </Show>
        </SectionHead>
        <Show when={open()}>
          <Show when={groups().open.length}>
            <div class="ws-fb-list" role="list" aria-label="Open feedback">
              <For each={groups().open}>{(item) => <FeedbackRow item={item} onAdd={(text) => props.onAdd(text, "Comment")} />}</For>
            </div>
          </Show>
          <Show when={groups().closed.length}>
            <button type="button" class="ws-pr-link ws-fb-closed-toggle" aria-expanded={showClosed() ? "true" : "false"} onClick={() => setShowClosed(!showClosed())}>
              <Icon name="check" size={12} />
              {groups().closed.length} resolved
              <Icon name={showClosed() ? "alt-arrow-down" : "alt-arrow-right"} size={12} />
            </button>
            <Show when={showClosed()}>
              <div class="ws-fb-list" role="list" aria-label="Resolved feedback">
                <For each={groups().closed}>{(item) => <FeedbackRow item={item} onAdd={(text) => props.onAdd(text, "Comment")} />}</For>
              </div>
            </Show>
          </Show>
        </Show>
      </section>
    </Show>
  );
}

function FeedbackRow(props: { item: FeedbackItem; onAdd: (text: string) => void }) {
  const [expanded, setExpanded] = createSignal(false);
  const closed = () => props.item.resolved || props.item.outdated;
  const prompt = () => fixPrompt(props.item);
  const toggle = () => setExpanded(!expanded());
  return (
    <article class="ws-fb" role="listitem" data-closed={closed() ? "" : undefined} data-expanded={expanded() ? "" : undefined}>
      <div class="ws-fb-row">
        <button type="button" class="ws-fb-toggle" aria-expanded={expanded() ? "true" : "false"} onClick={toggle}>
          <Show when={closed()} fallback={<Avatar login={props.item.author} />}>
            <Icon name="check" size={14} class="ws-fb-check" label={props.item.resolved ? "Resolved" : "Outdated"} />
          </Show>
          <span class="ws-fb-main">
            <span class="ws-fb-line">
              <span class="ws-fb-author ws-truncate">{props.item.author}</span>
              <span class="ws-faint ws-nowrap">{timeAgo(props.item.createdAt)}</span>
              <Show when={props.item.outdated && !props.item.resolved}>
                <span class="ws-faint ws-nowrap">· Outdated</span>
              </Show>
            </span>
            <span class="ws-fb-summary ws-truncate">
              <Show when={props.item.severity}>
                <span class="ws-fb-severity">{props.item.severity}</span>
                <span class="ws-faint"> · </span>
              </Show>
              <span class="ws-fb-title">{props.item.title || "Comment"}</span>
            </span>
          </span>
        </button>
        <div class="ws-fb-actions">
          <IconButton icon="pr-add-to-chat" label="Add to chat" size="sm" iconSize={14} onClick={() => props.onAdd(prompt())} />
          <Show when={props.item.url}>
            <IconButton icon="arrow-up-right" label="Open on GitHub" size="sm" iconSize={12} onClick={() => openExternal(props.item.url)} />
          </Show>
        </div>
      </div>
      <Show when={expanded()}>
        <div class="ws-fb-body">
          <Show when={props.item.path}>
            <div class="ws-fb-path ws-mono ws-faint ws-truncate">{props.item.line ? `${props.item.path}:${props.item.line}` : props.item.path}</div>
          </Show>
          <Show when={props.item.diffHunk}>
            <pre class="ws-comment-hunk">{props.item.diffHunk.split("\n").slice(-6).join("\n")}</pre>
          </Show>
          <MarkdownBody text={cleanBody(props.item.body)} />
          <Show when={props.item.replies}>
            <div class="ws-faint ws-small">{plural(props.item.replies, "reply", "replies")} on GitHub</div>
          </Show>
          <div class="ws-fb-prompt">
            <div class="ws-fb-prompt-head">
              <Icon name="bot" size={12} />
              <span class="ws-grow">Prompt to fix</span>
              <IconButton icon="copy" label="Copy prompt" size="sm" iconSize={12} onClick={() => void copyText(prompt(), "Prompt copied")} />
            </div>
            <pre class="ws-fb-prompt-text">{prompt()}</pre>
          </div>
        </div>
      </Show>
    </article>
  );
}

/** The login's avatar over its initial, which stays when there is no image. */
export function Avatar(props: { login: string }) {
  const owner = () => props.login.replace(/\[bot\]$/, "");
  const src = createAvatar(() => (owner() ? { host: "github.com", login: props.login } : null));
  return (
    <span class="ws-avatar" aria-hidden="true">
      {(owner()[0] ?? "?").toUpperCase()}
      <Show when={src()}>{(url) => <img src={url()} alt="" />}</Show>
    </span>
  );
}

function CommentView(props: { comment: ChangeRequestComment }) {
  const review = () => {
    const s = props.comment.state.toUpperCase();
    return s === "APPROVED" ? "approved" : s === "CHANGES_REQUESTED" ? "requested changes" : s === "COMMENTED" && !props.comment.body.trim() ? "reviewed" : "";
  };
  return (
    <article class="ws-comment">
      <div class="ws-comment-head ws-small">
        <span class="ws-comment-author">{props.comment.author.login || "Someone"}</span>
        <Show when={review()}>
          <span class="ws-muted">{review()}</span>
        </Show>
        <span class="ws-faint">{timeAgo(props.comment.submittedAt || props.comment.createdAt)}</span>
        <div class="ws-grow" />
        <Show when={props.comment.url}>
          <IconButton icon="arrow-up-right" label="Open on GitHub" size="sm" iconSize={12} onClick={() => openExternal(props.comment.url)} />
        </Show>
      </div>
      <Show when={props.comment.diffHunk}>
        <pre class="ws-comment-hunk">{props.comment.diffHunk.split("\n").slice(-4).join("\n")}</pre>
      </Show>
      <Show when={props.comment.body.trim()}>
        <MarkdownBody text={props.comment.body} />
      </Show>
    </article>
  );
}

/** Provider markdown is written by anyone who can open a PR or comment: raw HTML shows as text and images become links. */
function MarkdownBody(props: { text: string; references?: ReferenceCatalog; chatId?: string }) {
  const html = () => {
    const safe = providerMarkdownHtml(props.text);
    return props.references ? decorateReferences(safe, props.references) : safe;
  };
  return (
    // eslint-disable-next-line solid/no-innerhtml -- providerMarkdownHtml output is DOMPurify-sanitized; decorateReferences only adds chip anchors
    <div class="ws-markdown" innerHTML={html()} onClick={(event) => props.references && props.chatId !== undefined && referenceClick(event, props.references, props.chatId)} />
  );
}
