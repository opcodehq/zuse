// Cloud as a computer in the regular composer. In the hosted app it is the only computer: the project chip lists
// the account's cloud repositories, the model and access controls use the cloud agent catalog, and sending starts
// a cloud chat (crates/ui composer/cloud.rs). What a cloud chat still needs shows as tray pills.
import { hostedBrowser } from "@/core/auth";
import { navigate, setView, view } from "@/core/view";
import { archiveWorkspace } from "@/features/plugins-cloud/cloud/state";
import { owner, ownerKey, signedIn } from "@/features/plugins-cloud/account";
import { agentState, cloud, dismissLaunch, launch, loadBilling, loadContext, loadRepositories, loadWorkspaces, openHistory, type Launch, type LaunchDraft } from "@/features/plugins-cloud/cloud/state";
import type { CloudContextProject } from "@/features/plugins-cloud/cloud/types";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import { createEffect, createMemo, createRoot, createSignal, For, Show } from "solid-js";
import { cloudAvailable } from "@/features/connection/cloud-availability";
export { cloudAvailable } from "@/features/connection/cloud-availability";
import { createStore } from "solid-js";
import { Popover } from "@kobalte/core/popover";
import { Glyph } from "./assets";
import { ACCOUNT_OPTION, automaticReviewSupported, defaults, resolve, updateDefaults } from "./catalog";
import { cloudTarget, launchOffers, launchProvider, setCloudChosen } from "./cloudCatalog";
import { attachmentLimit, chooseLaunch, filesRefusal, holdsAttachments, launchSize, launchSizes, preferenceFor, refusalMessage, selectedSize, sizeName, sizeResources, sizeUpgrade, type LaunchChoice } from "./cloudLaunch";
import { ACCESS } from "./Controls";
import { attachmentsFor, clearDraft, clearFailure, fail, focusComposer, restoreAttachments, setDraft, takeAttachments } from "./drafts";
import { takeUpload } from "./launchUploads";
import { SearchPicker } from "./Targets";
import { AnnotationRow, AttachmentsRow, SendFailure } from "./Tray";
import { TrayPill } from "./TrayPill";
export { cloudChosen, cloudTarget, setCloudChosen } from "./cloudCatalog";

type Mode = LaunchDraft["runtimeMode"];
const MODES: { value: Mode; access: keyof typeof ACCESS }[] = [
  { value: "approval-required", access: "workspace-write" },
  { value: "auto", access: "auto" },
  { value: "full-access", access: "danger-full-access" },
];
// The hosted app has a settings page for each part of Cloud; a computer keeps them all under Cloud workspaces.
const openSettings = (section: "billing" | "cloud" | "subscriptions") => navigate({ kind: "settings", section: hostedBrowser() ? section : "cloud" });
export const cloudProjectName = (project: CloudContextProject) => project.displayName ?? project.name ?? project.projectId;

const emptyPick = { projectId: "", mode: "" as Mode | "", setup: false, baseRef: "" };
const [pick, setPick] = createStore({ ...emptyPick });
/** The next cloud chat configures the base computer. */
export const setupChat = () => pick.setup;
export const leaveSetupChat = () => setPick(draft => { draft.setup = false; });

/** Opens a new cloud chat with its first message drafted, never sent (crates/ui shell/first_run.rs). */
export function draftCloudChat(text: string, options: { projectId?: string; setup?: boolean } = {}) {
  setCloudChosen(true);
  setPick(draft => { draft.setup = options.setup === true; if (options.projectId) draft.projectId = options.projectId; });
  setView(draft => { Object.assign(draft, { selectedChatId: null, route: { kind: "chat" } }); });
  setDraft("", { text });
  focusComposer();
}
/** Opens the new-chat composer on this repository, keeping whatever is already typed. */
export function newCloudChat(projectId: string) {
  setCloudChosen(true);
  setPick(draft => { Object.assign(draft, { projectId, setup: false, baseRef: "" }); });
  setView(draft => { Object.assign(draft, { selectedChatId: null, route: { kind: "chat" } }); });
  focusComposer();
}
/** Nothing to choose from yet. A refresh behind known choices is not loading. */
const loading = () => !cloud.context.launch && (!cloud.context.loaded || cloud.context.loading);
export const cloudProject = createRoot(() => createMemo(() => {
  const projects = cloud.context.projects;
  return projects.find(p => p.projectId === pick.projectId) ?? projects[0] ?? null;
}));
const mode = (): Mode => {
  const wanted = pick.mode || view.preferences.defaultPermissionMode;
  return wanted === "auto" && !automaticReviewSupported(resolve().harness) ? "approval-required" : wanted;
};

/** What the picker's agent, account, model and settings come to, or why they can't start a chat. */
function launchChoice(): { choice: LaunchChoice } | { reason: string } {
  const r = resolve();
  const { [ACCOUNT_OPTION]: account, ...options } = r.options;
  const result = r.harness === "zuse" && !r.modelId
    ? { refusal: { kind: "creditsNeedPick" as const } }
    : chooseLaunch(launchOffers(), preferenceFor(r.harness ?? "", r.modelId, account, r.ladder.length ? r.reasoning : undefined, options));
  return "choice" in result ? result : { reason: refusalMessage(result.refusal) };
}

/** The one thing a cloud chat still needs, worded like desktop's composer notices. */
export function cloudBlocker(): { title: string; subtitle: string; tone?: "warning"; busy?: boolean; action?: { label: string; run: () => void } } | null {
  if (!signedIn() || loading()) return null;
  if (cloud.context.error) return { title: "Cloud repositories are unavailable", subtitle: cloud.context.error, tone: "warning", action: { label: "Retry", run: () => void loadContext() } };
  if (cloud.billing.subscribed === false) return { title: "Choose a cloud plan", subtitle: "Cloud chats run on computers billed to your plan.", action: { label: "Plans", run: () => openSettings("billing") } };
  if (!cloud.context.projects.length) return { title: "Add a repository", subtitle: "Connect GitHub and choose the repositories cloud chats work in.", action: { label: "Set up", run: () => openSettings("cloud") } };
  const project = cloudProject();
  if (project?.canCreate === false) return { title: "This repository can't start a chat", subtitle: typeof project.creationBlockedReason === "string" && project.creationBlockedReason ? project.creationBlockedReason : "Select a repository available through your connected GitHub installation.", tone: "warning" };
  const provider = launchProvider();
  if ("reason" in provider) return { title: "Cloud computers aren't ready", subtitle: provider.reason, tone: "warning", action: { label: "Retry", run: () => void loadContext() } };
  if (resolve().noAgents) return { title: "No cloud agents available", subtitle: `Connect an agent in Settings → ${hostedBrowser() ? "AI subscriptions" : "Cloud workspaces"}.`, tone: "warning", action: { label: "Settings", run: () => openSettings("subscriptions") } };
  return null;
}
export const cloudSendBlocked = () => loading() || !!cloudBlocker() || !cloudProject();

/** Sends the draft as a cloud chat's first message; false when it can't be sent yet, and the draft stays. */
export function sendCloud(text: string) {
  const project = cloudProject();
  const provider = launchProvider();
  const files = attachmentsFor("");
  if (cloudSendBlocked() || !project || "reason" in provider || (!text.trim() && !files.length)) return false;
  const context = cloud.context.launch;
  const picked = launchChoice();
  const size = launchSize(context, provider.provider, defaults().cloudSize ?? null);
  const refused = "reason" in picked ? picked.reason
    : "reason" in size ? size.reason
    : !files.length ? null
    : files.some(file => file.error) ? "Remove the attachments that failed before sending."
    : !holdsAttachments(context, provider.provider) ? "A first message can't carry files here yet. Start the chat, then attach them."
    : filesRefusal(files.map(file => file.size), attachmentLimit(context?.launchAttachmentLimit));
  if (refused || "reason" in picked || "reason" in size) {
    fail("", `Draft saved · not queued. ${refused}`);
    return false;
  }
  clearFailure();
  void launch({
    project, agent: picked.choice.agent, model: picked.choice.model, choice: picked.choice, branch: "", baseRef: pick.baseRef, providerId: provider.provider, sizeId: size.sizeId,
    runtimeMode: mode(), text: text.trim() || "See the attached file(s).", ...(files.length ? { files: takeAttachments("") } : {}), ...(pick.setup ? { purpose: "machine-setup" as const } : {}),
  });
  setPick(draft => { Object.assign(draft, { setup: false, baseRef: "" }); });
  return true;
}

/** Gives up on a first message whose files didn't upload: its computer goes, the message comes back as the draft. */
export function removeFailedUpload(workspaceId: string) {
  const kept = takeUpload(workspaceId);
  if (!kept) return;
  archiveWorkspace(workspaceId);
  draftCloudChat(kept.text);
  restoreAttachments("", kept.files);
}

// Launches already opened, so returning to a new chat never reopens one.
const opened = new Set<string>();
createRoot(() => {
  // Choices belong to the account that made them. A dropped connection names no account and changes nothing.
  let chooser = "", writer = "";
  createEffect(() => ownerKey(owner()), key => {
    if (!key) return;
    if (chooser && chooser !== key) setPick(draft => { Object.assign(draft, emptyPick); });
    chooser = key;
    // Someone else signed in on this browser: what the last person was writing isn't theirs.
    const person = owner()?.accountId ?? "";
    if (writer && writer !== person) clearDraft("");
    writer = person;
  });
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
  // The context lists the repositories and subscriptions a chat can use; reload it when either changes, without a
  // page reload. A change that lands during a load is picked up when that load ends.
  let known: string | null = null;
  const usable = () => `${ownerKey(owner())}|${cloud.repos.projects.map(p => p.projectId).join()}|${agentState.connections.map(row => `${row.connectionId}:${row.state}`).join()}`;
  createEffect(() => (cloud.repos.listing || !cloud.repos.loaded || cloud.context.loading ? null : usable()), next => {
    if (next === null) return;
    const changed = known !== null && next !== known;
    known = next;
    if (changed && cloud.context.loaded) void loadContext();
  });
});

export function CloudProjectChip() {
  return (
    <SearchPicker
      label={loading() ? "Loading…" : cloudProject() ? cloudProjectName(cloudProject()!) : "Add repository"}
      ariaLabel="Project"
      icon="folder"
      disabled={loading()}
      options={cloud.context.projects.map(row => ({ id: row.projectId, label: cloudProjectName(row), icon: "folder", selected: row.projectId === cloudProject()?.projectId, onSelect: () => setPick(draft => { Object.assign(draft, { projectId: row.projectId, baseRef: "" }); }) }))}
      search="Search repositories…"
      empty="No repositories yet."
      noMatch="No repositories match."
      footer={{ label: "Add repository…", icon: "plus", onSelect: () => openSettings("cloud") }}
    />
  );
}

/** The new chat's computer. With more than one size it opens the list of them. */
export function CloudComputerChip() {
  const sizes = () => launchSizes(cloud.context.launch);
  const size = () => selectedSize(cloud.context.launch, defaults().cloudSize ?? null);
  return (
    <Show when={sizes().length > 1} fallback={
      <span class="cmp-tray-chip" title="Cloud chats run on a private cloud computer">
        <Glyph name="cloud" size={14} />
        <span class="cmp-truncate">Cloud</span>
      </span>
    }>
      <SearchPicker
        label={size() ? sizeName(size()!) : "Cloud"}
        ariaLabel="Computer size"
        icon="cloud"
        options={sizes().map(row => ({
          id: row.id, label: sizeName(row), meta: sizeUpgrade(row) ?? sizeResources(row), selected: row.id === size()?.id,
          onSelect: () => (row.available ? updateDefaults(draft => { draft.cloudSize = row.id; }) : openSettings("billing")),
        }))}
        empty="No cloud computer sizes."
        noMatch="No sizes match."
      />
    </Show>
  );
}

/** The branch a new cloud chat starts from. The account's repositories aren't listed branch by branch, so it's typed. */
export function CloudBranchChip() {
  const [open, setOpen] = createSignal(false);
  const base = () => cloudProject()?.defaultBranch ?? "main";
  const [value, setValue] = createSignal("");
  const apply = (next: string) => { setPick(draft => { draft.baseRef = next.trim() === base() ? "" : next.trim(); }); setOpen(false); };
  return (
    <Show when={cloudProject()}>
      <Popover open={open()} onOpenChange={next => { setOpen(next); if (next) setValue(pick.baseRef || base()); }} placement="top-start" gutter={6}>
        <Popover.Trigger class="cmp-tray-chip" aria-label="Start from branch">
          <Glyph name="git-branch" size={14} />
          <span class="cmp-truncate">{pick.baseRef || base()}</span>
          <Icon name="alt-arrow-down" size={12} class="cmp-chevron" />
        </Popover.Trigger>
        <Popover.Portal>
          <Popover.Content class="cmp-popover cmp-menu" style={{ width: "280px" }} aria-label="Start from branch" onCloseAutoFocus={event => { event.preventDefault(); focusComposer(); }}>
            <form onSubmit={event => { event.preventDefault(); apply(value()); }}>
              <label class="cmp-menu-search">
                <Icon name="git-branch" size={14} />
                <input ref={element => queueMicrotask(() => element.select())} value={value()} placeholder={base()} aria-label="Branch name" autocomplete="off" spellcheck="false" onInput={event => setValue(event.currentTarget.value)} />
              </label>
              <button type="submit" class="cmp-menu-row"><span class="cmp-menu-title" style={{ "font-weight": 400 }}>Start from {value().trim() || base()}</span></button>
            </form>
            <Show when={pick.baseRef}><button type="button" class="cmp-menu-row" onClick={() => apply("")}><span class="cmp-menu-title" style={{ "font-weight": 400 }}>Use {base()}</span></button></Show>
          </Popover.Content>
        </Popover.Portal>
      </Popover>
    </Show>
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
                  <DropdownMenu.RadioItem value={item.value} class="cmp-menu-row" data-tall="true" closeOnSelect disabled={item.value === "auto" && !automaticReviewSupported(resolve().harness)}>
                    <Glyph name={ACCESS[item.access].icon} size={16} style={{ color: mode() === item.value ? "var(--text)" : "var(--text-muted)" }} />
                    <span class="cmp-menu-text">
                      <span class="cmp-menu-title">{ACCESS[item.access].label}</span>
                      <span class="cmp-menu-desc">{item.value === "auto" && !automaticReviewSupported(resolve().harness) ? "Not available for this agent" : ACCESS[item.access].description}</span>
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

/** Tray rows above a new cloud chat: launches still being accepted, then what the chat still needs. */
export function CloudTray() {
  return (
    <>
      <Show when={pick.setup && cloudTarget()}>
        <TrayPill icon="monitor" title="Setting up your base computer" subtitle="The agent tests a setup script and proposes it. Nothing changes until you rebuild." role="status">
          <button type="button" class="cmp-text-action" onClick={leaveSetupChat}>Use a regular chat</button>
        </TrayPill>
      </Show>
      <For each={cloud.launches.filter(item => item.state !== "accepted")}>{item => <LaunchPill launch={item} />}</For>
      <AttachmentsRow />
      <AnnotationRow />
      <SendFailure />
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
