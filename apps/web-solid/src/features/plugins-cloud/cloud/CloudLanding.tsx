// The hosted browser's new-task screen: the desktop landing and composer card, sending to a cloud workspace.
// Repositories, the environment and the plan live in Settings → Cloud workspaces; the tray only says what's missing.
import { navigate, view } from "@/core/view";
import { ACCESS } from "@/features/composer/Controls";
import { SendKey } from "@/features/composer/Controls";
import { BrandMark, Glyph } from "@/features/composer/assets";
import { focusComposer } from "@/features/composer/drafts";
import { SearchPicker } from "@/features/composer/Targets";
import { TrayPill } from "@/features/composer/Tray";
import "@/features/composer/composer.css";
import "./cloud-landing.css";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { openCloud } from "../index";
import { STARTERS, type Starter } from "./starters";
import { owner, ownerKey } from "../account";
import { cloud, dismissLaunch, launch, loadContext, loadWorkspaces, openHistory, type Launch, type LaunchDraft } from "./state";
import type { CloudContextProject } from "./types";

type Mode = LaunchDraft["runtimeMode"];
const MODES: { value: Mode; access: keyof typeof ACCESS }[] = [
  { value: "approval-required", access: "workspace-write" },
  { value: "auto", access: "auto" },
  { value: "full-access", access: "danger-full-access" },
];
const prepared = (project: CloudContextProject) => project.prepared !== false;
// Launches already opened, kept across visits to this page so returning here never reopens one.
const opened = new Set<string>();
const projectName = (project: CloudContextProject) => project.displayName ?? project.name ?? project.projectId;

export function CloudLanding() {
  createEffect(() => [ownerKey(owner()), cloud.context.loaded, cloud.workspaces.loaded] as const, ([key, context, workspaces]) => {
    if (!key) return;
    if (!context) void loadContext();
    if (!workspaces) void loadWorkspaces();
  });
  // Which repositories are prepared comes from the context; reload it when repositories change or a build
  // finishes, so the composer unlocks without a page reload. The draft and picks are local and survive.
  // Only settled snapshots are compared, so the first load never triggers a second request.
  const setup = () => (cloud.repos.listing || !cloud.image.value ? null : `${cloud.repos.projects.map(p => p.projectId).join()}|${cloud.image.value.state}`);
  let settled: string | null = null;
  createEffect(setup, next => {
    if (next === null) return;
    const changed = settled !== null && next !== settled;
    settled = next;
    if (changed && cloud.context.loaded && !cloud.context.loading) void loadContext();
  });
  const [projectId, setProjectId] = createSignal("");
  const [modelKey, setModelKey] = createSignal("");
  const [mode, setMode] = createSignal<Mode>(view.preferences.defaultPermissionMode);
  const [text, setText] = createSignal("");
  let input: HTMLTextAreaElement | undefined;

  const projects = () => cloud.context.projects;
  const loading = () => !cloud.context.loaded || cloud.context.loading;
  const project = createMemo(() => projects().find(p => p.projectId === projectId()) ?? projects().find(prepared) ?? projects()[0] ?? null);
  const models = createMemo(() => cloud.context.agents.flatMap(agent => agent.models.map(model => ({ key: `${agent.id}\u0000${model.id}`, agent: agent.id, agentName: agent.name, model: model.id, label: model.label ?? model.name ?? model.id }))));
  const model = createMemo(() => {
    const fallback = cloud.context.agents[0];
    const key = modelKey() || (fallback ? `${fallback.id}\u0000${fallback.defaultModel || fallback.models[0]?.id || ""}` : "");
    return models().find(row => row.key === key) ?? models()[0] ?? null;
  });
  const access = () => ACCESS[MODES.find(item => item.value === mode())!.access];
  const imageState = () => cloud.image.value?.state;
  const building = () => cloud.image.building || imageState() === "building";

  // One reason a task can't start, shown above the card the way desktop shows missing agents.
  const blocker = (): { title: string; subtitle: string; tone?: "warning"; busy?: boolean; action?: { label: string; run: () => void } } | null => {
    if (loading()) return null;
    if (owner()?.organizationId) return { title: "Cloud tasks start from your personal account", subtitle: "Switch to your personal account to start one.", tone: "warning" };
    if (cloud.context.error) return { title: "Cloud repositories are unavailable", subtitle: cloud.context.error, tone: "warning", action: { label: "Retry", run: () => void loadContext() } };
    if (cloud.billing.subscribed === false) return { title: "Choose a cloud plan", subtitle: "Tasks run on cloud computers billed to your plan.", action: { label: "Plans", run: () => openCloud("setup") } };
    if (!projects().length) return { title: "Add a repository", subtitle: "Connect GitHub and choose the repositories agents work in.", action: { label: "Set up", run: () => openCloud("setup") } };
    const chosen = project();
    if (chosen && !prepared(chosen)) {
      if (building()) return { title: "Preparing the environment", subtitle: `Installing ${projectName(chosen)} and its agents. You can start once it's ready.`, busy: true };
      if (imageState() === "failed" || imageState() === "auth-broken") return { title: "Environment build failed", subtitle: "Check the build logs, then try again.", tone: "warning", action: { label: "Details", run: () => openCloud("setup") } };
      return { title: "Prepare the environment", subtitle: `${projectName(chosen)} needs an environment before tasks can run.`, action: { label: "Set up", run: () => openCloud("setup") } };
    }
    if (!models().length) return { title: "No cloud agents available", subtitle: "Connect an agent in Settings → Cloud workspaces.", tone: "warning", action: { label: "Settings", run: () => openCloud("setup") } };
    return null;
  };
  const blocked = () => loading() || !!blocker() || !project() || !model();

  const resize = () => {
    if (!input) return;
    input.style.height = "auto";
    input.style.height = `${Math.min(input.scrollHeight, 226)}px`;
  };
  const send = () => {
    const chosen = project();
    const picked = model();
    if (blocked() || !chosen || !picked || !text().trim()) return;
    void launch({ project: chosen, agent: picked.agent, model: picked.model, branch: "", runtimeMode: mode(), text: text().trim() });
    setText("");
    queueMicrotask(resize);
  };

  // A task the cloud accepted from here opens right away, once; it is listed in the sidebar from then on.
  createEffect(() => cloud.launches.find(item => item.state === "accepted" && item.workspaceId && !opened.has(item.key)) ?? null, accepted => {
    if (!accepted?.workspaceId) return;
    opened.add(accepted.key);
    navigate({ kind: "cloudTask", workspaceId: accepted.workspaceId });
  });
  const pending = () => cloud.launches.filter(item => item.state !== "accepted");
  // Until the account has run a task, starters sit under the composer and fill it in.
  const showStarters = () => !loading() && !!project() && !text().trim() && cloud.workspaces.loaded && cloud.workspaces.rows.length === 0 && cloud.launches.length === 0;
  const useStarter = (starter: Starter) => {
    setText(starter.prompt);
    queueMicrotask(() => { resize(); input?.focus(); input?.setSelectionRange(0, 0); input?.scrollTo({ top: 0 }); });
  };
  return (
    <div class="cmp-root" data-landing="true">
      <div class="cmp-landing">
        <h1 class="cmp-heading">{project() ? `What should we build in ${projectName(project()!)}?` : "What should we build today?"}</h1>
      </div>
      <div class="cmp-column">
        <div class="cmp-context">
          <div class="cmp-tray-rows">
            <For each={pending()}>{item => <LaunchPill launch={item} />}</For>
            <Show when={blocker()}>
              {item => (
                <TrayPill tone={item().tone} icon="cloud" iconElement={item().busy ? <GlyphSpinner box={14} cell={1.5} decorative /> : undefined} title={item().title} subtitle={item().subtitle} role={item().tone ? "alert" : "status"}>
                  <Show when={item().action}>{action => <button type="button" class="cmp-text-action" onClick={() => action().run()}>{action().label}</button>}</Show>
                </TrayPill>
              )}
            </Show>
          </div>
          <div class="cmp-context-row">
            <SearchPicker
              label={loading() ? "Loading…" : project() ? projectName(project()!) : "Add repository"}
              ariaLabel="Repository"
              icon="dither-folder"
              disabled={loading()}
              options={projects().map(row => ({ id: row.projectId, label: projectName(row), icon: "dither-folder", meta: prepared(row) ? undefined : "Not prepared", selected: row.projectId === project()?.projectId, onSelect: () => setProjectId(row.projectId) }))}
              search={projects().length > 6 ? "Search repositories…" : undefined}
              empty="No repositories yet"
              noMatch="No matching repositories"
              footer={{ label: "Manage repositories…", icon: "plus", onSelect: () => openCloud("setup") }}
            />
            <span class="cmp-tray-chip cloud-target" title="Tasks run on a private cloud computer">
              <Glyph name="dither-cloud" size={14} />
              <span class="cmp-truncate">Cloud</span>
            </span>
            <div class="cmp-spacer" />
          </div>
        </div>
        <div class="cmp-surface">
          <div class="cmp-card" onMouseDown={event => { if (event.target === event.currentTarget) { event.preventDefault(); input?.focus(); } }}>
            <div class="cmp-editor">
              <textarea
                ref={element => { input = element; }}
                class="cmp-input"
                rows={1}
                value={text()}
                placeholder="Do anything…"
                aria-label="Task"
                spellcheck
                onInput={event => { setText(event.currentTarget.value); resize(); }}
                onKeyDown={event => {
                  if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
                    event.preventDefault();
                    send();
                  }
                }}
              />
            </div>
            <div class="cmp-toolbar">
              <div class="cmp-toolbar-lead">
                <DropdownMenu placement="top-start" gutter={8} modal={false}>
                  <DropdownMenu.Trigger class="cmp-key" data-tone={mode() === "full-access" ? "warning" : mode() === "auto" ? "accent" : undefined} aria-label={`Permission mode: ${access().label}`} title={access().label}>
                    <Glyph name={access().icon} size={15} />
                  </DropdownMenu.Trigger>
                  <DropdownMenu.Portal>
                    <DropdownMenu.Content class="cmp-popover cmp-menu" style={{ width: "260px" }} onCloseAutoFocus={event => { event.preventDefault(); focusComposer(); }}>
                      <DropdownMenu.Group>
                        <DropdownMenu.GroupLabel class="cmp-menu-heading">Agent access</DropdownMenu.GroupLabel>
                        <DropdownMenu.RadioGroup value={mode()} onChange={value => setMode(value as Mode)}>
                          <For each={MODES}>
                            {item => (
                              <DropdownMenu.RadioItem value={item.value} class="cmp-menu-row" data-tall="true" closeOnSelect>
                                <Glyph name={ACCESS[item.access].icon} size={16} style={{ color: mode() === item.value ? "var(--text)" : "var(--text-muted)" }} />
                                <span class="cmp-menu-text">
                                  <span class="cmp-menu-title">{ACCESS[item.access].label}</span>
                                  <span class="cmp-menu-desc">{ACCESS[item.access].description}</span>
                                </span>
                                <span class="cmp-menu-check"><DropdownMenu.ItemIndicator><Icon name="check" size={14} /></DropdownMenu.ItemIndicator></span>
                              </DropdownMenu.RadioItem>
                            )}
                          </For>
                        </DropdownMenu.RadioGroup>
                      </DropdownMenu.Group>
                    </DropdownMenu.Content>
                  </DropdownMenu.Portal>
                </DropdownMenu>
              </div>
              <div class="cmp-toolbar-trail">
                <DropdownMenu placement="top-end" gutter={8} modal={false}>
                  <DropdownMenu.Trigger class="cmp-model" disabled={!models().length} aria-label={model() ? `Model: ${model()!.label}` : "Choose a model"}>
                    <Show when={model()} fallback={<span class="cmp-model-label">{loading() ? "Loading agents…" : "No agents"}</span>}>
                      {picked => <><span class="cmp-account-mark"><BrandMark harness={picked().agent} size={12} /></span><span class="cmp-model-label">{picked().label}</span></>}
                    </Show>
                  </DropdownMenu.Trigger>
                  <DropdownMenu.Portal>
                    <DropdownMenu.Content class="cmp-popover cmp-menu" style={{ width: "240px" }} onCloseAutoFocus={event => { event.preventDefault(); focusComposer(); }}>
                      <For each={cloud.context.agents}>
                        {agent => (
                          <DropdownMenu.Group>
                            <DropdownMenu.GroupLabel class="cmp-menu-heading">{agent.name}</DropdownMenu.GroupLabel>
                            <For each={agent.models}>
                              {row => {
                                const key = `${agent.id}\u0000${row.id}`;
                                return (
                                  <DropdownMenu.Item class="cmp-menu-row" onSelect={() => setModelKey(key)}>
                                    <BrandMark harness={agent.id} size={14} />
                                    <span class="cmp-menu-title" style={{ "font-weight": 400, flex: 1 }}>{row.label ?? row.name ?? row.id}</span>
                                    <span class="cmp-menu-check"><Show when={model()?.key === key}><Icon name="check" size={14} /></Show></span>
                                  </DropdownMenu.Item>
                                );
                              }}
                            </For>
                          </DropdownMenu.Group>
                        )}
                      </For>
                    </DropdownMenu.Content>
                  </DropdownMenu.Portal>
                </DropdownMenu>
              </div>
              <div class="cmp-toolbar-end">
                <SendKey mode="send" blocked={blocked()} empty={!text().trim()} stopping={false} label="Start task" onSend={send} onStop={() => {}} />
              </div>
            </div>
          </div>
        </div>
        <Show when={showStarters()}>
          <section class="cl-starters" aria-label="Starter tasks">
            <span class="cl-starters-label">Start with</span>
            <div class="cl-starters-list">
              <For each={STARTERS}>
                {starter => (
                  <button type="button" class="cl-starter" onClick={() => useStarter(starter)}>
                    <Icon name={starter.icon} size={14} />
                    <span class="cl-starter-text">
                      <span class="cl-starter-title">{starter.title}</span>
                      <span class="cl-starter-sub">{starter.description}</span>
                    </span>
                  </button>
                )}
              </For>
            </div>
          </section>
        </Show>
      </div>
    </div>
  );
}

/** A first message stays above the composer while the cloud accepts it; an accepted task opens on its own. */
function LaunchPill(props: { launch: Launch }) {
  const busy = () => props.launch.state === "sending";
  const excerpt = () => {
    const line = props.launch.text.split("\n")[0]?.trim() ?? "";
    return line.length > 64 ? `${line.slice(0, 63).trimEnd()}…` : line;
  };
  return (
    <div class="cl-launch">
      <TrayPill
        tone={busy() ? undefined : "warning"}
        icon="danger-triangle"
        iconElement={busy() ? <GlyphSpinner box={14} cell={1.5} decorative /> : undefined}
        title={busy() ? "Starting your task" : "Your task didn't start"}
        subtitle={busy() ? `${excerpt()} · ${props.launch.repository}` : props.launch.message ?? excerpt()}
        role={busy() ? "status" : "alert"}
      >
        <Show when={props.launch.workspaceId}>{id => <button type="button" class="cmp-text-action" onClick={() => void openHistory(id())}>History</button>}</Show>
        <Show when={!busy()}><button type="button" class="cmp-text-action" onClick={() => void launch(null, props.launch.key)}>Retry</button></Show>
        <Show when={!busy()}><button type="button" class="cmp-text-action" aria-label="Dismiss" onClick={() => dismissLaunch(props.launch.key)}><Icon name="close" size={12} /></button></Show>
      </TrayPill>
    </div>
  );
}
