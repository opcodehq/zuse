// Cloud setup: repositories and GitHub (crates/viewport/src/cloud_repositories), plus retained image storage for Usage.
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { Dialog, IconButton, Menu, type MenuItem, Tooltip } from "@/ui/primitives";
import { createMemo, createSignal, For, Match, onCleanup, onSettled, Show, Switch } from "solid-js";
import { openExternal, owner, signedIn } from "../account";
import { Action, Badge, ConfirmDialog, Group, Note, Row } from "../ui";
import { selectEnvironment } from "./environments";
import { loadMachine, machine, repositorySlug } from "./machine";
import { setUpWithAgent } from "./MachineSettings";
import { openCloudPage } from "./pages";
import { manageAccessUrl, nextStep, setupStatus } from "./repository-setup";
import "./settings-pages.css";
import { usd } from "./money";
import { canManageRepositories, clearRepoNotice, cloud, connectGithub, connectRepositories, deleteImage, disconnectGithub, dismissGithubOperation, githubAction, loadImage, loadRepositories, removeRepository } from "./state";
import type { CloudProject, GithubRepository } from "./types";

const identity = (value: string) => value.replace(/^github\.com\//, "").toLowerCase();
export const githubConnected = () => !!cloud.repos.github?.installations.some((install) => !install.suspended);
export const repositoryBusy = () => cloud.repos.listing || cloud.repos.githubLoading || cloud.repos.connecting.length > 0 || !!cloud.repos.removing;

export function Avatar(props: { name: string; url?: string | null; size: number }) {
  const [failed, setFailed] = createSignal(false);
  const fallback = () => (props.name.split("/")[0] ?? props.name).slice(0, 2).toUpperCase();
  return (
    <span class="pc-repo-avatar" aria-hidden="true" style={{ width: `${props.size}px`, height: `${props.size}px` }}>
      <Show when={props.url?.startsWith("https://") && !failed() ? props.url : null} fallback={fallback()}>
        {(src) => <img src={src()} alt="" loading="lazy" onError={() => setFailed(true)} />}
      </Show>
    </span>
  );
}

/** Repositories and GitHub, with GitHub first until it is connected. */
export function Setup() {
  onSettled(() => {
    if (!cloud.repos.loaded) void loadRepositories();
    // Each repository's setup is part of the base computer's.
    void loadMachine();
    // Access changed on GitHub shows up when the person comes back from it.
    const back = () => { if (signedIn()) void loadRepositories(); };
    addEventListener("focus", back);
    return () => removeEventListener("focus", back);
  });
  return (
    <div class="pc-stack">
      <Show
        when={githubConnected()}
        fallback={
          <>
            <GithubGroup />
            <Repositories />
          </>
        }
      >
        <Repositories />
        <GithubGroup />
      </Show>
    </div>
  );
}

function Repositories() {
  const [removing, setRemoving] = createSignal<CloudProject | null>(null);
  const empty = () => cloud.repos.projects.length === 0;
  const manager = canManageRepositories;
  const team = () => !!owner()?.organizationId;
  // "Still loading" must not read as "you can only look".
  const viewer = () => team() && !!cloud.repos.github && !manager();
  const failed = () => cloud.repos.projects.find(project => project.state === "failed") ?? null;
  const step = () => (manager() && !empty() ? nextStep(machine.value ? !machine.value.recipe.setupScript.trim() : null, machine.value?.imageState === "failed", failed() ? repositorySlug(failed()!) : null) : null);
  return (
    <Group
      title="Repositories"
      help={team() ? "Shared with everyone in this workspace: every member's cloud chats can check these out." : "Personal, organization and collaborator repositories cloud chats can check out."}
      action={<Show when={!viewer()} fallback={<Tooltip content="Owners and admins choose the workspace's repositories. Every member's cloud chats can check them out."><span tabindex={0}><Badge tone="outline">View only</Badge></span></Tooltip>}><Show when={!empty()}><RepositoryPicker iconOnly /></Show></Show>}
    >
      <Show when={step()}>
        {next => (
          <div class="cs-next" data-failed={next().failed ? "true" : undefined}>
            <Icon name={next().failed ? "danger-triangle" : "monitor"} size={14} />
            <Tooltip content={next().tip}><span class="cs-next-copy" tabindex={0}><strong>{next().title}</strong><span>{next().reason}</span></span></Tooltip>
            <span class="pc-grow" />
            <Action primary onClick={() => setUpWithAgent(failed()?.projectId)}>{next().action}</Action>
          </div>
        )}
      </Show>
      <Show when={empty()}>
        <div class="pc-repo-empty">
          <span>{repositoryBusy() ? "Loading repositories…" : "No repositories yet"}</span>
          <Show when={!viewer()} fallback={<span class="pc-muted">An owner or admin adds repositories for the workspace.</span>}>
            <Show when={githubConnected() || repositoryBusy()} fallback={<span class="pc-muted">Connect GitHub first</span>}><RepositoryPicker /></Show>
          </Show>
        </div>
      </Show>
      <For each={cloud.repos.projects} keyed={project => project.projectId}>{project => <Repository project={project()} manager={manager()} onRemove={() => setRemoving(project())} />}</For>
      <Show when={cloud.repos.connecting.length > 0}>
        <Note>Adding {cloud.repos.connecting.join(", ")}…</Note>
      </Show>
      <Show when={cloud.repos.notice}>{(notice) => <Note>{notice()}</Note>}</Show>
      <Show when={cloud.repos.error}>
        {(error) => (
          <div class="pc-inline-alert" role="alert">
            <span>{error()}</span>
            <button type="button" class="pc-error-dismiss" aria-label="Dismiss" onClick={clearRepoNotice}>
              <Icon name="close" size={12} />
            </button>
          </div>
        )}
      </Show>
      <Show when={removing()}>
        {project => <ConfirmDialog title={`Remove ${repositorySlug(project())}?`} description="New cloud chats can't use it. Existing chats are preserved." confirmLabel="Remove" busy={!!cloud.repos.removing} onCancel={() => setRemoving(null)} onConfirm={() => void removeRepository(project().projectId).then(() => setRemoving(null))} />}
      </Show>
    </Group>
  );
}

/** One repository with whether its tools are on the base computer, and the action that fits. */
function Repository(props: { project: CloudProject; manager: boolean; onRemove: () => void }) {
  const name = () => repositorySlug(props.project);
  const avatar = () => cloud.repos.github?.repositories.find(repo => repo.nameWithOwner.toLowerCase() === name().toLowerCase())?.ownerAvatarUrl;
  const status = () => setupStatus(props.project.state);
  const edit = () => { selectEnvironment(props.project.projectId); openCloudPage("environments"); };
  const agent = () => setUpWithAgent(props.project.projectId);
  const items = (): MenuItem[] => [
    status().agentFirst ? { label: "Edit setup script", icon: "pen", onSelect: edit } : { label: "Set up again with agent", icon: "bot", onSelect: agent },
    { label: "Remove repository", icon: "trash-bin-minimalistic", danger: true, disabled: repositoryBusy(), onSelect: () => props.onRemove() },
  ];
  return (
    <div class="pc-repo-row" data-setup="true">
      <Avatar name={name()} url={avatar()} size={24} />
      <div class="pc-row-copy">
        <div class="pc-row-title pc-truncate">{name()}</div>
        <div class="pc-repo-sub pc-truncate">{props.project.defaultBranch} · {props.project.visibility === "private" ? "Private" : "Public"}</div>
      </div>
      <Tooltip content={status().tip}><span tabindex={0}><Badge tone={status().tone}>{status().label}</Badge></span></Tooltip>
      <Show when={props.manager} fallback={<Action onClick={edit}>View setup</Action>}>
        <Action onClick={() => (status().agentFirst ? agent() : edit())}>{status().action}</Action>
        <Menu placement="bottom-end" trigger={attrs => <IconButton {...attrs} icon="more-horizontal" label={`More for ${name()}`} busy={cloud.repos.removing === props.project.projectId} />} items={items()} />
      </Show>
    </div>
  );
}

/** Desktop's anchored repository picker: search, multi-select, then add the selection one by one. */
export function RepositoryPicker(props: { iconOnly?: boolean; label?: string }) {
  const [open, setOpen] = createSignal(false);
  const [query, setQuery] = createSignal("");
  const [selected, setSelected] = createSignal<string[]>([]);
  // The header picker opens leftward from its trigger, so it may be no wider than the space to the trigger's right edge.
  const [room, setRoom] = createSignal<number | null>(null);
  let root: HTMLDivElement | undefined;
  let trigger: HTMLButtonElement | undefined;
  let search: HTMLInputElement | undefined;
  const disabled = () => repositoryBusy() || !githubConnected() || !canManageRepositories();
  const available = createMemo(() => {
    const included = new Set(cloud.repos.projects.map((p) => identity(p.repositoryIdentity)));
    return (cloud.repos.github?.repositories ?? []).filter((repo) => !included.has(repo.nameWithOwner.toLowerCase()));
  });
  const shown = createMemo(() => {
    const needle = query().trim().toLowerCase();
    if (!needle) return available();
    return available().filter((repo) => repo.nameWithOwner.toLowerCase().includes(needle) || (repo.description ?? "").toLowerCase().includes(needle));
  });
  const close = (refocus = true) => {
    setOpen(false);
    setSelected([]);
    setQuery("");
    if (refocus) trigger?.focus();
  };
  const toggle = () => {
    if (disabled() && !open()) return;
    if (open()) return close();
    setSelected([]);
    setRoom(props.iconOnly && trigger ? Math.max(240, Math.floor(trigger.getBoundingClientRect().right) - 8) : null);
    setOpen(true);
    void loadRepositories();
    queueMicrotask(() => search?.focus());
  };
  const pick = (name: string) => setSelected((list) => (list.includes(name) ? list.filter((n) => n !== name) : [...list, name]));
  const add = () => {
    const names = new Set(selected());
    const repos: GithubRepository[] = (cloud.repos.github?.repositories ?? []).filter((repo) => names.has(repo.nameWithOwner));
    if (!repos.length || repositoryBusy() || !canManageRepositories()) return;
    close();
    void connectRepositories(repos);
  };
  const outside = (event: PointerEvent) => {
    if (open() && root && !root.contains(event.target as Node)) close(false);
  };
  document.addEventListener("pointerdown", outside);
  onCleanup(() => document.removeEventListener("pointerdown", outside));
  return (
    <div class="pc-picker" ref={root} onKeyDown={(event) => event.key === "Escape" && open() && (event.stopPropagation(), close())}>
      <button
        ref={trigger}
        type="button"
        class="pc-action"
        data-icon-only={props.iconOnly ? "true" : undefined}
        aria-label="Add repository"
        title={props.iconOnly ? "Add repository" : undefined}
        aria-haspopup="dialog"
        aria-expanded={(open()) ? "true" : "false"}
        disabled={disabled()}
        onClick={toggle}
      >
        <span class="pc-action-label">
          <Icon name="plus" size={14} />
          <Show when={!props.iconOnly}>{props.label ?? "Repository"}</Show>
        </span>
      </button>
      <Show when={open()}>
        <div class="pc-picker-panel" role="dialog" aria-label="Repositories" style={{ "max-width": room() ? `${room()}px` : undefined }}>
          <div class="pc-picker-search">
            <input ref={search} class="field" type="search" placeholder="Search repositories…" aria-label="Search repositories" value={query()} onInput={(e) => setQuery(e.currentTarget.value)} />
            <IconButton icon="refresh" label="Refresh GitHub repositories" disabled={repositoryBusy()} busy={repositoryBusy()} onClick={() => void loadRepositories()} />
          </div>
          <div class="pc-picker-list" role="listbox" aria-multiselectable="true" aria-label="Available repositories">
            <For
              each={shown()}
              fallback={
                <div class="pc-picker-empty">{available().length === 0 ? "Every available repository is already included." : "No repositories match this search."}</div>
              }
            >
              {(repo) => (
                <button
                  type="button"
                  role="option"
                  class="pc-picker-choice"
                  aria-label={repo.isPrivate ? `${repo.nameWithOwner}, private` : repo.nameWithOwner}
                  aria-selected={(selected().includes(repo.nameWithOwner)) ? "true" : "false"}
                  onClick={() => pick(repo.nameWithOwner)}
                >
                  <Avatar name={repo.nameWithOwner} url={repo.ownerAvatarUrl} size={24} />
                  <span class="pc-truncate pc-grow">{repo.nameWithOwner}</span>
                  <Show when={repo.isPrivate}>
                    <Icon name="access-ask" size={12} label="Private" />
                  </Show>
                  <Show when={selected().includes(repo.nameWithOwner)}>
                    <Icon name="check" size={14} class="pc-ok-text" />
                  </Show>
                </button>
              )}
            </For>
          </div>
          <div class="pc-picker-foot">
            <span class="pc-muted">{selected().length === 0 ? `${available().length} available` : `${selected().length} selected`}</span>
            <Action primary disabled={selected().length === 0 || repositoryBusy() || !canManageRepositories()} onClick={add}>
              {selected().length === 0 ? "Add" : `Add ${selected().length}`}
            </Action>
          </div>
        </div>
      </Show>
    </div>
  );
}

function GithubGroup() {
  const [confirm, setConfirm] = createSignal(false);
  const github = () => cloud.repos.github;
  const loading = () => cloud.repos.githubLoading;
  const refresh = () => <Action icon="refresh" busy={loading()} onClick={() => void loadRepositories()}>Refresh</Action>;
  // Only the person whose own authorization this is can revoke it.
  const revoking = () => github()?.nativeAuthority === true && github()?.connectionState === "revoking";
  const canDisconnect = () => github()?.nativeAuthority === true && github()?.connectionState === "connected";
  const disconnecting = () => cloud.githubConnect.busy === "disconnect";
  return (
    <Group title="GitHub" help="Cloud agents commit, push and open pull requests as you. Repository access changes made on GitHub refresh here when you come back; existing cloud chats aren't affected.">
      <Show
        when={github()?.configured !== false}
        fallback={<Row title="GitHub App is not configured" description="Add the GitHub App credentials to the API, deploy it, then retry." action={<Badge tone="error">Unavailable</Badge>} />}
      >
        <GithubOperation />
        <Show when={revoking()}>
          <Row title="Finish disconnecting GitHub" description="GitHub has not confirmed revocation yet. Retry to finish safely." action={<Action primary busy={disconnecting()} onClick={() => void disconnectGithub()}>Retry disconnect</Action>} />
        </Show>
        <Show
          when={(github()?.installations.length ?? 0) > 0}
          fallback={
            <Show when={!cloud.githubConnect.operation && !revoking()}>
              <Row
                title="Connect GitHub"
                description="Choose repositories and let cloud agents push branches and open pull requests as you."
                action={<><Action primary icon="site-github" busy={cloud.githubConnect.busy === "start"} disabled={!canManageRepositories()} onClick={() => void connectGithub()}>Connect GitHub</Action>{refresh()}</>}
              />
            </Show>
          }
        >
          <For each={github()?.installations ?? []}>
            {(install) => (
              <Row
                title={<span class="cs-mark"><Avatar name={install.accountLogin} url={install.avatarUrl} size={20} />{install.accountLogin}</span>}
                description={`${install.accountType} · ${install.repositorySelection === "selected" ? `${github()?.repositories.filter(repo => repo.nameWithOwner.toLowerCase().startsWith(`${install.accountLogin.toLowerCase()}/`)).length ?? 0} selected` : "All repositories"}`}
                action={<><Show when={install.suspended}><Badge tone="warn">Suspended</Badge></Show><Show when={canManageRepositories()}><Action icon="arrow-up-right" onClick={() => openExternal(manageAccessUrl(install))}>Manage access</Action></Show></>}
              />
            )}
          </For>
          <Show when={!revoking()}>
            <Row
              class="cs-wrap"
              title={github()?.user ? `Connected as ${github()!.user!.login}` : "Connect your GitHub account"}
              description={github()?.user ? undefined : "Agents need your own authorization to push and open pull requests as you."}
              action={<>
                <Show when={canManageRepositories() || !github()?.user}><Action busy={cloud.githubConnect.busy === "start"} disabled={!!cloud.githubConnect.operation || !canManageRepositories()} onClick={() => void connectGithub()}>{github()?.user ? "Connect another account or organization" : "Connect GitHub"}</Action></Show>
                {refresh()}
                <Show when={canDisconnect()}><Menu placement="bottom-end" trigger={attrs => <IconButton {...attrs} icon="more-horizontal" label="More for GitHub" />} items={[{ label: "Disconnect GitHub…", icon: "logout-2", danger: true, onSelect: () => setConfirm(true) }]} /></Show>
              </>}
            />
          </Show>
        </Show>
      </Show>
      <Show when={confirm()}>
        <Dialog
          open
          onOpenChange={next => { if (!next) setConfirm(false); }}
          title="Disconnect GitHub?"
          description="This revokes your GitHub authorization and scoped Git credentials. Reconnect to use private repositories."
          footer={<><Action onClick={() => setConfirm(false)}>Keep connected</Action><Action primary busy={disconnecting()} onClick={() => void disconnectGithub().then(() => setConfirm(false))}>Disconnect</Action></>}
        />
      </Show>
    </Group>
  );
}

/** A GitHub connection in progress: authorize in the GitHub tab, pick an installation, then confirm the code. */
function GithubOperation() {
  const [code, setCode] = createSignal("");
  const busy = () => cloud.githubConnect.busy;
  const cancel = () => <Action disabled={!!busy() && busy() !== "status"} busy={busy() === "cancel"} onClick={() => void githubAction("cancel")}>Cancel</Action>;
  return (
    <>
      <Show when={cloud.githubConnect.operation}>
        {op => (
          <Switch>
            <Match when={["created", "authorizing", "exchanging"].includes(op().state)}>
              <Row title="Finish signing in with GitHub" description="Complete authorization in the GitHub tab. Zuse continues here." action={<><GlyphSpinner box={14} decorative />{cancel()}</>} />
            </Match>
            <Match when={op().state === "choosing"}>
              <Row title="Choose where Zuse can access repositories" description={op().user?.login ? `Signed in as ${op().user!.login}.` : undefined} action={cancel()} />
              <For each={op().installations ?? []} fallback={<Row title="No installations yet" description="Install the app on your account or an organization, then refresh." action={<Action icon="refresh" busy={busy() === "status"} disabled={!!busy() && busy() !== "status"} onClick={() => void githubAction("status")}>Refresh</Action>} />}>
                {install => (
                  <Row
                    title={install.accountLogin}
                    description={install.suspended ? "Installation suspended" : undefined}
                    action={<Action primary disabled={install.suspended || !!busy()} busy={busy() === "select"} onClick={() => void githubAction("select", { installationId: install.installationId })}>Connect</Action>}
                  />
                )}
              </For>
              <Show when={op().installUrl?.startsWith("https://github.com/apps/") ? op().installUrl : null}>
                {url => <Row title="Add an installation" description="Install the app or request organization approval, then refresh." action={<Action onClick={() => window.open(url(), "_blank", "noopener")}>Open GitHub</Action>} />}
              </Show>
            </Match>
            <Match when={op().state === "confirming"}>
              <Row title="Confirm the GitHub connection" description={`Signed in as ${op().user?.login ?? "a GitHub account"}. Enter the code shown in the GitHub tab. If you didn't just sign in, cancel.`}>
                <form class="pc-github-code" onSubmit={e => { e.preventDefault(); void githubAction("confirm", { confirmationCode: code() }); }}>
                  <input class="field pc-mono" aria-label="Confirmation code" placeholder="Code" autocomplete="one-time-code" value={code()} onInput={e => setCode(e.currentTarget.value)} />
                  <Action primary busy={busy() === "confirm"} onClick={() => void githubAction("confirm", { confirmationCode: code() })}>Confirm</Action>
                  {cancel()}
                </form>
              </Row>
            </Match>
            <Match when={["expired", "cancelled", "failed"].includes(op().state)}>
              <Row
                title={op().state === "expired" ? "GitHub sign-in expired" : op().state === "cancelled" ? "GitHub sign-in cancelled" : "GitHub connection failed"}
                action={<><Action onClick={dismissGithubOperation}>Dismiss</Action><Action primary busy={busy() === "start"} onClick={() => void connectGithub()}>Try again</Action></>}
              />
            </Match>
          </Switch>
        )}
      </Show>
      <Show when={cloud.githubConnect.error}>{error => <div class="pc-inline-alert" role="alert">{error()}</div>}</Show>
    </>
  );
}

/** Usage tab: a retained image keeps billing storage until deleted. */
export function ImageStorage() {
  const [confirm, setConfirm] = createSignal<string | null>(null);
  onSettled(() => {
    if (!cloud.repos.loaded) void loadRepositories();
    else void loadImage();
  });
  const storage = () => cloud.image.value?.storage ?? null;
  return (
    <Show when={storage()}>
      {(value) => {
        const deleting = () => value().state === "deleting";
        const included = () => !!cloud.billing.summary?.plan;
        const enabled = () => !cloud.image.loading && !cloud.image.building && !cloud.image.deleting && cloud.image.value?.state !== "building" && !deleting() && canManageRepositories();
        return (
          <Group title="Image storage" help={included() ? "Included in your plan while retained." : `${usd(value().monthlyCostMicros)} per 30 days, prorated while retained.`}>
            <Row
              title="Retained images"
              description={included() ? "Image storage is included in your plan." : "Storage counts toward your cloud usage and overage cap."}
              action={<Badge tone="outline">1</Badge>}
            />
            <Row
              title="Cloud image"
              description={
                deleting()
                  ? "Image deletion pending. Existing workspaces are preserved."
                  : value().billingEnabled
                    ? "Deleting this image requires a rebuild for future workspaces. Existing workspace disks and authentication are preserved."
                    : "Storage billing has not started. Deleting this image requires a rebuild for future workspaces."
              }
              action={
                <Action disabled={!enabled()} busy={cloud.image.deleting} onClick={() => setConfirm(value().snapshotId)}>
                  Delete image
                </Action>
              }
            />
            <Show when={!included()}>
              <Row
                title="Storage usage this period"
                description="Included in your cloud usage totals."
                action={<Badge tone="outline">{cloud.billing.summary ? usd(cloud.billing.summary.storageCostMicros) : "—"}</Badge>}
              />
            </Show>
            <Show when={value().lastError}>{(error) => <Note error>Cleanup will retry: {error()}</Note>}</Show>
            <Show when={cloud.image.error}>
              {(error) => (
                <div class="pc-inline-alert" role="alert">
                  <span>{error()}</span>
                  <Action disabled={cloud.image.loading} onClick={() => void loadImage()}>
                    Retry
                  </Action>
                </div>
              )}
            </Show>
            <Dialog
              open={confirm() !== null}
              onOpenChange={(next) => !next && setConfirm(null)}
              title="Delete saved image?"
              description="This removes the saved cloud image and stops its storage charges. Existing workspaces, conversations and files are preserved. Build another image before starting new workspaces."
              footer={
                <>
                  <Action onClick={() => setConfirm(null)}>Cancel</Action>
                  <button
                    type="button"
                    class="btn"
                    data-variant="danger"
                    onClick={() => {
                      const id = confirm();
                      setConfirm(null);
                      if (id) void deleteImage(id);
                    }}
                  >
                    Delete image
                  </button>
                </>
              }
            />
          </Group>
        );
      }}
    </Show>
  );
}
