// Sidebar footer workspace switcher and account menu (crates/viewport/src/workspace_team/switcher.rs).
import { navigate } from "@/core/view";
import { signOutOfAccount } from "@/features/connection/signin";
import { user } from "@/features/plugins-cloud/account";
import "@/features/plugins-cloud/plugins-cloud.css";
import { Action, ConfirmDialog } from "@/features/plugins-cloud/ui";
import { InviteDialog } from "@/features/team/Dialogs";
import {
  canInvite,
  createWorkspace,
  currentWorkspaceName,
  loadInvitations,
  loadWorkspaceList,
  respondToInvitation,
  selectedId,
  selectWorkspace,
  setTeam,
  team,
  workspaceName,
} from "@/features/team/state";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import { createSignal, For, Show } from "solid-js";
import {
  accountHeader,
  canSubmitWorkspaceName,
  invitationRows,
  invitationsHeading,
  MAX_WORKSPACE_NAME_LENGTH,
  MENU_LABELS,
  triggerLabel,
  workspaceInitial,
  workspaceRows,
  workspacesNote,
} from "./model";
import "./switcher.css";

export interface WorkspaceSwitcherProps {
  /** Overrides opening Settings → Workspace when Settings is selected. */
  onSettings?: () => void;
  /** Overrides opening the invite dialog when Invite people is selected. */
  onInvite?: () => void;
}

export function WorkspaceSwitcher(props: WorkspaceSwitcherProps) {
  const [open, setOpen] = createSignal(false);
  const [createOpen, setCreateOpen] = createSignal(false);
  const [inviteOpen, setInviteOpen] = createSignal(false);
  const [newName, setNewName] = createSignal("");
  const [signingOut, setSigningOut] = createSignal(false);
  const [signOutError, setSignOutError] = createSignal<string | null>(null);

  const account = () => accountHeader(user());
  const signedIn = () => !!user()?.id;
  const name = () => currentWorkspaceName();
  const rows = () => workspaceRows(team.rows, selectedId(), workspaceName);
  const invitations = () => invitationRows(team.invitations);
  const switching = () => team.busy === "select";
  const busy = () => !!team.busy || signingOut();
  const note = () => workspacesNote({ signedIn: signedIn(), loaded: team.loaded, count: rows().length });
  const tip = () => triggerLabel(name(), invitations().length, switching());
  const menuError = () => (!createOpen() ? (team.error ?? signOutError()) : null);

  const handleOpenChange = (next: boolean) => {
    if (switching() || signingOut()) return;
    setOpen(next);
    if (next) {
      setSignOutError(null);
      if (signedIn() && !team.busy) {
        void loadWorkspaceList();
        void loadInvitations();
      }
    }
  };

  const handleSelectWorkspace = async (id: string) => {
    if (busy()) return;
    if (id === selectedId()) {
      setOpen(false);
      return;
    }
    setSignOutError(null);
    const ok = await selectWorkspace(id);
    if (ok) setOpen(false);
  };

  const handleInvitation = async (id: string, join: boolean) => {
    if (busy()) return;
    setSignOutError(null);
    const ok = await respondToInvitation(id, join);
    if (ok && join) {
      setOpen(false);
      navigate({ kind: "settings", section: "workspace" });
    }
  };

  const openCreate = () => {
    setOpen(false);
    setNewName("");
    setTeam(draft => {
      draft.error = null;
    });
    setCreateOpen(true);
  };

  const closeCreate = () => {
    if (team.busy === "create" || team.busy === "select") return;
    setTeam(draft => {
      draft.error = null;
    });
    setCreateOpen(false);
  };

  const submitCreate = async () => {
    if (!canSubmitWorkspaceName(newName(), !!team.busy)) return;
    const ok = await createWorkspace(newName());
    if (ok) {
      setCreateOpen(false);
      setNewName("");
      navigate({ kind: "settings", section: "workspace" });
    }
  };

  const handleInvite = () => {
    setOpen(false);
    if (props.onInvite) props.onInvite();
    else setInviteOpen(true);
  };

  const handleSettings = () => {
    setOpen(false);
    if (props.onSettings) props.onSettings();
    else navigate({ kind: "settings", section: "workspace" });
  };

  const handleSignOut = async () => {
    if (busy()) return;
    setSigningOut(true);
    setSignOutError(null);
    const err = await signOutOfAccount();
    setSigningOut(false);
    if (err) setSignOutError(err);
    else setOpen(false);
  };

  const handleRetry = () => {
    if (busy()) return;
    if (team.error) {
      setTeam(draft => {
        draft.error = null;
      });
      void loadWorkspaceList();
      void loadInvitations();
    } else {
      setSignOutError(null);
    }
  };

  return (
    <>
      <DropdownMenu open={open()} onOpenChange={handleOpenChange} placement="top-start" gutter={6} modal={false}>
        <DropdownMenu.Trigger
          class="sw-trigger"
          disabled={switching() || signingOut()}
          aria-label={tip()}
          aria-busy={switching() || signingOut() ? "true" : undefined}
          title={tip()}
        >
          <span class="sw-badge" aria-hidden="true">
            <Show
              when={switching()}
              fallback={
                <span class="sw-avatar" data-size="trigger">
                  {workspaceInitial(name())}
                </span>
              }
            >
              <span class="sw-avatar" data-size="trigger">
                <GlyphSpinner box={12} cell={1.5} tone="current" decorative />
              </span>
            </Show>
            <Show when={invitations().length > 0 && !switching()}>
              <span class="sw-dot" />
            </Show>
          </span>
          <span class="sw-trigger-name">{name()}</span>
          <Icon name="alt-arrow-up" size={10} class="sw-chevron" />
        </DropdownMenu.Trigger>

        <DropdownMenu.Portal>
          <DropdownMenu.Content
            class="menu sw-menu"
            data-wide={invitations().length > 0 ? "true" : undefined}
            aria-label={MENU_LABELS.workspacesCaption}
          >
            <Show when={account()}>
              {person => (
                <>
                  <div class="sw-account">
                    <span class="sw-avatar" data-shape="person" aria-hidden="true">
                      {person().initials}
                    </span>
                    <div class="sw-account-copy">
                      <span class="sw-account-name">{person().identity}</span>
                      <Show when={person().email}>
                        {email => <span class="sw-account-email">{email()}</span>}
                      </Show>
                    </div>
                  </div>
                  <DropdownMenu.Separator class="sw-sep" />
                </>
              )}
            </Show>

            <Show when={invitations().length > 0}>
              <div class="sw-caption">{invitationsHeading(invitations().length)}</div>
              <div class="sw-invites">
                <For each={invitations()}>
                  {inv => (
                    <div class="sw-invite">
                      <span class="sw-avatar" data-size="invite" aria-hidden="true">
                        {inv.initials}
                      </span>
                      <div class="sw-invite-copy">
                        <span class="sw-invite-name">{inv.workspace}</span>
                        <span class="sw-invite-detail">{inv.detail}</span>
                      </div>
                      <div class="sw-invite-actions">
                        <Action
                          disabled={busy()}
                          busy={team.busy === "decline" && team.target === inv.id}
                          onClick={() => void handleInvitation(inv.id, false)}
                        >
                          {MENU_LABELS.decline}
                        </Action>
                        <Action
                          primary
                          disabled={busy()}
                          busy={team.busy === "join" && team.target === inv.id}
                          onClick={() => void handleInvitation(inv.id, true)}
                        >
                          {MENU_LABELS.join}
                        </Action>
                      </div>
                    </div>
                  )}
                </For>
              </div>
              <DropdownMenu.Separator class="sw-sep" />
            </Show>

            <div class="sw-caption">{MENU_LABELS.workspacesCaption}</div>

            <Show when={rows().length > 0}>
              <DropdownMenu.RadioGroup value={selectedId() ?? ""}>
                <For each={rows()}>
                  {row => {
                    const rowSwitching = () => switching() && team.target === row.id;
                    return (
                      <DropdownMenu.RadioItem
                        class="menu-item sw-workspace"
                        value={row.id}
                        disabled={busy()}
                        closeOnSelect={false}
                        onSelect={() => void handleSelectWorkspace(row.id)}
                      >
                        <span class="sw-avatar" data-active={row.active ? "true" : undefined} aria-hidden="true">
                          {row.initials}
                        </span>
                        <span class="sw-workspace-copy">
                          <span class="sw-workspace-name">{row.name}</span>
                          <span class="sw-workspace-sub">{rowSwitching() ? MENU_LABELS.switching : row.subtitle}</span>
                        </span>
                        <span class="sw-check" aria-hidden="true">
                          <Show when={rowSwitching()} fallback={<Show when={row.active}><Icon name="check" size={13} /></Show>}>
                            <GlyphSpinner box={12} cell={1.5} tone="current" decorative />
                          </Show>
                        </span>
                      </DropdownMenu.RadioItem>
                    );
                  }}
                </For>
              </DropdownMenu.RadioGroup>
            </Show>

            <Show when={note()}>
              {text => (
                <div class="sw-note" role="status">
                  <Show when={signedIn() && !team.loaded}>
                    <GlyphSpinner box={13} cell={1.5} decorative />
                  </Show>
                  <span>{text()}</span>
                </div>
              )}
            </Show>

            <Show when={menuError()}>
              {error => (
                <div class="sw-error" role="alert">
                  <span class="sw-error-text">{error()}</span>
                  <button type="button" class="sw-error-retry" disabled={busy()} onClick={handleRetry}>
                    {MENU_LABELS.retry}
                  </button>
                </div>
              )}
            </Show>

            <Show when={signedIn() && team.available}>
              <DropdownMenu.Item class="menu-item sw-action" disabled={busy()} onSelect={openCreate}>
                <Icon name="plus" size={14} />
                <span>{MENU_LABELS.createWorkspace}</span>
              </DropdownMenu.Item>
            </Show>

            <DropdownMenu.Separator class="sw-sep" />

            <Show when={canInvite() === true}>
              <DropdownMenu.Item class="menu-item sw-action" disabled={busy()} onSelect={handleInvite}>
                <Icon name="add-circle" size={14} />
                <span>{MENU_LABELS.invitePeople}</span>
              </DropdownMenu.Item>
            </Show>

            <DropdownMenu.Item class="menu-item sw-action" disabled={busy()} onSelect={handleSettings}>
              <Icon name="settings" size={14} />
              <span>{MENU_LABELS.settings}</span>
            </DropdownMenu.Item>

            <Show when={signedIn()}>
              <DropdownMenu.Separator class="sw-sep" />
              <DropdownMenu.Item
                class="menu-item sw-action"
                disabled={busy()}
                closeOnSelect={false}
                onSelect={() => void handleSignOut()}
              >
                <Show when={signingOut()} fallback={<Icon name="logout-2" size={14} />}>
                  <GlyphSpinner box={14} cell={1.5} tone="current" decorative />
                </Show>
                <span>{signingOut() ? MENU_LABELS.signingOut : MENU_LABELS.signOut}</span>
              </DropdownMenu.Item>
            </Show>
          </DropdownMenu.Content>
        </DropdownMenu.Portal>
      </DropdownMenu>

      <Show when={createOpen()}>
        <ConfirmDialog
          title={MENU_LABELS.createTitle}
          description={MENU_LABELS.createDescription}
          confirmLabel={MENU_LABELS.createConfirm}
          busy={team.busy === "create" || team.busy === "select"}
          disabled={!canSubmitWorkspaceName(newName(), !!team.busy)}
          onCancel={closeCreate}
          onConfirm={() => void submitCreate()}
        >
          <div class="sw-form">
            <label class="sw-field">
              <span>{MENU_LABELS.createFieldLabel}</span>
              <input
                class="field"
                type="text"
                placeholder={MENU_LABELS.createFieldPlaceholder}
                maxlength={MAX_WORKSPACE_NAME_LENGTH}
                autocomplete="organization"
                autofocus
                value={newName()}
                disabled={team.busy === "create" || team.busy === "select"}
                onInput={event => setNewName(event.currentTarget.value)}
                onKeyDown={event => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    void submitCreate();
                  }
                }}
              />
              <small>{MENU_LABELS.createFieldHint}</small>
            </label>
            <Show when={team.error}>
              {error => (
                <p class="sw-form-error" role="alert">
                  {error()}
                </p>
              )}
            </Show>
          </div>
        </ConfirmDialog>
      </Show>

      <Show when={inviteOpen()}>
        <InviteDialog onClose={() => setInviteOpen(false)} />
      </Show>
    </>
  );
}
