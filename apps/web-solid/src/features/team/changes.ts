// Workspace changes a person confirms first, and the words around them (crates/viewport/src/workspace_team.rs, view.rs).
import { roleLabel, type Member } from "./model";

export const ROLES = ["member", "developer", "admin", "billing", "owner"] as const;
const DESCRIPTIONS: Record<string, string> = {
  owner: "Full control, including billing and ownership.",
  admin: "Manages members, connections and settings.",
  developer: "Runs chats and edits the machine setup and shared secrets.",
  billing: "Sees billing and usage. No access to chats.",
};
export const roleDescription = (role: string | null | undefined) => DESCRIPTIONS[role ?? ""] ?? "Creates and runs their own private chats.";
const article = (label: string) => (/^[AEIOU]/.test(label) ? "an" : "a");
/** "an Owner", "a Member". */
export const aRole = (role: string | null | undefined) => `${article(roleLabel(role))} ${roleLabel(role)}`;
export const plural = (count: number, one: string, many: string) => `${count} ${count === 1 ? one : many}`;

/** A member's display name, else their email. The server says "Member" when it has no name. */
export const memberName = (member: Pick<Member, "displayName" | "email"> | null | undefined) =>
  (member?.displayName?.trim() && member.displayName !== "Member" ? member.displayName : member?.email) || "Workspace member";

/** Roles this person may give: only owners make owners. */
export const assignableRoles = (actor: string | null | undefined) => ROLES.filter(role => role !== "owner" || actor === "owner");
/** Nobody changes themselves here (they leave instead), and only owners change owners. */
export const canEditMember = (actor: string | null | undefined, member: Member, me: string | null | undefined) =>
  member.id !== me && (actor === "owner" || (actor === "admin" && member.role !== "owner"));

/** A change waiting for the person to confirm it. */
export interface Confirmation {
  kind: "member" | "delete";
  title: string;
  message: string;
  /** What the change costs or affects, from the server's preview. */
  details: string[];
  action: string;
  destructive: boolean;
  /** Typed before the action unlocks. */
  typeToConfirm: string | null;
  success: string;
  body: Record<string, unknown>;
  /** The person is removing themselves. */
  leaving: boolean;
  /** Preview is still loading while the dialog is already open. */
  loading?: boolean;
}

export interface DeletionPreview {
  retainedResources?: number;
  hostedMachines?: number;
  nativeChats?: number;
  teammates?: number;
  pendingInvitations?: number;
  activeSubscription?: boolean;
  alreadyRequested?: boolean;
}

export const removal = (member: Member, name: string, workspace: string): Confirmation => ({
  kind: "member", title: `Remove ${name}?`,
  message: `${name} loses access to ${workspace} right away and their running work stops. You can invite them again later.`,
  details: [], action: "Remove member", destructive: true, typeToConfirm: null, success: `${name} was removed from ${workspace}.`,
  body: { membershipId: member.id, role: null }, leaving: false,
});
export const roleChange = (member: Member, name: string, role: string): Confirmation => ({
  kind: "member", title: `Make ${name} ${aRole(role)}?`,
  message: `${roleLabel(role)}s: ${roleDescription(role).toLowerCase()}`,
  details: [], action: "Change role", destructive: false, typeToConfirm: null, success: `${name} is now ${aRole(role)}.`,
  body: { membershipId: member.id, role }, leaving: false,
});
export const departure = (membershipId: string, workspace: string): Confirmation => ({
  kind: "member", title: `Leave ${workspace}?`,
  message: "You lose access right away and your running work here stops. An owner or admin can invite you back.",
  details: [], action: "Leave workspace", destructive: true, typeToConfirm: null, success: `You left ${workspace}.`,
  body: { membershipId, role: null }, leaving: true,
});
export function deletionDetails(preview: DeletionPreview | null): string[] {
  if (!preview) {
    return [
      "All workspace chats, cloud computers, automations, and shared data will be permanently deleted.",
      "All teammates will lose access and pending invitations will be cancelled. Personal accounts and personal AI subscriptions are not affected.",
      "The workspace subscription will be cancelled immediately. Billing history and any outstanding balance remain.",
    ];
  }
  const computers = preview.retainedResources ?? 0;
  const nativeChats = preview.nativeChats ?? 0;
  const teammates = preview.teammates ?? 0;
  const invites = preview.pendingInvitations ?? 0;
  const chatParts = [
    computers > 0 ? plural(computers, "cloud computer", "cloud computers") : null,
    nativeChats > 0 ? plural(nativeChats, "workspace chat", "workspace chats") : null,
  ].filter(Boolean);
  const chatLine = chatParts.length
    ? `${chatParts.join(" and ")} will be stopped and permanently deleted, along with automations and shared data.`
    : "All workspace chats, cloud computers, automations, and shared data will be permanently deleted.";
  const peopleParts = [
    teammates > 0 ? `${plural(teammates, "teammate", "teammates")} will lose access` : null,
    invites > 0 ? `${plural(invites, "pending invitation", "pending invitations")} will be cancelled` : null,
  ].filter(Boolean);
  const peopleLine = peopleParts.length
    ? `${peopleParts.join(" and ")}. Their personal accounts and personal AI subscriptions are not affected.`
    : "Teammates' personal accounts and personal AI subscriptions are not affected.";
  const billingLine = preview.activeSubscription
    ? "Your active workspace subscription will be cancelled immediately. Billing history and any outstanding balance remain."
    : "Any workspace subscription will be cancelled immediately. Billing history and any outstanding balance remain.";
  return [chatLine, peopleLine, billingLine];
}

export function deletion(
  organizationId: string,
  workspace: string,
  preview: DeletionPreview | null,
  idempotencyKey: string,
  loading = false,
): Confirmation {
  return {
    kind: "delete",
    title: `Delete ${workspace}?`,
    message: "This action cannot be undone. Review what will happen before confirming.",
    details: deletionDetails(preview),
    action: "Delete workspace",
    destructive: true,
    typeToConfirm: workspace,
    success: `${workspace} is being deleted.`,
    body: { idempotencyKey, reason: "Requested from workspace settings", confirmWorkspaceId: organizationId },
    leaving: false,
    loading,
  };
}
export const confirmed = (change: Confirmation, typed: string) => change.typeToConfirm === null || typed.trim() === change.typeToConfirm.trim();

export interface SeatPreview {
  seatBilling?: unknown; billableMembers?: number; amountDueCents?: number; currency?: string;
  agreement?: { priceMicros?: number; seatPriceMicros?: number; interval?: string } | null;
}
/** The billing lines of a member change; none when seats aren't billed. */
export function billingDetails(preview: SeatPreview): string[] {
  if (preview.seatBilling !== true) return [];
  const details = [`Billable members after this change: ${preview.billableMembers ?? 0}`];
  if (typeof preview.amountDueCents === "number") details.push(`Due now: $${(preview.amountDueCents / 100).toFixed(2)} ${(preview.currency ?? "usd").toUpperCase()}`);
  const base = preview.agreement?.priceMicros, seat = preview.agreement?.seatPriceMicros;
  if (typeof base === "number" && typeof seat === "number" && typeof preview.billableMembers === "number") {
    details.push(`New recurring total: $${((base + seat * preview.billableMembers) / 1_000_000).toFixed(2)}/${preview.agreement?.interval ?? "month"}`);
  }
  return details;
}

export const CHAT_SHARING = [
  { value: "private", label: "Private", detail: "Only the person who starts a chat sees it until they share it." },
  { value: "workspace-view", label: "Workspace can read", detail: "Everyone who can run chats can read new chats. Only the creator can write or change sharing." },
] as const;

/** Words for a failure the person can act on, in place of transport text. */
export function friendly(error: string): string {
  const lower = error.toLowerCase();
  if (lower.includes("reconnecting") || lower.includes("not connected")) return "Can't reach your workspace right now. Check your connection, then try again.";
  if (lower.includes("cloud service is unavailable")) return "Zuse Cloud didn't answer. Try again in a moment.";
  if (lower.includes("invalid_invitation_email")) return "That doesn't look like an email address.";
  return error.trim();
}

/** Up to two initials, from the first two words or the first two letters. */
export function initials(name: string): string {
  const words = name.split(/[\s@._-]+/).filter(Boolean);
  if (!words.length) return "?";
  return (words.length === 1 ? [...words[0]!].slice(0, 2).join("") : [...words[0]!][0]! + [...words[1]!][0]!).toUpperCase();
}
const HUES = [92, 150, 192, 36, 262, 330];
/** The desktop's stable hue for an id (FNV-1a over its bytes). */
export function hue(seed: string): number {
  let hash = 2166136261;
  for (const byte of new TextEncoder().encode(seed)) hash = Math.imul(hash ^ byte, 16777619) >>> 0;
  return HUES[hash % HUES.length]!;
}
