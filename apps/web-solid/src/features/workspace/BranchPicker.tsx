// The branch switcher lives in the environment summary, as it does on desktop.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { Icon } from "@/ui/Icon";
import { IconButton } from "@/ui/primitives";
import { Loading } from "./parts";
import { Popover } from "@kobalte/core/popover";
import { createSignal, For, Show } from "solid-js";
import { diffStatFor, errorText, readErrorText, refreshBranch, type Target } from "./store";
import { copyText, plural, rovingKeys } from "./util";

export function BranchPicker(props: { target: Target; branch: string }) {
  const [open, setOpen] = createSignal(false);
  const [branches, setBranches] = createSignal<string[]>([]);
  const [loadedFor, setLoadedFor] = createSignal<string | null>(null);
  const [loading, setLoading] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [switching, setSwitching] = createSignal<string | null>(null);
  const dirty = () => diffStatFor(props.target.chatId)?.files ?? 0;
  const checkout = () => props.target.cwd;
  const worktree = () => !!props.target.space && !!checkout() && checkout() !== props.target.space.path;

  const load = () => {
    const repoPath = props.target.repoPath;
    if (!repoPath) return;
    const key = `${props.target.deviceId}:${repoPath}`;
    if (loadedFor() !== key) setBranches([]);
    setLoadedFor(key);
    setLoading(true);
    rpc
      .call<string[]>(M.LIST_BRANCHES, { repoPath, chatId: props.target.chatId, targetDeviceId: props.target.deviceId })
      .then(
        (list) => loadedFor() === key && setBranches(Array.isArray(list) ? list : []),
        (e) => loadedFor() === key && setError(readErrorText(e, "Couldn't list branches.")),
      )
      .finally(() => loadedFor() === key && setLoading(false));
  };

  const switchTo = (name: string) => {
    if (switching()) return;
    if (name === props.branch) return setOpen(false);
    const repoPath = props.target.cwd ?? props.target.repoPath;
    if (!repoPath) return;
    setError(null);
    setSwitching(name);
    rpc
      .call(M.SWITCH_REF, { repoPath, refName: name, targetDeviceId: props.target.deviceId })
      .then(
        () => {
          setOpen(false);
          if (props.target.cwd) refreshBranch(props.target.chatId, props.target.cwd, props.target.deviceId);
        },
        (e) => setError(errorText(e)),
      )
      .finally(() => setSwitching(null));
  };

  return (
    <Popover
      open={open()}
      onOpenChange={(next) => {
        setOpen(next);
        if (next) {
          setError(null);
          load();
        }
      }}
      placement="bottom-start"
      gutter={4}
    >
      <Popover.Trigger class="ws-summary-row ws-summary-action" aria-label={`Switch branch, current ${props.branch}`} title={props.branch}>
        <span class="ws-summary-icon"><Icon name="git-branch" size={16} /></span>
        <span class="ws-truncate ws-grow">{props.branch}</span>
        <Show when={dirty() > 0}>
          <span class="ws-muted">· {dirty()}</span>
        </Show>
        <Icon name="alt-arrow-down" size={12} class="ws-muted" />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content class="ws-popover ws-branch-menu" aria-label="Branches">
          <div class="ws-branch-head">
            <Icon name="git-branch" size={14} class="ws-muted" />
            <span class="ws-branch-current">{props.branch}</span>
            <IconButton icon="copy" label="Copy branch name" size="sm" iconSize={14} onClick={() => copyText(props.branch, "Branch name copied")} />
          </div>
          <Show when={checkout()}>
            {(path) => (
              <div class="ws-branch-head">
                <Icon name={worktree() ? "worktree" : "folder"} size={14} class="ws-muted" />
                <span class="ws-branch-path" title={path()}>
                  {worktree() ? "Worktree" : "Local checkout"} <span class="ws-muted">{path()}</span>
                </span>
                <IconButton icon="copy" label={worktree() ? "Copy worktree path" : "Copy checkout path"} size="sm" iconSize={14} onClick={() => copyText(path(), "Path copied")} />
              </div>
            )}
          </Show>
          <div class="ws-menu-sep" />
          <Show when={error()}>
            <div class="ws-menu-note ws-danger" role="alert">{error()}</div>
          </Show>
          <div class="ws-menu-label">Local branches</div>
          <div class="ws-branch-list" role="listbox" aria-label="Local branches" onKeyDown={(e) => rovingKeys(e, ".ws-branch-row")}>
            <For each={branches()}>
              {(name) => (
                <button
                  type="button"
                  class="ws-branch-row"
                  role="option"
                  aria-selected={(name === props.branch) ? "true" : "false"}
                  disabled={!!switching() && switching() !== name}
                  onClick={() => switchTo(name)}
                >
                  <Icon name="check" size={14} style={{ opacity: name === props.branch ? 1 : 0 }} />
                  <span class="ws-truncate">{name}</span>
                  <Show when={switching() === name}>
                    <span class="ws-muted ws-row-meta">Switching…</span>
                  </Show>
                </button>
              )}
            </For>
            <Show when={!branches().length}>
              <div class="ws-menu-note ws-muted">
                <Show when={loading()} fallback="No local branches">
                  <Loading label="Loading branches" rows={3} />
                </Show>
              </div>
            </Show>
          </div>
          <Show when={dirty() > 0}>
            <div class="ws-menu-sep" />
            <div class="ws-menu-note ws-muted">
              {plural(dirty(), "uncommitted change")}. Git refuses a switch that would overwrite them.
            </div>
          </Show>
        </Popover.Content>
      </Popover.Portal>
    </Popover>
  );
}
