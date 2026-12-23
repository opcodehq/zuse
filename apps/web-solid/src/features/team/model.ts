// Workspace rules shared by onboarding, the account menu and Settings → Workspace.
// Mirrors crates/viewport/src/workspace_team*, with no components or requests.

/** The legacy personal workspace's id in workspace lists (docs/adr/0001). */
export const LEGACY_PERSONAL = "personal";
export type Role = "owner" | "admin" | "developer" | "billing" | "member";

export interface WorkspaceRow { id: string; name?: string | null; role?: string | null; legacy?: boolean; billingRequired?: boolean; /** This session has to sign in through the workspace's identity provider. */ ssoRequired?: boolean }
export interface Member { id: string; userId?: string; displayName?: string | null; email?: string | null; role: string; status?: string | null }
export interface SentInvitation { id: string; email: string; role?: string | null; state?: string | null; expiresAt?: string | null }
export interface ReceivedInvitation { id: string; workspaceName?: string | null; inviterName?: string | null; role?: string | null; expiresAt?: string | null }
export type NewChatSharing = "private" | "workspace-view";
export interface WorkspaceDefaults { newChatSharing: string; revision: number; available?: boolean }
export interface Team {
  role: string; members?: Member[]; invitations?: SentInvitation[]; billingRequired?: boolean;
  /** The signed-in person's own membership. */
  membershipId?: string | null;
  /** Names only, for billing members, who can't read the roster. */
  billingMembers?: { id: string; displayName?: string | null }[];
  defaults?: WorkspaceDefaults | null;
}

export const isLegacyPersonal = (row: WorkspaceRow) => row.legacy === true || row.id === LEGACY_PERSONAL;
export const canManage = (role: string | null | undefined) => role === "owner" || role === "admin";
export const canBill = (role: string | null | undefined) => canManage(role) || role === "billing";
/** Billing members see billing only; everyone else can run chats. */
export const canRun = (role: string | null | undefined) => role !== "billing";

const ROLES: Record<Role, string> = { owner: "Owner", admin: "Admin", developer: "Developer", billing: "Billing", member: "Member" };
export const roleLabel = (role: string | null | undefined) => ROLES[role as Role] ?? "Member";

/** "Expires in 3 days"; nothing once it has lapsed or when the server didn't say. */
export function expiryLabel(value: string | null | undefined, now = Date.now()): string | null {
  const at = value ? Date.parse(value) : NaN;
  if (!Number.isFinite(at) || at <= now) return null;
  const hours = Math.floor((at - now) / 3_600_000);
  if (hours < 24) return "Expires today";
  const days = Math.ceil(hours / 24);
  return days === 1 ? "Expires tomorrow" : `Expires in ${days} days`;
}

const SEPARATOR = /[,;\s<>]/;
/** A plausible email address: one `@`, something before it and a dotted domain. */
export function validEmail(email: string): boolean {
  const parts = email.split("@");
  if (parts.length !== 2 || email.length > 254 || /\s/.test(email)) return false;
  const [local, domain] = parts as [string, string];
  return !!local && domain.includes(".") && !domain.startsWith(".") && !domain.endsWith(".");
}
/** Moves finished addresses into chips and returns what is still being typed. With `all`, the last one counts too. */
export function absorbEmails(chips: readonly string[], text: string, all: boolean): { chips: string[]; rest: string } {
  const parts = text.split(SEPARATOR);
  const rest = all ? "" : (parts.pop() ?? "");
  const next = [...chips];
  for (const part of parts) {
    const email = part.trim().replace(/^["']+|["']+$/g, "");
    if (email && !next.some(chip => chip.toLowerCase() === email.toLowerCase())) next.push(email);
  }
  return { chips: next, rest };
}

/**
 * The workspace a new browser session opens in. The controller starts every session with none selected: prefer the one
 * this browser used last, then the first team workspace. Null means there is nothing to select (or only legacy data).
 */
export function initialWorkspace(rows: readonly WorkspaceRow[], remembered: string | null): string | null {
  if (remembered && rows.some(row => row.id === remembered)) return remembered === LEGACY_PERSONAL ? null : remembered;
  return rows.find(row => !isLegacyPersonal(row))?.id ?? null;
}
