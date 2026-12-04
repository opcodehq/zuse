// Browser task view: the composer first, then the account's queued and running cloud tasks.
import { navigate, view } from "@/core/view";
import { openCloudWorkspace } from "@/features/connection/cloud";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { ModelSelect } from "@/ui/ModelSelect";
import { IconButton, Menu } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { owner, ownerKey } from "../account";
import { archiveVisible } from "./Archives";
import { cloud, dismissLaunch, launch, loadContext, loadWorkspaces, openHistory, pauseWorkspace, workspaceLabel, type Launch, type LaunchDraft } from "./state";
import type { CloudContextProject, Workspace } from "./types";

const MODES: { value: LaunchDraft["runtimeMode"]; label: string; icon: string }[] = [
  { value: "approval-required", label: "Ask for approval", icon: "access-ask" },
  { value: "auto", label: "Approve for me", icon: "access-auto" },
  { value: "full-access", label: "Full access", icon: "access-full" },
];
const prepared = (project: CloudContextProject) => project.prepared !== false;
const projectName = (project: CloudContextProject) => project.displayName ?? project.name ?? project.projectId;
const visibleRows = () => cloud.workspaces.rows.filter(row => row.state !== "deleted" && !archiveVisible(row));
export const hasTasks = () => visibleRows().length > 0 || cloud.launches.length > 0;

export function WebTasks() {
  createEffect(() => [ownerKey(owner()), cloud.context.loaded, cloud.workspaces.loaded] as const, ([key, contextLoaded, workspacesLoaded]) => {
    if (!key) return;
    if (!contextLoaded) void loadContext();
    if (!workspacesLoaded) void loadWorkspaces();
  });
  return (
    <Show when={!owner()?.organizationId} fallback={<p class="wt-org">Cloud tasks start from your personal account. Switch accounts to start or open them.</p>}>
      <Composer />
      <TaskList />
    </Show>
  );
}

function Composer() {
  const [projectId, setProjectId] = createSignal("");
  const [modelKey, setModelKey] = createSignal("");
  const [mode, setMode] = createSignal<LaunchDraft["runtimeMode"]>(view.preferences.defaultPermissionMode);
  const [branch, setBranch] = createSignal("");
  const [text, setText] = createSignal("");
  const [error, setError] = createSignal<string | null>(null);
  const projects = () => cloud.context.projects;
  // Until the user picks, the first prepared repository and the first agent's default model are used.
  const project = createMemo(() => projects().find(p => p.projectId === projectId()) ?? projects().find(prepared) ?? projects()[0] ?? null);
  const selection = () => {
    const fallback = cloud.context.agents[0];
    const [agent, model] = modelKey() ? modelKey().split("\u0000") : [fallback?.id, fallback?.defaultModel || fallback?.models[0]?.id];
    const provider = cloud.context.agents.find(a => a.id === agent);
    return provider && model && provider.models.some(m => m.id === model) ? { agent: provider.id, model } : null;
  };
  const selectedKey = () => { const picked = selection(); return picked ? `${picked.agent}\u0000${picked.model}` : modelKey(); };
  const loading = () => !cloud.context.loaded || cloud.context.loading;
  const ready = () => !!project() && prepared(project()!) && !!selection();
  // One quiet line under the composer explains whatever stops a task from starting.
  const blocker = (): { text: string; action?: { label: string; section: "projects" | "usage" } } | null => {
    if (loading() || projects().length === 0) return null;
    const chosen = project();
    if (chosen && !prepared(chosen)) {
      const state = cloud.image.value?.state;
      if (cloud.image.building || state === "building") return { text: `Preparing the environment for ${projectName(chosen)}. You can start once it's ready.` };
      if (state === "failed" || state === "auth-broken") return { text: "The environment build failed.", action: { label: "View details", section: "projects" } };
      return { text: `${projectName(chosen)} needs a prepared environment.`, action: { label: "Prepare", section: "projects" } };
    }
    if (cloud.billing.subscribed === false) return { text: "Choose a cloud plan to run tasks.", action: { label: "Choose a plan", section: "usage" } };
    if (cloud.context.agents.length === 0) return { text: "No cloud agents are available for this account yet." };
    return null;
  };
  const submit = (event: Event) => {
    event.preventDefault();
    const chosen = project();
    const picked = selection();
    if (!chosen || !prepared(chosen) || !picked || !text().trim()) return;
    setError(null);
    void launch({ project: chosen, agent: picked.agent, model: picked.model, branch: branch().trim(), runtimeMode: mode(), text: text().trim() });
    setText("");
    setBranch("");
  };
  return (
    <div class="wt-compose-wrap">
      <form class="wt-composer" onSubmit={submit} aria-label="New task">
        <textarea
          class="wt-input"
          rows={3}
          aria-label="Task"
          placeholder="Describe a task for the agent"
          value={text()}
          onInput={e => { setText(e.currentTarget.value); setError(null); }}
          onKeyDown={e => {
            if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
              e.preventDefault();
              e.currentTarget.form?.requestSubmit();
            }
          }}
        />
        <div class="wt-bar">
          <div class="wt-pills">
            <Show
              when={!loading() && projects().length > 0}
              fallback={
                <button type="button" class="wt-pill" data-tone={loading() ? undefined : "action"} disabled={loading()} onClick={() => navigate({ kind: "webWorkspace", section: "projects" })}>
                  <Icon name={loading() ? "folder" : "plus"} size={13} />
                  <span>{loading() ? "Loading repositories…" : "Connect a repository"}</span>
                </button>
              }
            >
              <Menu
                placement="bottom-start"
                trigger={attrs => <button {...attrs} type="button" class="wt-pill" aria-label="Repository"><Icon name="folder" size={13} /><span>{project() ? projectName(project()!) : "Choose a repository"}</span><Icon name="alt-arrow-down" size={11} /></button>}
                items={[
                  ...projects().map(row => ({ label: projectName(row) + (prepared(row) ? "" : " · not prepared"), icon: "folder", onSelect: () => setProjectId(row.projectId) })),
                  { separator: true, label: "" },
                  { label: "Add repository…", icon: "plus", onSelect: () => navigate({ kind: "webWorkspace", section: "projects" }) },
                ]}
              />
            </Show>
            <Show when={cloud.context.agents.length > 0}>
              <ModelSelect label="Model" value={selectedKey()} onChange={setModelKey} options={cloud.context.agents.flatMap(agent => agent.models.map(model => ({ key: `${agent.id}\u0000${model.id}`, label: model.label ?? model.name ?? model.id, provider: agent.id, providerLabel: agent.name })))} />
            </Show>
            <Menu
              placement="bottom-start"
              trigger={attrs => <button {...attrs} type="button" class="wt-pill" aria-label="Permissions"><Icon name={MODES.find(item => item.value === mode())?.icon ?? "access-ask"} size={13} /><span>{MODES.find(item => item.value === mode())?.label}</span><Icon name="alt-arrow-down" size={11} /></button>}
              items={MODES.map(item => ({ label: item.label, icon: item.icon, onSelect: () => setMode(item.value) }))}
            />
            <label class="wt-pill wt-branch" title="Branch name. Leave empty for a new branch.">
              <Icon name="git-branch" size={13} />
              <input aria-label="Branch" value={branch()} placeholder={`from ${project()?.defaultBranch ?? "main"}`} onInput={e => setBranch(e.currentTarget.value)} />
            </label>
          </div>
          <button type="submit" class="wt-send" aria-label="Start task" title="Start task" disabled={!ready() || !text().trim()}>
            <Icon name="arrow-up" size={15} />
          </button>
        </div>
      </form>
      <Show when={error() ?? cloud.context.error}>
        {message => <p class="wt-hint" data-tone="error" role="alert"><span>{message()}</span><button type="button" onClick={() => void loadContext()}>Retry</button></p>}
      </Show>
      <Show when={!error() && !cloud.context.error ? blocker() : null}>
        {item => (
          <p class="wt-hint" role="status">
            <span>{item().text}</span>
            <Show when={item().action}>{action => <button type="button" onClick={() => navigate({ kind: "webWorkspace", section: action().section })}>{action().label}</button>}</Show>
          </p>
        )}
      </Show>
    </div>
  );
}

type Tone = "ok" | "busy" | "error" | "idle";
function status(row: Workspace): { tone: Tone; label: string } {
  switch (row.state) {
    case "ready":
    case "running":
      return { tone: "ok", label: "Running" };
    case "paused":
      return { tone: "idle", label: "Paused" };
    case "failed":
      return { tone: "error", label: "Failed" };
    case "blocked":
      return { tone: "error", label: "Blocked" };
    case "pausing":
      return { tone: "busy", label: "Pausing" };
    case "starting":
    case "provisioning":
    case "creating":
      return { tone: "busy", label: "Starting" };
    default:
      return { tone: "idle", label: row.state ? row.state[0]!.toUpperCase() + row.state.slice(1) : "Unknown" };
  }
}

function TaskList() {
  const rows = createMemo(visibleRows);
  const shown = () => hasTasks() || !!cloud.workspaces.error || (cloud.workspaces.loading && !cloud.workspaces.loaded);
  return (
    <Show when={shown()}>
      <section class="wt-list" aria-labelledby="wt-list-title">
        <header class="wt-list-head">
          <h2 id="wt-list-title">Tasks</h2>
          <IconButton icon="refresh" label="Refresh tasks" size="sm" busy={cloud.workspaces.loading} disabled={cloud.workspaces.loading} onClick={() => void loadWorkspaces()} />
        </header>
        <div class="wt-rows">
          <Show when={cloud.workspaces.error}>
            {message => (
              <div class="wt-row" data-tone="error" role="alert">
                <Icon name="danger-triangle" size={13} />
                <span class="wt-row-title">{message()}</span>
                <button type="button" class="wt-row-link" onClick={() => void loadWorkspaces()}>Retry</button>
              </div>
            )}
          </Show>
          <For each={cloud.launches}>{item => <Queued launch={item} />}</For>
          <Show when={cloud.workspaces.loading && !cloud.workspaces.loaded && rows().length === 0}>
            <div class="wt-row" data-tone="muted"><GlyphSpinner box={13} cell={1.5} decorative /><span class="wt-row-title">Loading tasks…</span></div>
          </Show>
          <For each={rows()}>{row => <Task row={row} />}</For>
        </div>
      </section>
    </Show>
  );
}

function Task(props: { row: Workspace }) {
  const state = () => status(props.row);
  const repository = () => {
    const match = cloud.context.projects.find(p => p.projectId === props.row.projectId);
    return match ? projectName(match) : null;
  };
  const openable = () => !["failed", "blocked", "deleting"].includes(props.row.state);
  const canPause = () => ["ready", "running", "starting"].includes(props.row.state);
  const pending = () => cloud.workspaces.pending[props.row.workspaceId];
  const rowError = () => (cloud.workspaces.rowError?.id === props.row.workspaceId ? cloud.workspaces.rowError.message : null);
  const openWorkspace = () => {
    const account = owner();
    if (account) openCloudWorkspace({ workspaceId: props.row.workspaceId, accountId: account.accountId, organizationId: account.organizationId });
  };
  const history = () => void openHistory(props.row.workspaceId, props.row.initialSessionId || null);
  return (
    <div class="wt-row" data-tone={state().tone}>
      <button type="button" class="wt-row-main" onClick={() => (openable() ? openWorkspace() : history())}>
        <span class="wt-dot" aria-hidden="true" />
        <span class="wt-row-title">{workspaceLabel(props.row)}</span>
        <span class="wt-row-meta">
          <Show when={repository()}>{name => <span class="wt-row-repo">{name()}</span>}</Show>
          <Show when={props.row.branch}><span class="wt-row-branch"><Icon name="git-branch" size={11} />{props.row.branch}</span></Show>
          <Show when={rowError()}>{message => <span class="wt-row-error">{message()}</span>}</Show>
        </span>
      </button>
      <span class="wt-row-status">{pending() === "pause" ? "Pausing" : state().label}</span>
      <Menu
        placement="bottom-end"
        trigger={attrs => <button {...attrs} type="button" class="wt-row-more" aria-label={`Actions for ${workspaceLabel(props.row)}`}><Icon name="more-horizontal" size={14} /></button>}
        items={[
          { label: "Open workspace", icon: "arrow-up-right", disabled: !openable(), onSelect: openWorkspace },
          { label: "View history", icon: "history", disabled: cloud.history.loading, onSelect: history },
          ...(canPause() ? [{ label: "Pause", icon: "stop", disabled: !!pending(), onSelect: () => void pauseWorkspace(props.row.workspaceId) }] : []),
        ]}
      />
    </div>
  );
}

/** A first message stays visible, with its status, until the cloud accepts it. */
function Queued(props: { launch: Launch }) {
  const busy = () => props.launch.state === "sending";
  const failed = () => props.launch.state === "failed" || props.launch.state === "uncertain";
  const firstLine = () => props.launch.text.split("\n")[0] ?? "";
  return (
    <div class="wt-row" data-tone={failed() ? "error" : busy() ? "busy" : "ok"} data-queued="true">
      <span class="wt-row-icon">
        <Show when={busy()} fallback={<Icon name={failed() ? "danger-triangle" : "check"} size={13} />}>
          <GlyphSpinner box={13} cell={1.5} decorative />
        </Show>
      </span>
      <span class="wt-row-main" data-static="true">
        <span class="wt-row-title">{firstLine()}</span>
        <span class="wt-row-meta" role="status">
          <span class="wt-row-repo">{props.launch.repository}</span>
          <span>{props.launch.message ?? "Preparing a cloud workspace…"}</span>
        </span>
      </span>
      <Show when={props.launch.workspaceId}>{id => <button type="button" class="wt-row-link" onClick={() => void openHistory(id())}>History</button>}</Show>
      <Show when={failed()}><button type="button" class="wt-row-link" data-strong="true" onClick={() => void launch(null, props.launch.key)}>Retry</button></Show>
      <Show when={!busy()}><IconButton icon="close" label="Dismiss" size="sm" onClick={() => dismissLaunch(props.launch.key)} /></Show>
    </div>
  );
}
