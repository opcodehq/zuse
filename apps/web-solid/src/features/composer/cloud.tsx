// Cloud as a computer in the regular composer. In the hosted app it is the only computer: the project chip lists
// the account's cloud repositories, the model and access controls use the cloud agent catalog, and sending starts
// a cloud chat (crates/ui composer/cloud.rs). What a cloud chat still needs shows as tray pills.
import { hostedBrowser } from "@/core/auth";
import { navigate, view } from "@/core/view";
import { owner, ownerKey, signedIn } from "@/features/plugins-cloud/account";
import { cloud, dismissLaunch, launch, loadBilling, loadContext, loadRepositories, loadWorkspaces, openHistory, type Launch, type LaunchDraft } from "@/features/plugins-cloud/cloud/state";
import type { CloudContextProject } from "@/features/plugins-cloud/cloud/types";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import { createEffect, createMemo, createRoot, createSignal, For, Show } from "solid-js";
import { inComputerFrame } from "@/features/connection/multi/model";
import { createStore } from "solid-js";
import { BrandMark, Glyph } from "./assets";
import { ACCESS } from "./Controls";
import { focusComposer } from "./drafts";
import { SearchPicker } from "./Targets";
import { TrayPill } from "./Tray";

type Mode = LaunchDraft["runtimeMode"];
const MODES: { value: Mode; access: keyof typeof ACCESS }[] = [
  { value: "approval-required", access: "workspace-write" },
  { value: "auto", access: "auto" },
  { value: "full-access", access: "danger-full-access" },
];
// Settings → Cloud workspaces, without loading its page here.
const openCloud = () => navigate({ kind: "settings", section: "cloud" });
const prepared = (project: CloudContextProject) => project.prepared !== false;
export const cloudProjectName = (project: CloudContextProject) => project.displayName ?? project.name ?? project.projectId;

/** A new chat in the hosted app always runs in the cloud; there is no local engine to run it. */
/** Cloud chats belong to the signed-in account, wherever this app runs; never inside a cloud chat or a computer frame. */
export const cloudAvailable = () => signedIn() && !location.hash.startsWith("#cloud=") && !inComputerFrame();
// On a computer, Cloud is a choice next to it; the hosted app has no other computer, so Cloud is the only one.
const [cloudChosen, setCloudChosen] = createSignal(false);
export { cloudChosen, setCloudChosen };
export const cloudTarget = () => cloudAvailable() && !view.selectedChatId && (hostedBrowser() || cloudChosen());

const [pick, setPick] = createStore({ projectId: "", modelKey: "", mode: "" as Mode | "" });
const loading = () => !cloud.context.loaded || cloud.context.loading;
export const cloudProject = createRoot(() => createMemo(() => {
  const projects = cloud.context.projects;
  return projects.find(p => p.projectId === pick.projectId) ?? projects.find(prepared) ?? projects[0] ?? null;
}));
const models = createRoot(() => createMemo(() => cloud.context.agents.flatMap(agent => agent.models.map(model => ({ key: `${agent.id}\u0000${model.id}`, agent: agent.id, model: model.id, label: model.label ?? model.name ?? model.id })))));
const cloudModel = createRoot(() => createMemo(() => {
  const fallback = cloud.context.agents[0];
  const key = pick.modelKey || (fallback ? `${fallback.id}\u0000${fallback.defaultModel || fallback.models[0]?.id || ""}` : "");
  return models().find(row => row.key === key) ?? models()[0] ?? null;
}));
const mode = (): Mode => pick.mode || view.preferences.defaultPermissionMode;

/** The one thing a cloud chat still needs, worded like desktop's composer notices. */
export function cloudBlocker(): { title: string; subtitle: string; tone?: "warning"; busy?: boolean; action?: { label: string; run: () => void } } | null {
  if (!signedIn() || loading()) return null;
  if (owner()?.organizationId) return { title: "Cloud chats start from your personal account", subtitle: "Switch to your personal account to start one.", tone: "warning" };
  if (cloud.context.error) return { title: "Cloud repositories are unavailable", subtitle: cloud.context.error, tone: "warning", action: { label: "Retry", run: () => void loadContext() } };
  if (cloud.billing.subscribed === false) return { title: "Choose a cloud plan", subtitle: "Cloud chats run on computers billed to your plan.", action: { label: "Plans", run: () => openCloud() } };
  if (!cloud.context.projects.length) return { title: "Add a repository", subtitle: "Connect GitHub and choose the repositories cloud chats work in.", action: { label: "Set up", run: () => openCloud() } };
  const chosen = cloudProject();
  const image = cloud.image.value?.state;
  if (chosen && !prepared(chosen)) {
    if (cloud.image.building || image === "building") return { title: "Preparing the machine image", subtitle: `Installing ${cloudProjectName(chosen)}. You can send once it's ready.`, busy: true };
    if (image === "failed" || image === "auth-broken") return { title: "The machine image build failed", subtitle: "Check the build logs, then try again.", tone: "warning", action: { label: "Details", run: () => openCloud() } };
    return { title: "Build the machine image", subtitle: `${cloudProjectName(chosen)} needs an image before chats can run.`, action: { label: "Set up", run: () => openCloud() } };
  }
  if (!models().length) return { title: "No cloud agents available", subtitle: "Connect an agent in Settings → Cloud workspaces.", tone: "warning", action: { label: "Settings", run: () => openCloud() } };
  return null;
}
export const cloudSendBlocked = () => loading() || !!cloudBlocker() || !cloudProject() || !cloudModel();

/** Sends the draft as a cloud chat's first message; false when it can't be sent yet. */
export function sendCloud(text: string) {
  const project = cloudProject();
  const model = cloudModel();
  if (cloudSendBlocked() || !project || !model || !text.trim()) return false;
  void launch({ project, agent: model.agent, model: model.model, branch: "", runtimeMode: mode(), text: text.trim() });
  return true;
}

// Launches already opened, so returning to a new chat never reopens one.
const opened = new Set<string>();
createRoot(() => {
  // Load what the cloud composer and sidebar read, for whichever account is signed in.
  createEffect(() => [cloudAvailable(), ownerKey(owner()), cloud.context.loaded, cloud.workspaces.loaded, cloud.billing.loaded, cloud.repos.loaded] as const,
    ([available, key, context, workspaces, billing, repos]) => {
      if (!available || !key) return;
      if (!context) void loadContext();
      if (!workspaces) void loadWorkspaces();
      if (!billing) void loadBilling();
      if (!repos) void loadRepositories();
    });
  // A chat the cloud accepted from this tab opens right away, as a new local chat does.
  createEffect(() => cloud.launches.find(item => item.state === "accepted" && item.workspaceId && !opened.has(item.key)) ?? null, accepted => {
    if (!accepted?.workspaceId) return;
    opened.add(accepted.key);
    navigate({ kind: "cloudTask", workspaceId: accepted.workspaceId });
  });
  // Which repositories are prepared comes from the context; reload it when repositories change or a build
  // settles, so the composer unlocks without a page reload. Only settled snapshots are compared.
  let settled: string | null = null;
  createEffect(() => (cloud.repos.listing || !cloud.image.value ? null : `${cloud.repos.projects.map(p => p.projectId).join()}|${cloud.image.value.state}`), next => {
    if (next === null) return;
    const changed = settled !== null && next !== settled;
    settled = next;
    if (changed && cloud.context.loaded && !cloud.context.loading) void loadContext();
  });
});

export function CloudProjectChip() {
  return (
    <SearchPicker
      label={loading() ? "Loading…" : cloudProject() ? cloudProjectName(cloudProject()!) : "Add repository"}
      ariaLabel="Project"
      icon="dither-folder"
      disabled={loading()}
      options={cloud.context.projects.map(row => ({ id: row.projectId, label: cloudProjectName(row), icon: "dither-folder", meta: prepared(row) ? undefined : "Not prepared", selected: row.projectId === cloudProject()?.projectId, onSelect: () => setPick(draft => { draft.projectId = row.projectId; }) }))}
      search="Search repositories…"
      empty="No repositories yet."
      noMatch="No repositories match."
      footer={{ label: "Add repository…", icon: "plus", onSelect: () => openCloud() }}
    />
  );
}

export function CloudComputerChip() {
  return (
    <span class="cmp-tray-chip" title="Cloud chats run on a private cloud computer">
      <Glyph name="dither-cloud" size={14} />
      <span class="cmp-truncate">Cloud</span>
    </span>
  );
}

export function CloudAccess() {
  const access = () => ACCESS[MODES.find(item => item.value === mode())!.access];
  return (
    <DropdownMenu placement="top-start" gutter={8} modal={false}>
      <DropdownMenu.Trigger class="cmp-key" data-tone={mode() === "full-access" ? "warning" : mode() === "auto" ? "accent" : undefined} aria-label={`Permission mode: ${access().label}`} title={access().label}>
        <Glyph name={access().icon} size={15} />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content class="cmp-popover cmp-menu" style={{ width: "260px" }} onCloseAutoFocus={event => { event.preventDefault(); focusComposer(); }}>
          <DropdownMenu.Group>
            <DropdownMenu.GroupLabel class="cmp-menu-heading">Agent access</DropdownMenu.GroupLabel>
            <DropdownMenu.RadioGroup value={mode()} onChange={value => setPick(draft => { draft.mode = value as Mode; })}>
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
  );
}

export function CloudModel() {
  return (
    <DropdownMenu placement="top-end" gutter={8} modal={false}>
      <DropdownMenu.Trigger class="cmp-model" disabled={!models().length} aria-label={cloudModel() ? `Model: ${cloudModel()!.label}` : "Choose a model"}>
        <Show when={cloudModel()} fallback={<span class="cmp-model-label">{loading() ? "Loading agents…" : "No agents"}</span>}>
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
                      <DropdownMenu.Item class="cmp-menu-row" onSelect={() => setPick(draft => { draft.modelKey = key; })}>
                        <BrandMark harness={agent.id} size={14} />
                        <span class="cmp-menu-title" style={{ "font-weight": 400, flex: 1 }}>{row.label ?? row.name ?? row.id}</span>
                        <span class="cmp-menu-check"><Show when={cloudModel()?.key === key}><Icon name="check" size={14} /></Show></span>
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
  );
}

/** Tray rows above a new cloud chat: launches still being accepted, then what the chat still needs. */
export function CloudTray() {
  return (
    <>
      <For each={cloud.launches.filter(item => item.state !== "accepted")}>{item => <LaunchPill launch={item} />}</For>
      <Show when={cloudBlocker()}>
        {item => (
          <TrayPill tone={item().tone} icon="cloud" iconElement={item().busy ? <GlyphSpinner box={14} cell={1.5} decorative /> : undefined} title={item().title} subtitle={item().subtitle} role={item().tone ? "alert" : "status"}>
            <Show when={item().action}>{action => <button type="button" class="cmp-text-action" onClick={() => action().run()}>{action().label}</button>}</Show>
          </TrayPill>
        )}
      </Show>
    </>
  );
}

function LaunchPill(props: { launch: Launch }) {
  const busy = () => props.launch.state === "sending";
  const excerpt = () => {
    const line = props.launch.text.split("\n")[0]?.trim() ?? "";
    return line.length > 64 ? `${line.slice(0, 63).trimEnd()}…` : line;
  };
  return (
    <TrayPill
      tone={busy() ? undefined : "warning"}
      icon="danger-triangle"
      iconElement={busy() ? <GlyphSpinner box={14} cell={1.5} decorative /> : undefined}
      title={busy() ? "Starting cloud chat" : "The cloud chat didn't start"}
      subtitle={busy() ? `${excerpt()} · ${props.launch.repository}` : props.launch.message ?? excerpt()}
      role={busy() ? "status" : "alert"}
    >
      <Show when={props.launch.workspaceId}>{id => <button type="button" class="cmp-text-action" onClick={() => void openHistory(id())}>History</button>}</Show>
      <Show when={!busy()}><button type="button" class="cmp-text-action" onClick={() => void launch(null, props.launch.key)}>Retry</button></Show>
      <Show when={!busy()}><button type="button" class="cmp-text-action" aria-label="Dismiss" onClick={() => dismissLaunch(props.launch.key)}><Icon name="close" size={12} /></button></Show>
    </TrayPill>
  );
}
