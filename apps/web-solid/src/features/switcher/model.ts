// Pure rules for the sidebar workspace switcher (crates/viewport/src/workspace_team/switcher.rs, incoming.rs).
import { initials } from "../team/changes";
import { expiryLabel, isLegacyPersonal, roleLabel, type ReceivedInvitation, type WorkspaceRow } from "../team/model";

export interface SwitcherWorkspaceRow extends WorkspaceRow {
  memberCount?: number | null;
}

export interface SwitcherAccount {
  id?: string | null;
  name?: string | null;
  email?: string | null;
}

export interface AccountHeader {
  identity: string;
  email: string | null;
  initials: string;
}

export interface WorkspaceChoice {
  id: string;
  name: string;
  initials: string;
  subtitle: string;
  active: boolean;
  legacy: boolean;
}

export interface InvitationChoice {
  id: string;
  workspace: string;
  initials: string;
  inviter: string;
  role: string;
  detail: string;
  expires: string | null;
}

export const MENU_LABELS = {
  workspacesCaption: "Workspaces",
  createWorkspace: "Create workspace",
  invitePeople: "Invite people",
  settings: "Workspace settings",
  signOut: "Sign out",
  signingOut: "Signing out…",
  join: "Join",
  decline: "Decline",
  retry: "Retry",
  switching: "Switching…",
  createTitle: "Create a workspace",
  createDescription: "A workspace holds your team's repositories, agents and billing. You'll invite people next.",
  createFieldLabel: "Workspace name",
  createFieldPlaceholder: "Acme Inc.",
  createFieldHint: "Usually your company or team. You can rename it later.",
  createConfirm: "Create workspace",
} as const;

export const MAX_WORKSPACE_NAME_LENGTH = 64;

/** Monogram initials for a workspace or person label. */
export function workspaceInitial(name: string): string {
  return initials(name.trim() || "Workspace");
}

/** Signed-in identity for the top of the menu; hides email when it is already the primary line. */
export function accountHeader(account: SwitcherAccount | null | undefined): AccountHeader | null {
  const name = account?.name?.trim() || "";
  const email = account?.email?.trim() || "";
  const identity = name || email;
  if (!identity) return null;
  return {
    identity,
    email: email && email !== identity ? email : null,
    initials: initials(identity),
  };
}

/** The role and member-count line under a workspace in the switcher list. */
export function workspaceSubtitle(row: SwitcherWorkspaceRow): string {
  const role = roleLabel(row.role);
  if (typeof row.memberCount === "number" && Number.isFinite(row.memberCount) && row.memberCount >= 0) {
    return row.memberCount > 1 ? `${Math.floor(row.memberCount)} members · ${role}` : `Just you · ${role}`;
  }
  if (isLegacyPersonal(row)) return "Personal · Owner";
  return role;
}

/** Keeps the legacy personal space first when present, then team workspaces in server order. */
export function orderWorkspaces<T extends WorkspaceRow>(rows: readonly T[]): T[] {
  const seen = new Set<string>();
  const legacy: T[] = [];
  const teams: T[] = [];
  for (const row of rows) {
    const id = row.id?.trim();
    if (!id || seen.has(id)) continue;
    seen.add(id);
    if (isLegacyPersonal(row)) legacy.push(row);
    else teams.push(row);
  }
  return [...legacy, ...teams];
}

/** Ordered workspace rows ready for the menu, with active check state and role subtitle. */
export function workspaceRows(
  rows: readonly SwitcherWorkspaceRow[],
  selected: string | null,
  nameOf: (row: WorkspaceRow) => string,
): WorkspaceChoice[] {
  return orderWorkspaces(rows).map(row => {
    const name = nameOf(row).trim() || "Workspace";
    return {
      id: row.id,
      name,
      initials: workspaceInitial(name),
      subtitle: workspaceSubtitle(row),
      active: selected === row.id,
      legacy: isLegacyPersonal(row),
    };
  });
}

/** Pending invitations into other people's workspaces, formatted for the compact switcher menu. */
export function invitationRows(invitations: readonly ReceivedInvitation[], now = Date.now()): InvitationChoice[] {
  const seen = new Set<string>();
  const result: InvitationChoice[] = [];
  for (const row of invitations) {
    const id = row.id?.trim();
    if (!id || seen.has(id)) continue;
    seen.add(id);
    const workspace = row.workspaceName?.trim() || "Workspace";
    const inviter = row.inviterName?.trim() || "a workspace admin";
    result.push({
      id: row.id,
      workspace,
      initials: workspaceInitial(workspace),
      inviter,
      role: roleLabel(row.role),
      detail: `From ${inviter}`,
      expires: expiryLabel(row.expiresAt, now),
    });
  }
  return result;
}

/** Tooltip and accessible label for the sidebar footer trigger. */
export function triggerLabel(name: string, waitingCount: number, switching = false): string {
  const label = name.trim() || "Workspace";
  if (switching) return `${label} · Switching workspace…`;
  if (waitingCount <= 0) return `${label} · Switch workspace`;
  if (waitingCount === 1) return `${label} · 1 invitation waiting`;
  return `${label} · ${waitingCount} invitations waiting`;
}

/** Caption above pending invitations in the switcher menu. */
export function invitationsHeading(count: number): string {
  return count === 1 ? "Invitation" : `${count} invitations`;
}

/** Empty, loading or signed-out copy in place of workspace choices. */
export function workspacesNote(options: { signedIn: boolean; loaded: boolean; count: number }): string | null {
  if (!options.signedIn) return "Sign in to create or join a workspace.";
  if (options.count === 0 && !options.loaded) return "Loading workspaces…";
  if (options.count === 0) return "No workspaces yet. Create one to get started.";
  return null;
}

/** Whether the create-workspace dialog can submit the typed name. */
export function canSubmitWorkspaceName(name: string, busy: boolean): boolean {
  const trimmed = name.trim();
  return !busy && trimmed.length > 0 && trimmed.length <= MAX_WORKSPACE_NAME_LENGTH;
}
