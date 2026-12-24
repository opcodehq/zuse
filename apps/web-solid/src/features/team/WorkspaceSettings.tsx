// Settings → Workspace (crates/viewport/src/workspace_team/view.rs), with the model rules and member limits that desktop
// keeps under Cloud and Billing.
import { navigate } from "@/core/view";
import { state } from "@/core/store";
import { account, owner, ownerKey, signedIn } from "@/features/plugins-cloud/account";
import { AuditLog } from "./Audit";
import { Action, ErrorStrip, Group, PageTitle, Row, Segmented } from "@/features/plugins-cloud/ui";
import { Icon } from "@/ui/Icon";
import { createEffect, createSignal, For, Match, onCleanup, Show, Switch } from "solid-js";
import { aRole, CHAT_SHARING, departure, plural } from "./changes";
import { ChangeDialog, CreateDialog, InviteDialog } from "./Dialogs";
import { LimitsSection } from "./Limits";
import { loadDeletion, manage, previewChange, previewDeletion, renameWorkspace, setNewChatSharing } from "./manage";
import { Members, ReceivedInvitations, SentInvitations } from "./Members";
import { canBill, canManage, canRun, isLegacyPersonal, roleLabel } from "./model";
import { KeySections } from "./ModelKeys";
import { PolicySection } from "./ModelPolicy";
import { loadModels } from "./models-state";
import { Avatar, Blank } from "./parts";
import { SecuritySection, SsoRequired, useSsoReturn } from "./Security";
import { canInvite, currentWorkspaceName, loadInvitations, loadTeam, loadWorkspaceList, role, selectedId, selectedRow, selectWorkspace, setTeam, team, workspaceName } from "./state";
import "./workspace.css";

type Open = "invite" | "create" | null;
const REFRESH = 30_000;
const reload = () => { setTeam(draft => { draft.error = null; }); void loadWorkspaceList(); void loadInvitations(); };

export function WorkspaceSettings() {
  const [open, setOpen] = createSignal<Open>(null);
  const [log, setLog] = createSignal(false);
  useSsoReturn(() => !!account()?.login);
  // Other people join, leave and accept while this page is open.
  const timer = setInterval(() => {
    if (team.busy || document.hidden) return;
    // Only the list says when a single sign-on counts.
    if (blocked()) void loadWorkspaceList();
    else void loadTeam(true);
  }, REFRESH);
  onCleanup(() => clearInterval(timer));
  createEffect(() => team.notice, notice => {
    if (!notice) return;
    const clear = setTimeout(() => setTeam(draft => { draft.notice = null; }), 5000);
    return () => clearTimeout(clear);
  });
  // What can be read depends on the role, and a new connection or workspace starts over.
  createEffect(() => [ownerKey(owner()), owner()?.organizationId ? (team.team?.role ?? null) : null, state.epoch] as const, (now, before) => {
    const current = now[1];
    // Other news about the account, such as a sign-in under way, is no reason to read again.
    if (!current || before?.every((part, index) => part === now[index])) return;
    loadModels({ run: canRun(current), bill: canBill(current) });
    if (current === "owner") void loadDeletion();
  });
  const none = () => !owner()?.organizationId && !team.rows.length;
  // An owner still gets the settings, so a broken identity provider can be fixed.
  const blocked = () => !!owner()?.organizationId && selectedRow()?.ssoRequired === true && role() !== "owner";
  return (
    <Show when={!(log() && canManage(role()) && !blocked())} fallback={<AuditLog onBack={() => setLog(false)} />}>
    <div class="pc-page">
      <PageTitle title="Workspace" subtitle="Its name, members, defaults and the models people can use." />
      <div class="pc-stack">
        <Show when={team.notice}>{notice => <div class="ws-notice" role="status"><Icon name="check-circle" size={14} />{notice()}</div>}</Show>
        <Show when={signedIn() && team.loaded && !blocked() && !manage.confirm && !open() ? team.error : null}>
          {error => <ErrorStrip onDismiss={() => setTeam(draft => { draft.error = null; })}>{error()} <button type="button" class="pc-link-button" onClick={reload}>Try again</button></ErrorStrip>}
        </Show>
        <Switch fallback={<Page onOpen={setOpen} onAudit={() => setLog(true)} />}>
          <Match when={!signedIn()}>
            <div class="pc-card"><Blank title="Sign in to use workspaces" body="Workspaces share repositories, agents and billing with your team. Sign in from General to create or join one." /></div>
          </Match>
          <Match when={!team.loaded}>
            <div class="pc-card"><Blank title="Loading your workspace" body="Checking your workspaces and invitations…" /></div>
          </Match>
          <Match when={blocked()}><SsoRequired /><Workspaces onCreate={() => setOpen("create")} /></Match>
          <Match when={none() && team.error && team.available}>
            <div class="pc-card"><Blank title="Couldn't load your workspaces" body={team.error!} action={{ label: "Try again", run: reload }} /></div>
          </Match>
          <Match when={none() && !team.available}>
            <div class="pc-card"><Blank title="Workspaces aren't turned on here" body="This server hasn't enabled team workspaces yet. Everything you do stays on your account in the meantime." /></div>
          </Match>
          <Match when={none()}>
            <ReceivedInvitations />
            <div class="pc-card">
              <Blank
                title={team.invitations.length ? "Or start your own" : "Create your first workspace"}
                body="A workspace holds your team's repositories, agents and billing. Create one, then invite people."
                action={{ label: "Create a workspace", run: () => setOpen("create"), disabled: !!team.busy }}
              />
            </div>
          </Match>
        </Switch>
      </div>
      <ChangeDialog />
      <Show when={open() === "invite"}><InviteDialog onClose={() => setOpen(null)} /></Show>
      <Show when={open() === "create"}><CreateDialog onClose={() => setOpen(null)} /></Show>
    </div>
    </Show>
  );
}

function Page(props: { onOpen: (open: Open) => void; onAudit: () => void }) {
  const inTeam = () => !!owner()?.organizationId;
  const admin = () => canManage(role());
  const members = () => team.team?.members?.length ?? 0;
  const subtitle = () => {
    if (!inTeam()) return "Your personal space on this account";
    return [role() && (role() === "billing" ? "You manage billing" : `You're ${aRole(role())}`), admin() && team.team && plural(members(), "member", "members")].filter(Boolean).join(" · ");
  };
  return (
    <>
      <Welcome onInvite={() => props.onOpen("invite")} />
      <ReceivedInvitations />
      <div class="ws-head">
        <Avatar seed={selectedId() ?? "local"} name={currentWorkspaceName()} large />
        <div class="ws-head-copy"><h2>{currentWorkspaceName()}</h2><p>{subtitle()}</p></div>
        {/* With nobody else here yet, Members already leads with it. */}
        <Show when={inTeam() && admin() && members() > 1}><Action primary icon="plus" onClick={() => props.onOpen("invite")}>Invite people</Action></Show>
      </div>
      <Show when={inTeam()}>
        <Show when={team.team} fallback={<Show when={team.teamLoading}><p class="ws-hint" role="status">Loading members…</p></Show>}>
          <Members onInvite={() => props.onOpen("invite")} />
          <Show when={admin()}><SentInvitations onAgain={() => props.onOpen("invite")} /><Rename /></Show>
          <Defaults />
          <Show when={canRun(role())}><PolicySection /><KeySections /></Show>
          <Show when={canBill(role())}><LimitsSection /></Show>
          <Show when={admin()}><SecuritySection onAudit={() => props.onAudit()} /></Show>
        </Show>
      </Show>
      <Workspaces onCreate={() => props.onOpen("create")} />
      <Show when={inTeam() && team.team}><Departure /></Show>
    </>
  );
}

/** Right after creating or joining: what this workspace is and what to do next. */
function Welcome(props: { onInvite: () => void }) {
  const dismiss = () => setTeam(draft => { draft.welcome = null; });
  return (
    <Show when={team.welcome?.id === selectedId() ? team.welcome : null}>
      {welcome => (
        <div class="ws-welcome">
          <Icon name="check-circle" size={18} />
          <div>
            <strong>{welcome().joined ? `Welcome to ${welcome().name}` : `${welcome().name} is ready`}</strong>
            <p>{welcome().joined
              ? `${welcome().inviter ?? "An admin"} added you as ${aRole(welcome().role)}. Repositories, agents and connections here are shared with you; your chats stay private until you share them.`
              : "Invite your team, then connect GitHub so agents can work on your repositories."}</p>
            <div class="ws-welcome-actions">
              <Show when={welcome().joined}><Action primary onClick={() => { dismiss(); navigate({ kind: "settings", section: "subscriptions" }); }}>Connect your AI subscriptions</Action></Show>
              <Show when={!welcome().joined && canInvite() && (team.team?.members?.length ?? 0) > 1}><Action primary onClick={() => props.onInvite()}>Invite people</Action></Show>
              <Action onClick={dismiss}>Dismiss</Action>
            </div>
          </div>
        </div>
      )}
    </Show>
  );
}

function Rename() {
  // Follows the saved name until someone types; a refresh never replaces what is being typed.
  const [typed, setTyped] = createSignal<string | null>(null);
  const value = () => typed() ?? currentWorkspaceName();
  const ready = () => !team.busy && !!value().trim() && value().trim() !== currentWorkspaceName();
  const save = async () => { if (ready() && await renameWorkspace(value())) setTyped(null); };
  return (
    <Group title="General">
      <Row
        title="Workspace name"
        description="Shown to everyone here"
        action={
          <>
            <input class="field ws-name" aria-label="Workspace name" maxlength={64} autocomplete="off" value={value()} onInput={event => setTyped(event.currentTarget.value)} onKeyDown={event => { if (event.key === "Enter") { event.preventDefault(); void save(); } }} />
            <Action primary busy={team.busy === "rename"} disabled={!ready()} onClick={() => void save()}>Save</Action>
          </>
        }
      />
    </Group>
  );
}

function Defaults() {
  return (
    <Show when={team.team?.defaults}>
      {defaults => {
        const current = () => CHAT_SHARING.find(choice => choice.value === defaults().newChatSharing) ?? CHAT_SHARING[0];
        const editable = () => canManage(role()) && defaults().available !== false;
        return (
          <Group title="Defaults">
            <Row
              title="New chats start"
              description={`${current().detail} ${editable() ? "Each chat's creator can still change access from Share." : "Only owners and admins can change this."}`}
              action={<Segmented class="ws-sharing" label="New chats start" items={CHAT_SHARING.map(choice => ({ value: choice.value, label: choice.label }))} value={current().value} disabled={!editable() || !!team.busy} onChange={value => void setNewChatSharing(value)} />}
            />
          </Group>
        );
      }}
    </Show>
  );
}

function Workspaces(props: { onCreate: () => void }) {
  return (
    <Group title="Your workspaces" action={<Show when={team.available}><Action icon="plus" disabled={!!team.busy} onClick={() => props.onCreate()}>Create workspace</Action></Show>}>
      <For each={team.rows}>
        {row => (
          <Row
            title={<span class="ws-person"><Avatar seed={row.id} name={workspaceName(row)} /><span class="ws-person-copy"><span class="ws-person-name"><span>{workspaceName(row)}</span></span><small>{isLegacyPersonal(row) ? "Personal · Owner" : roleLabel(row.role)}</small></span></span>}
            action={
              <Show when={selectedRow()?.id === row.id} fallback={<Action disabled={!!team.busy} busy={team.busy === "select" && team.target === row.id} onClick={() => void selectWorkspace(row.id)}>Switch</Action>}>
                <span class="ws-current"><Icon name="check" size={12} />Current</span>
              </Show>
            }
          />
        )}
      </For>
    </Group>
  );
}

/** Leaving and deleting, each behind its confirmation. */
function Departure() {
  const me = () => team.team?.membershipId ?? null;
  return (
    <Show when={me() || role() === "owner"}>
      <Group title="Leave or delete">
        <Show when={me()}>
          {id => <Row title="Leave workspace" description={`You lose access to ${currentWorkspaceName()} and your running work stops.`} action={<Action disabled={!!team.busy} busy={team.busy === "preview" && team.target === id()} onClick={() => void previewChange(departure(id(), currentWorkspaceName()))}>Leave…</Action>} />}
        </Show>
        <Show when={role() === "owner"}>
          <Row
            title="Delete workspace"
            description={manage.deletion ? `Deletion ${manage.deletion}.` : "Deletes this workspace, its chats and cloud computers, removes teammates, and cancels its subscription."}
            action={<Action class="pc-action-danger" disabled={!!team.busy || !!manage.deletion} onClick={() => void previewDeletion()}>Delete…</Action>}
          />
        </Show>
      </Group>
    </Show>
  );
}
