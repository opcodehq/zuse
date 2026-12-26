import { refreshPrSummaries, summaryKey, summaryRequests, summaryTarget } from "./pr-summary-refresh";
// Workspace data for the selected chat: diff sizes, pull request, previews, live Git status.
// Engine-owned rows live here keyed by id; components read them and send requests.
import { linkedPrRows, sumPrCounts } from "./linked-prs";
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import type { Chat, Space } from "@/core/protocol";
import { RpcError, unsupported, type Subscription } from "@/core/rpc";
import { state } from "@/core/store";
import { errorText } from "@/core/util";
import { setView, view, type RightPanel } from "@/core/view";
import { createEffect, createMemo, createRoot, createStore, flush, reconcile, snapshot as snapshotStore, untrack } from "solid-js";
import type { ChangeRequestDetail, CheckoutChangeRequestStatus, CheckoutDiff, GitWorkspace, OwnedPullRequest, PreviewSnapshot, SourceControlFrame, } from "./types";

export interface Target {
  chatId: string;
  deviceId: string;
  /** Null when the device is ours, so requests stay local. */
  targetDeviceId: string | null;
  cwd: string | null;
  archived: boolean;
  space: Space | null;
  git: boolean;
  local: boolean;
  branch: string | null;
  repoPath: string | null;
}

interface SourceContext {
  repoRoot?: string;
  branch?: string;
}

/** Where the selected chat runs, for every workspace request. */
export function selectedTarget(): Target | null { return targetForChat(view.selectedChatId); }
export function targetForChat(id: string | null): Target | null {
  const chat: Chat | undefined = id ? state.chats[id] : undefined;
  if (!chat) return null;
  const space = chat.spaceId ? state.spaces[chat.spaceId] ?? null : null;
  const source = chat.sourceContext as SourceContext | undefined;
  const local = !state.localDeviceId || state.localDeviceId === chat.deviceId;
  const branch = (workspace.branches[chat.id] || source?.branch?.trim() || chat.branch?.trim()) ?? null;
  return {
    chatId: chat.id,
    deviceId: chat.deviceId,
    targetDeviceId: local ? null : chat.deviceId,
    cwd: chat.cwd ?? space?.path ?? null,
    archived: chat.archived,
    space,
    git: !!space?.gitDetected || !!chat.checkoutId,
    local,
    branch: branch || null,
    repoPath: source?.repoRoot ?? chat.cwd ?? space?.path ?? null,
  };
}

export function sameTarget(a: Target | null, b: Target | null) {
  if (a === b) return true;
  if (!a || !b) return false;
  return (Object.keys(a) as (keyof Target)[]).every((key) => a[key] === b[key]);
}

/** Memo-friendly accessor: only changes when a target field changes, not on every chat row update. */
export const targetMemoOptions = { equals: sameTarget };

/** Params naming the chat's host so remote devices route correctly. */
export function hostParams(target: Target, params: Record<string, unknown> = {}) {
  return { ...params, targetDeviceId: target.deviceId };
}

export interface DiffStat {
  checkoutId: string;
  deviceId: string;
  cwd: string;
  additions: number;
  deletions: number;
  files: number;
  checksum: string;
}

export interface GitState {
  snapshot: GitWorkspace | null;
  updatedAt: number | null;
  refreshing: boolean;
  error: string | null;
  fetchError: string | null;
  lastFetchAt: number | null;
}

/** What the right panel can show in a tab. */
export type Surface = Exclude<RightPanel, "launcher" | null>;

interface WorkspaceData {
  diffStats: Record<string, DiffStat>;
  changeRequests: Record<string, CheckoutChangeRequestStatus | null>;
  /** Pull requests linked to this account's chats, as this computer's engine last heard from the cloud. */
  ownedPullRequests: OwnedPullRequest[];
  linkedPrMetadata: Record<string, ChangeRequestDetail | null>;
  /** The pull request the panel shows for a chat, when one was picked elsewhere. */
  pullRequestFocus: Record<string, string | null>;
  git: Record<string, GitState>;
  previews: Record<string, PreviewSnapshot & { failed?: string | null }>;
  /** The checkout's current branch per chat; chat rows keep the branch they started on. */
  branches: Record<string, string>;
  /** Open right-panel surfaces, in strip order. */
  tabs: Surface[];
  lastPanel: Surface;
  sessionInfoOpen: boolean;
  bottomTerminalOpen: boolean;
  /** Source control shown over the diff, as desktop's Diff tab does. */
  gitControlsOpen: boolean;
  terminalHeight: number;
}

export const [workspace, setWorkspace] = createStore<WorkspaceData>({
  diffStats: {},
  changeRequests: {},
  ownedPullRequests: [],
  linkedPrMetadata: {},
  pullRequestFocus: {},
  git: {},
  previews: {},
  branches: {},
  tabs: [],
  lastPanel: "files",
  sessionInfoOpen: false,
  bottomTerminalOpen: false,
  gitControlsOpen: false,
  terminalHeight: 280,
});

/** A stream that resubscribes after it ends with an error while connected. */
export function liveSubscribe<T>(method: string, params: unknown, onItem: (value: T) => void, onError?: (error: RpcError) => void): Subscription {
  let sub: Subscription | undefined;
  let retry: ReturnType<typeof setTimeout> | undefined;
  let cancelled = false;
  const open = () => {
    sub = rpc.subscribe<T>(method, params, onItem, (error) => {
      if (cancelled || !error) return;
      onError?.(error);
      if (rpc.connected && !unsupported(error)) retry = setTimeout(open, 2000);
    });
  };
  open();
  return {
    cancel() {
      cancelled = true;
      clearTimeout(retry);
      sub?.cancel();
    },
  };
}

/** A read the engine doesn't list as retryable still fails as "may have completed"; a read changed nothing. */
export function readErrorText(error: unknown, fallback: string, reloads = false) {
  if (error instanceof RpcError && error.outcomeUnknown)
    return reloads ? "The connection closed before the reply arrived. This reloads when it returns." : "The connection closed before the reply arrived. Try again once it returns.";
  return errorText(error, fallback);
}

export { errorText };

/** The selected chat's diff size, matched like desktop: checkout id, then device and cwd, then cwd. */
export function diffStatFor(chatId: string): DiffStat | null {
  const chat = state.chats[chatId];
  if (!chat) return null;
  const stats = workspace.diffStats;
  if (chat.checkoutId && stats[chat.checkoutId]) return stats[chat.checkoutId]!;
  if (!chat.cwd) return null;
  const all = Object.values(stats);
  return all.find((s) => s.deviceId === chat.deviceId && s.cwd === chat.cwd) ?? all.find((s) => s.cwd === chat.cwd) ?? null;
}

function applyDiffFrame(value: unknown) {
  const rows = (Array.isArray(value) ? value : value && typeof value === "object" ? [value] : []) as CheckoutDiff[];
  (() => {
    for (const diff of rows) {
      if (!diff?.checkoutId) continue;
      setWorkspace(draft => {
        {
          const next = {
            checkoutId: diff.checkoutId,
            deviceId: diff.deviceId,
            cwd: diff.cwd,
            additions: diff.additions,
            deletions: diff.deletions,
            files: diff.files?.length ?? 0,
            checksum: diff.checksum,
          }; if (draft["diffStats"]![diff.checkoutId] == null) draft["diffStats"]![diff.checkoutId] = next; else reconcile(next)(draft["diffStats"]![diff.checkoutId]);
        }
      });
    }
  })();
}

/** Pull requests `chatId` owns, newest claim first. */
export function ownedPullRequests(chatId: string): OwnedPullRequest[] {
  return workspace.ownedPullRequests.filter((pr) => pr.chatKey === `chat:${chatId}`);
}

/** All PRs linked to a local chat or cloud workspace, plus branch discovery, deduplicated by URL. */
export function linkedPullRequests(chatId: string, deviceId?: string) {
  const workspaceId = deviceId?.startsWith("cloud:") ? deviceId.slice(6) : null;
  const targetDeviceId = summaryTarget(deviceId ?? state.chats[chatId]?.deviceId, state.localDeviceId);
  return linkedPrRows(workspace.ownedPullRequests, workspace.changeRequests[chatId]?.changeRequest, chatId, workspaceId).map(row => ({ ...row, targetDeviceId }));
}

export function linkedPrCounts(rows: readonly { url: string; targetDeviceId?: string | null }[]) {
  return sumPrCounts(rows, workspace.linkedPrMetadata);
}

export function linkedPrMetadataFor(url: string, deviceId: string) {
  return workspace.linkedPrMetadata[summaryKey(url, summaryTarget(deviceId, state.localDeviceId))];
}

/** Where a link change for `target` goes: the engine hosting the chat, or for a cloud chat this computer's engine naming the chat's cloud computer. */
export function linkRoute(target: { deviceId: string }): Record<string, unknown> {
  return target.deviceId.startsWith("cloud:") ? { workspaceId: target.deviceId.slice(6) } : { targetDeviceId: target.deviceId };
}

/** Show one pull request in a chat's pull request panel. */
export function openPullRequest(chatId: string, url: string) {
  setWorkspace(draft => { draft["pullRequestFocus"]![chatId] = url; });
  openPanel("pullRequest");
}

/** Open a surface in the right panel, adding its tab when needed. */
export function openPanel(surface: Surface) {
  // Source control lives in the Diff tab.
  const panel = surface === "git" ? "changes" : surface;
  if (surface === "git") setWorkspace(draft => { draft.gitControlsOpen = true; });
  // A link can select another thread and open its surface in the same event.
  flush();
  if (panel === "terminal") {
    setWorkspace(draft => { draft.bottomTerminalOpen = true; });
    return;
  }
  (() => {
    if (!workspace.tabs.includes(panel)) setWorkspace(draft => { draft["tabs"] = ((tabs) => [...tabs, panel])(draft["tabs"]); });
    setWorkspace(draft => { draft["lastPanel"] = panel; });
    setView(draft => { draft["rightPanel"] = panel; });
  })();
}

export function closePanelTab(panel: Surface) {
  const index = workspace.tabs.indexOf(panel);
  const tabs = workspace.tabs.filter((tab) => tab !== panel);
  (() => {
    setWorkspace(draft => { draft["tabs"] = tabs; });
    if (view.rightPanel === panel) {
      // The right neighbour takes over, else the left, like desktop.
      const next = tabs[Math.min(index, tabs.length - 1)] ?? null;
      setView(draft => { draft["rightPanel"] = next; });
      if (next) setWorkspace(draft => { draft["lastPanel"] = next; });
    }
  })();
}

export function toggleRightPanel() {
  if (view.rightPanel) setView(draft => { draft["rightPanel"] = null; });
  else if (workspace.tabs.length) openPanel(workspace.tabs.includes(workspace.lastPanel) ? workspace.lastPanel : workspace.tabs[0]!);
  else setView(draft => { draft["rightPanel"] = "launcher"; });
}

// Diff sizes from every device we can see, patches stripped. Desktop keeps the same watch.
onConnected(() => liveSubscribe(M.WATCH_CHECKOUT_DIFFS, { summaryOnly: true }, applyDiffFrame));

const sameItems = (a: readonly unknown[], b: readonly unknown[]) => a.length === b.length && a.every((v, i) => v === b[i]);

/** Run `start` whenever the key's values change; its subscription ends when they change again. */
export function keyedWatch<K extends readonly unknown[]>(key: () => K, start: (key: K) => Subscription | void) {
  const memo = createMemo(key, { equals: sameItems });
  createEffect(memo, (value) => {
    const cleanups: (() => void)[] = [];
    const sub = start(value);
    if (sub) cleanups.push(() => sub.cancel());

    return () => cleanups.forEach(cleanup => cleanup());
  });
}

const connected = () => state.connection.kind === "connected";

createRoot(() => {
  const layouts = new Map<string, {
    panel: RightPanel;
    tabs: typeof workspace.tabs;
    lastPanel: typeof workspace.lastPanel;
    sessionInfoOpen: boolean;
    bottomTerminalOpen: boolean;
  }>();
  let layoutKey: string | undefined;
  createEffect(() => {
    const id = view.selectedChatId;
    const chat = id ? state.chats[id] : undefined;
    if (id && !chat) return null;
    const user = state.account?.user as { id?: string } | undefined;
    return JSON.stringify([user?.id, state.account?.orgId, chat?.deviceId, chat?.threadId ?? id]);
  }, key => {
    if (key === null || key === layoutKey) return;
    if (layoutKey !== undefined) layouts.set(layoutKey, {
      panel: untrack(() => view.rightPanel),
      tabs: untrack(() => [...workspace.tabs]),
      lastPanel: untrack(() => workspace.lastPanel),
      sessionInfoOpen: untrack(() => workspace.sessionInfoOpen),
      bottomTerminalOpen: untrack(() => workspace.bottomTerminalOpen),
    });
    const saved = layouts.get(key);
    // Preserve the restored panel on first load; other threads start closed.
    if (layoutKey !== undefined) {
      setView(draft => { draft.rightPanel = saved?.panel ?? null; });
      setWorkspace(draft => {
        draft.tabs = saved?.tabs ?? [];
        draft.lastPanel = saved?.lastPanel ?? "files";
        draft.sessionInfoOpen = saved?.sessionInfoOpen ?? false;
        draft.bottomTerminalOpen = saved?.bottomTerminalOpen ?? false;
        draft.gitControlsOpen = false;
      });
    }
    layoutKey = key;
  });

  // Shell links (sidebar, palette) may set view.rightPanel directly; keep the strip in step.
  createEffect(() => view.rightPanel, (panel) => {
    if (!panel || panel === "launcher") return;
    if (panel === "terminal") {
      setWorkspace(draft => { draft.bottomTerminalOpen = true; });
      setView(draft => { draft.rightPanel = untrack(() => workspace.lastPanel === "terminal" ? null : workspace.lastPanel); });
      return;
    }
    if (panel === "git") return openPanel(panel);
    if (!untrack(() => workspace.tabs.includes(panel))) setWorkspace(draft => { draft["tabs"] = ((tabs) => [...tabs, panel])(draft["tabs"]); });
    setWorkspace(draft => { draft["lastPanel"] = panel; });
  });

  // A remote chat's host streams its own diff sizes.
  keyedWatch(
    () => [selectedTarget()?.targetDeviceId ?? null, state.epoch, connected()] as const,
    ([device, , live]) => (device && live ? liveSubscribe(M.WATCH_CHECKOUT_DIFFS, { summaryOnly: true, targetDeviceId: device }, applyDiffFrame) : undefined),
  );

  // The branch's pull request, resolved on the checkout's host.
  keyedWatch(
    () => {
      const t = selectedTarget();
      return [t?.chatId, t?.git && !t.archived ? t.cwd : null, t?.branch, t?.deviceId, state.epoch, connected()] as const;
    },
    ([chatId, cwd, branch, deviceId, , live]) =>
      chatId && cwd && live
        ? liveSubscribe<CheckoutChangeRequestStatus>(
            M.WATCH_CHECKOUT_CHANGE_REQUEST,
            { cwd, branch: branch ?? undefined, targetDeviceId: deviceId },
            (status) => setWorkspace(draft => { { const next = status; if (draft["changeRequests"]![chatId] == null) draft["changeRequests"]![chatId] = next; else reconcile(next)(draft["changeRequests"]![chatId]); } }),
          )
        : undefined,
  );

  // Pull requests linked to the account's chats (every computer's and the cloud's), as they change.
  keyedWatch(
    () => [state.epoch, connected()] as const,
    ([, live]) =>
      live
        ? liveSubscribe<OwnedPullRequest[]>(M.WATCH_PULL_REQUEST_LINKS, {}, (owned) => setWorkspace(draft => { draft["ownedPullRequests"] = owned; }))
        : undefined,
  );

  // Bounded one-shot summaries leave all standing watch slots available to foreground views.
  let metadataEpoch = state.epoch;
  keyedWatch(() => {
    const requests = summaryRequests(workspace.ownedPullRequests,
      Object.values(workspace.changeRequests).filter(status => status !== null), state.chats, state.localDeviceId);
    return [JSON.stringify(requests), state.epoch, connected()] as const;
  }, ([encoded, epoch, live]) => {
    if (metadataEpoch !== epoch || !live) {
      setWorkspace(draft => { draft.linkedPrMetadata = {}; });
      metadataEpoch = epoch;
    }
    if (!live) return;
    return refreshPrSummaries(JSON.parse(encoded) as ReturnType<typeof summaryRequests>,
      request => rpc.call<ChangeRequestDetail>(M.GET_CHANGE_REQUEST, {
        url: request.url, summary: true, refresh: true, targetDeviceId: request.targetDeviceId,
      }),
      (request, detail) => setWorkspace(draft => { draft.linkedPrMetadata[request.key] = detail; }));
  });

  // A branch's pull request nobody owns becomes this chat's, so its review
  // comments and check results reach it. Never takes one from another chat.
  const claimed = new Set<string>();
  createEffect(
    () => {
      const t = selectedTarget();
      const pr = t ? workspace.changeRequests[t.chatId]?.changeRequest : null;
      const owned = workspace.ownedPullRequests;
      // Cloud chats are linked by the cloud when their branch's pull request opens.
      return t && !t.archived && !t.deviceId.startsWith("cloud:") && pr?.url && pr.state === "open" ? { chatId: t.chatId, deviceId: t.deviceId, url: pr.url, owned } : null;
    },
    (next) => {
      if (!next || next.owned.some((o) => o.url === next.url)) return;
      const key = `${next.chatId}\n${next.url}`;
      if (claimed.has(key)) return;
      claimed.add(key);
      rpc.call(M.CLAIM_PULL_REQUEST, { chatId: next.chatId, url: next.url, source: "branch", targetDeviceId: next.deviceId }).catch(() => {});
    },
  );

  // The top bar's branch follows checkouts and switches made elsewhere: re-read when the diff changes.
  let branchTimer: ReturnType<typeof setTimeout> | undefined;
  keyedWatch(
    () => {
      const t = selectedTarget();
      const usable = t?.git && !t.archived && t.cwd;
      return [usable ? t.chatId : null, t?.cwd, t?.deviceId, usable ? diffStatFor(t.chatId)?.checksum ?? null : null, state.epoch, connected()] as const;
    },
    ([chatId, cwd, deviceId, , , live]) => {
      clearTimeout(branchTimer);
      if (!chatId || !cwd || !deviceId || !live) return;
      branchTimer = setTimeout(() => refreshBranch(chatId, cwd, deviceId), 300);
    },
  );

  // Live Git status only while source control shows: the watch also fetches remotes periodically.
  keyedWatch(
    () => {
      const t = selectedTarget();
      const visible = view.rightPanel === "changes" && workspace.gitControlsOpen && (view.route.kind === "chat" || view.route.kind === "interns");
      return [visible && t?.cwd && !t.archived ? t.chatId : null, t?.cwd, t?.deviceId, state.epoch, connected()] as const;
    },
    ([chatId, cwd, deviceId, , live]) =>
      chatId && cwd && live
        ? liveSubscribe<SourceControlFrame>(
            M.WATCH_GIT_WORKSPACE,
            { chatId, cwd, targetDeviceId: deviceId },
            (frame) => applyGitFrame(chatId, frame),
            (error) => setWorkspace(draft => { draft["git"]![chatId] = ((prev) => ({ ...emptyGit(), ...prev, error: error.message }))(draft["git"]![chatId]); }),
          )
        : undefined,
  );

  // Previews only while the Browser panel shows.
  keyedWatch(
    () => [view.rightPanel === "browser" ? view.selectedChatId : null, state.epoch, connected()] as const,
    ([chatId, , live]) =>
      chatId && live
        ? liveSubscribe<PreviewSnapshot>(
            M.WATCH_PREVIEWS,
            { chatId },
            (snapshot) => setWorkspace(draft => { { const next = { ...snapshot, failed: null }; if (draft["previews"]![chatId] == null) draft["previews"]![chatId] = next; else reconcile(next)(draft["previews"]![chatId]); } }),
            (error) => setWorkspace(draft => { draft["previews"]![chatId] = ((prev) => ({ ...(prev ?? { services: [], proxyPort: 7331 }), failed: error.message }))(draft["previews"]![chatId]); }),
          )
        : undefined,
  );
});

export function refreshBranch(chatId: string, cwd: string, deviceId: string) {
  rpc.call<GitWorkspace>(M.GET_GIT_WORKSPACE, { chatId, cwd, targetDeviceId: deviceId }).then(
    (value) => value?.chatId === chatId && value.branch && setWorkspace(draft => { draft["branches"]![chatId] = value.branch; }),
    () => {},
  );
}

export function emptyGit(): GitState {
  return { snapshot: null, updatedAt: null, refreshing: false, error: null, fetchError: null, lastFetchAt: null };
}

/** Pending Git mutations hold the snapshot they started from; frames wait until the reply lands. */
export const gitPending = new Set<string>();

export function applyGitFrame(chatId: string, frame: SourceControlFrame) {
  if (gitPending.has(chatId)) return;
  const prev = workspace.git[chatId];
  // A refreshing frame still seeds an empty panel on reopen.
  const usable = !frame.refreshing || !prev?.snapshot;
  const snapshot = usable && frame.snapshot && frame.snapshot.chatId === chatId ? frame.snapshot : prev?.snapshot ?? null;
  if (snapshot?.branch) setWorkspace(draft => { draft["branches"]![chatId] = snapshot.branch; });
  setWorkspace(draft => {
    {
      const next = {
        snapshot: snapshot ? structuredClone(snapshotStore(snapshot)) : null,
        updatedAt: usable && frame.snapshot ? frame.updatedAt ?? null : prev?.updatedAt ?? null,
        refreshing: frame.refreshing,
        error: frame.error ?? null,
        fetchError: frame.fetchError ?? null,
        lastFetchAt: frame.lastFetchAt ?? null,
      }; if (draft["git"]![chatId] == null) draft["git"]![chatId] = next; else reconcile(next)(draft["git"]![chatId]);
    }
  });
}

/** Install a snapshot returned by a Git request. */
export function setGitSnapshot(chatId: string, snapshot: GitWorkspace) {
  setWorkspace(draft => { draft["git"]![chatId] = ((prev) => ({ ...emptyGit(), ...prev, snapshot: null }))(draft["git"]![chatId]); });
  setWorkspace(draft => { { const next = snapshot; if (draft["git"]![chatId]!["snapshot"] == null) draft["git"]![chatId]!["snapshot"] = next; else reconcile(next)(draft["git"]![chatId]!["snapshot"]); } });
  if (snapshot.branch) setWorkspace(draft => { draft["branches"]![chatId] = snapshot.branch; });
}

export function toggleTerminal() {
  setWorkspace(draft => { draft.bottomTerminalOpen = !draft.bottomTerminalOpen; });
}
