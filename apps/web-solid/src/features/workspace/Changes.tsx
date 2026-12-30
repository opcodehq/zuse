// Changes review: the checkout's diff for one scope (working tree, branch, latest turn), refreshed
// whenever the engine reports a new working-tree checksum. Mirrors crates/ui/src/changes.rs.
import { t } from "@/features/settings/i18n";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { Icon } from "@/ui/Icon";
import { Button, Dialog, IconButton, Menu, toast } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, createStore, lazy, Loading as Suspense, onCleanup, Show } from "solid-js";
import { fileFingerprint, parsePatch, type FileDiff } from "./diff";
import { DiffView } from "./DiffView";
import { openFileInPanel } from "./files/model";
import { Banner, Empty, Loading } from "./parts";
import { diffStatFor, errorText, openPanel, readErrorText, setWorkspace, workspace, type Target } from "./store";
import type { CheckoutDiff } from "./types";
import { copyText, plural } from "./util";

const GitPanel = lazy(() => import("./Git").then((m) => ({ default: m.GitPanel })));

type Scope = "workingTree" | "branch" | "turn" | "commit";
const SCOPES: { value: Exclude<Scope, "commit">; label: string; icon: string }[] = [
  { value: "workingTree", label: "Working tree", icon: "diff-plus-minus" },
  { value: "branch", label: "Branch changes", icon: "git-branch" },
  { value: "turn", label: "Latest turn", icon: "diff-turn" },
];

const SPLIT = "zuse.web.splitDiffs.v1";
const [split, setSplit] = createSignal((() => { try { return localStorage.getItem(SPLIT) === "1"; } catch { return false; } })());
function chooseSplit(next: boolean) {
  setSplit(next);
  try { localStorage.setItem(SPLIT, next ? "1" : "0"); } catch { /* Private windows may refuse storage. */ }
}

/** Files marked viewed, by what they contained, for as long as the page lives. */
const [viewed, setViewed] = createSignal<ReadonlySet<string>>(new Set());

interface ReviewScope {
  scope: Scope;
  commit: { sha: string; subject: string } | null;
}

/** The scope each chat's Changes surface shows; History opens a commit here. */
const [scopes, setScopes] = createStore<Record<string, ReviewScope>>({});

export function reviewCommit(chatId: string, sha: string, subject: string) {
  setScopes(draft => { draft[chatId] = { scope: "commit", commit: { sha, subject } }; });
  openPanel("changes");
}

export function defaultBaseRef(branches: string[], current: string | null) {
  const first = branches[0];
  if (!first) return null;
  if (current !== first) return first;
  for (const candidate of ["main", "master"]) if (branches.includes(candidate)) return candidate;
  return branches.find((b) => b !== current) ?? first;
}

export function Changes(props: { target: Target }) {
  // eslint-disable-next-line solid/reactivity -- RightPanel remounts this per chat
  const chatId = props.target.chatId;
  // Opens on everything the branch adds, so that committed work shows too. Without a base to compare with
  // it opens on uncommitted changes.
  const [comparable, setComparable] = createSignal(true);
  const scope = () => scopes[chatId]?.scope ?? (comparable() ? "branch" : "workingTree");
  const commit = () => (scope() === "commit" ? scopes[chatId]?.commit ?? null : null);
  const setScope = (next: Scope) => setScopes(draft => { draft[chatId] = { scope: next, commit: next === "commit" ? commit() : null }; });
  const [diff, setDiff] = createSignal<CheckoutDiff | null>(null);
  const [loading, setLoading] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [branches, setBranches] = createSignal<string[]>([]);
  const [picked, setPicked] = createSignal<string | null>(null);
  const [preselected, setBase] = createSignal<string | null>(null);
  const base = () => picked() ?? preselected();
  const [wrap, setWrap] = createSignal(false);
  const [confirmDiscard, setConfirmDiscard] = createSignal(false);
  const [discarding, setDiscarding] = createSignal(false);
  let request = 0;

  const files = createMemo(() => parsePatch(diff()?.patch ?? ""));
  // A review starts as a list of files; a commit from History opens with its files showing.
  const [flipped, setFlipped] = createSignal<ReadonlySet<string>>(new Set());
  const collapsed = (path: string) => (scope() !== "commit") !== flipped().has(path);
  const toggleFile = (path: string) => setFlipped((prev) => {
    const next = new Set(prev);
    if (!next.delete(path)) next.add(path);
    return next;
  });
  const allCollapsed = () => files().every((file) => collapsed(file.path));
  const foldAll = () => {
    const fold = !allCollapsed();
    setFlipped(new Set(files().map((file) => file.path).filter(() => (scope() !== "commit") !== fold)));
  };
  const prints = createMemo(() => new Map(files().map((file) => [file, `${chatId}\0${fileFingerprint(file)}`])));
  const isViewed = (file: FileDiff) => viewed().has(prints().get(file) ?? "");
  const viewedCount = () => files().filter(isViewed).length;
  const toggleViewed = (file: FileDiff) => {
    const print = prints().get(file);
    if (!print) return;
    const marking = !viewed().has(print);
    setViewed((prev) => {
      const next = new Set(prev);
      if (marking) next.add(print);
      else next.delete(print);
      return next;
    });
    if (marking && !collapsed(file.path)) toggleFile(file.path);
  };
  const connected = () => state.connection.kind === "connected";
  const checksum = () => diffStatFor(props.target.chatId)?.checksum ?? null;

  const refresh = () => {
    const cwd = props.target.cwd;
    if (!cwd) return;
    if (!connected()) {
      setError("Reconnect to read changes.");
      return;
    }
    if (scope() === "branch" && !base()) return;
    if (scope() === "commit" && !commit()) return;
    const id = ++request;
    setLoading(true);
    rpc
      .call<CheckoutDiff>(M.GET_CHECKOUT_DIFF, {
        cwd,
        mode: scope(),
        chatId: props.target.chatId,
        baseRef: scope() === "branch" ? base() : undefined,
        commitSha: commit()?.sha,
        targetDeviceId: props.target.deviceId,
      })
      .then(
        (value) => {
          if (id !== request) return;
          setDiff(value);
          setError(null);
        },
        (e) => id === request && !fallBack() && setError(errorText(e, "Couldn't read changes.")),
      )
      .finally(() => id === request && setLoading(false));
  };

  const fallBack = () => {
    if (scopes[chatId] || !connected() || !comparable()) return false;
    setComparable(false);
    return true;
  };

  const loadBranches = () => {
    const repoPath = props.target.repoPath;
    if (!repoPath) return;
    rpc.call<string[]>(M.LIST_BRANCHES, { repoPath, chatId: props.target.chatId, targetDeviceId: props.target.deviceId }).then(
      (list) => {
        const names = Array.isArray(list) ? list : [];
        setBranches(names);
        const compared = defaultBaseRef(names, props.target.branch);
        setBase(compared);
        setComparable(!!compared);
      },
      (e) => (fallBack() || setError(readErrorText(e, "Couldn't list branches."))),
    );
  };

  // A different scope is a different diff: never show the previous one under the new label.
  createEffect(() => [(scope)(), (() => commit()?.sha)(), (base)()] as const, () => { void ((setDiff(null), setError(null), setFlipped(new Set<string>()))); }, { defer: true });
  // Re-read when the scope, base or the checkout's checksum changes, and after reconnects.
  let timer: ReturnType<typeof setTimeout> | undefined;
  createEffect(() => [(scope)(), (() => commit()?.sha)(), (base)(), (checksum)(), (() => state.epoch)(), (connected)()] as const, () => {
    clearTimeout(timer);
    timer = setTimeout(refresh, diff() ? 250 : 0);
  });
  // The base follows the branch: checking out another one asks again.
  createEffect(() => [(scopes[chatId]?.scope ?? "branch") === "branch", props.target.branch] as const, ([compare]) => { if (compare) loadBranches(); });
  onCleanup(() => clearTimeout(timer));

  const label = () => {
    const count = files().length;
    if (scope() === "workingTree") return count === 1 ? "1 Uncommitted change" : `${count} Uncommitted changes`;
    if (scope() === "branch") return `${count} Changed ${count === 1 ? "file" : "files"}${base() ? ` vs ${base()}` : ""}`;
    if (scope() === "commit") return `${count} Changed ${count === 1 ? "file" : "files"} in ${commit()?.sha.slice(0, 7) ?? "commit"}`;
    return `${count} Changed ${count === 1 ? "file" : "files"} this turn`;
  };
  const clean = () => {
    const name = base() ?? "";
    if (scope() === "workingTree") return t("native-diff_all_committed", "Everything is committed");
    if (scope() === "commit") return "This commit changes no files";
    if (scope() === "turn") return t("native-diff_nothing_this_turn", "No changes this turn");
    return name === props.target.branch
      ? t("native-diff_nothing_new_on", "Nothing new on { $base }", { base: name })
      : t("native-diff_nothing_new", "Nothing new compared with { $base }", { base: name });
  };
  // Expected states the engine reports as errors read as quiet notes, like desktop.
  const quietNotice = () => {
    const message = scope() === "workingTree" ? null : error();
    if (!message) return null;
    if (message.includes("no turn recorded")) return "No turn recorded yet. Send a message first.";
    if (message.includes("unknown method")) return "This chat's device is running an older Zuse. Update it to view branch and turn diffs.";
    return null;
  };
  const scopeLabel = () => (scope() === "commit" ? `Commit ${commit()?.sha.slice(0, 7) ?? ""}` : SCOPES.find((s) => s.value === scope())?.label ?? "");

  const discard = () => {
    const current = diff();
    if (!current) return;
    setDiscarding(true);
    rpc
      .call(M.DISCARD_WORKING_TREE, { chatId: props.target.chatId, checkoutId: current.checkoutId, expectedChecksum: current.checksum, targetDeviceId: props.target.deviceId })
      .then(
        () => {
          toast("Changes discarded");
          setConfirmDiscard(false);
          refresh();
        },
        (e) => toast(errorText(e, "Couldn't discard changes."), "danger"),
      )
      .finally(() => setDiscarding(false));
  };

  const NothingNew = () => (
    <div class="ws-nothing-new">
      <span class="ws-nothing-mark"><Icon name={SCOPES.find((s) => s.value === scope())?.icon ?? "git-commit"} size={20} /></span>
      <div class="ws-nothing-title">{clean()}</div>
      <Show when={scope() === "branch"}><div>{t("native-diff_nothing_new_hint", "Edits and commits show up here.")}</div></Show>
      <Show when={(scope() === "workingTree" || scope() === "turn") && comparable()}>
        <Button size="sm" onClick={() => setScope("branch")}>{t("native-diff_show_branch", "Show branch changes")}</Button>
      </Show>
    </div>
  );

  return (
    <div class="ws-surface-col">
      <div class="ws-panel-header ws-diff-bar">
        <Menu
          trigger={(p) => (
            <button {...p} type="button" class="ws-diff-scope" aria-label={`Diff scope: ${scopeLabel()}`} title={commit()?.subject}>
              <Show when={!commit()} fallback={<><span class="ws-diff-sha">{commit()?.sha.slice(0, 7)}</span><span class="ws-truncate">{commit()?.subject}</span></>}>
                <Icon name={SCOPES.find((s) => s.value === scope())?.icon ?? "diff-plus-minus"} size={14} class="ws-muted" />
                <span class="ws-diff-scope-name">{scopeLabel()}</span>
                <Show when={files().length ? diff() : null}>
                  {(current) => (
                    <>
                      <span class="ws-diff-badge">{files().length}</span>
                      <span class="ws-diff-totals"><span class="ws-add">+{current().additions}</span><span class="ws-del">−{current().deletions}</span></span>
                    </>
                  )}
                </Show>
              </Show>
              <Icon name="alt-arrow-down" size={12} class="ws-muted" />
            </button>
          )}
          items={[
            ...SCOPES.map((s) => ({ label: s.label, icon: s.icon, note: s.value === scope() ? "✓" : undefined, onSelect: () => setScope(s.value) })),
            { label: "", separator: true },
            { label: "Refresh", icon: "refresh", disabled: loading(), onSelect: refresh },
            ...(scope() === "workingTree" && !props.target.archived
              ? [{ label: "Discard all changes…", icon: "restore", danger: true, disabled: !files().length || discarding(), onSelect: () => setConfirmDiscard(true) }]
              : []),
          ]}
        />
        <Show when={scope() === "branch"}>
          <Menu
            trigger={(p) => (
              <button {...p} type="button" class="ws-select ws-diff-base" aria-label={`Compare with ${base() ?? "branch"}`}>
                <span class="ws-faint" aria-hidden="true">→</span>
                <span class="ws-truncate">{base() ?? "Choose base"}</span>
                <Icon name="alt-arrow-down" size={12} class="ws-muted" />
              </button>
            )}
            items={
              branches().length
                ? branches().map((name) => ({ label: name, icon: name === base() ? "check" : undefined, onSelect: () => setPicked(name) }))
                : [{ label: "No branches", disabled: true }]
            }
          />
        </Show>
        <Show when={!commit() && files().length}>
          <span class="ws-diff-progress" data-done={files().length && viewedCount() === files().length ? "" : undefined}>
            <span aria-hidden="true"><span style={{ width: `${files().length ? (viewedCount() / files().length) * 100 : 0}%` }} /></span>
            <span>{viewedCount()}/{files().length} viewed</span>
          </span>
        </Show>
        <div class="ws-grow" />
        <div class="ws-control-group" role="toolbar" aria-label="Diff view">
          <Show when={!commit() && !props.target.archived}>
            <IconButton icon="git-branch" label="Source control and commit" size="sm" iconSize={14} active={workspace.gitControlsOpen} aria-pressed={workspace.gitControlsOpen ? "true" : "false"}
              onClick={() => setWorkspace((draft) => { draft.gitControlsOpen = !draft.gitControlsOpen; })} />
          </Show>
          <IconButton icon="diff-stacked" label="Stacked view" size="sm" iconSize={14} active={!split()} aria-pressed={split() ? "false" : "true"} onClick={() => chooseSplit(false)} />
          <IconButton icon="diff-split" label="Split view" size="sm" iconSize={14} active={split()} aria-pressed={split() ? "true" : "false"} onClick={() => chooseSplit(true)} />
          <span class="ws-control-rule" aria-hidden="true" />
          {/* Side by side, each half is too narrow to scroll on its own, so its lines always wrap. */}
          <IconButton icon="diff-wrap" label={split() ? "Split view always wraps long lines" : "Wrap long lines"} size="sm" iconSize={14} disabled={split()} active={wrap()} aria-pressed={wrap() ? "true" : "false"} onClick={() => setWrap(!wrap())} />
          <Show when={!commit()}>
            <IconButton icon="diff-copy" label="Copy all patches" size="sm" iconSize={14} disabled={!diff()?.patch} onClick={() => void copyText(diff()?.patch ?? "", "Patch copied")} />
          </Show>
          <IconButton icon={allCollapsed() ? "diff-expand-all" : "diff-collapse-all"} label={allCollapsed() ? "Expand all files" : "Collapse all files"} size="sm" iconSize={14} disabled={!files().length} onClick={foldAll} />
        </div>
      </div>
      <Show when={workspace.gitControlsOpen && !commit() && !props.target.archived}>
        <div class="ws-git-inline"><Suspense><GitPanel target={props.target} /></Suspense></div>
      </Show>
      <Show when={error() && !quietNotice()}>
        <Banner tone="danger" actions={<Button size="sm" variant="ghost" onClick={refresh}>Retry</Button>}>{error()}</Banner>
      </Show>
      <Show when={quietNotice()}>{(text) => <Empty icon="git-compare" title={text()} />}</Show>
      <Show when={diff()?.truncated}>
        <Banner tone="warning">Partial snapshot: the patch was larger than the engine sends at once.</Banner>
      </Show>
      <Show when={props.target.cwd} fallback={<Empty icon="git-compare" title="No checkout" detail="This conversation has no Git checkout." />}>
        <Show when={!quietNotice() && diff()} fallback={<Show when={!error()}><Loading label="Preparing diff…" /></Show>}>
          <Show when={files().length} fallback={<NothingNew />}>
            <DiffView
              files={files()}
              label={label()}
              wrap={wrap()}
              split={split()}
              collapsed={collapsed}
              onToggle={toggleFile}
              viewed={isViewed}
              onViewed={commit() ? undefined : toggleViewed}
              onOpenFile={(path) => openFileInPanel(path)}
            />
          </Show>
        </Show>
      </Show>
      <Dialog
        open={confirmDiscard()}
        onOpenChange={setConfirmDiscard}
        title="Discard all changes?"
        description={`This restores ${plural(files().length, "file")} to the last commit and deletes untracked files. It cannot be undone.`}
        footer={
          <>
            <Button variant="ghost" onClick={() => setConfirmDiscard(false)}>Cancel</Button>
            <Button variant="danger" disabled={discarding()} onClick={discard}>{discarding() ? "Discarding…" : "Discard"}</Button>
          </>
        }
      />
    </div>
  );
}
