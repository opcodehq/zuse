// Who may read or write a team's cloud chat (crates/viewport/src/chat_sharing.rs). Replies are whole policies; a change
// sends the whole policy back against the revision it was read at.
export type Permission = "view" | "edit";
export interface Person { membershipId: string; displayName?: string | null; email?: string | null }
export interface Grant extends Person { permission: Permission }
export interface Sharing {
  workspaceId: string;
  revision: number;
  audience: "private" | "organization";
  permission: Permission;
  grants: Grant[];
  candidates?: Person[];
  canManage?: boolean;
  yourPermission?: Permission;
  workspaceName?: string | null;
  creator?: Person | null;
}
export interface Policy { audience: Sharing["audience"]; permission: Permission; grants: { membershipId: string; permission: Permission }[] }

export const WRITE_WARNING = "People with Write access can use your personal secrets and plugins on this computer.";
export const CHANGED_ELSEWHERE = "Sharing changed elsewhere. Showing the latest.";
export const WORKSPACE_CHANGED = "Workspace changed. Reopen Share to continue.";
export const UNREADABLE = "Could not read this chat's sharing settings.";
export const isConflict = (error: string) => error.includes("chat_sharing_revision_conflict");
export function sharingError(error: string) {
  if (error.includes("chat_sharing_forbidden")) return "Only the person who started this chat can change who has access.";
  if (error.includes("chat_sharing_member_invalid")) return "That person can't be added. They may have left the workspace.";
  return error;
}

export const accessLabel = (permission: Permission) => (permission === "edit" ? "Write" : "Read");
export const ACCESS_OPTIONS: { value: Permission; label: string; description: string }[] = [
  { value: "view", label: "Read", description: "Can read the chat." },
  { value: "edit", label: "Write", description: "Can also send messages." },
];
export const personName = (person: Person | null | undefined) => person?.displayName?.trim() || person?.email || "";
export const readSharing = (value: unknown, workspaceId: string): Sharing | string => {
  const data = value as Partial<Sharing> | null;
  if (data?.workspaceId !== workspaceId) return WORKSPACE_CHANGED;
  if (!Number.isInteger(data.revision) || typeof data.audience !== "string") return UNREADABLE;
  return { ...(data as Sharing), permission: data.permission === "edit" ? "edit" : "view", grants: Array.isArray(data.grants) ? data.grants : [], candidates: Array.isArray(data.candidates) ? data.candidates : [] };
};
export const policyOf = (data: Sharing): Policy => ({ audience: data.audience, permission: data.permission, grants: data.grants.map(row => ({ membershipId: row.membershipId, permission: row.permission === "edit" ? "edit" : "view" })) });
/** Adds a person, changes what they may do, or (with null) removes them. */
export function withGrant(policy: Policy, membershipId: string, permission: Permission | null): Policy {
  const known = policy.grants.some(row => row.membershipId === membershipId);
  const grants = permission === null ? policy.grants.filter(row => row.membershipId !== membershipId)
    : known ? policy.grants.map(row => (row.membershipId === membershipId ? { ...row, permission } : row)) : [...policy.grants, { membershipId, permission }];
  return { ...policy, grants };
}
/** Someone besides the creator can write. */
export const writeShared = (data: Sharing) => (data.audience === "organization" && data.permission === "edit") || data.grants.some(row => row.permission === "edit");
export function matchingPeople(data: Sharing, query: string): Person[] {
  const text = query.trim().toLowerCase();
  return text ? (data.candidates ?? []).filter(row => [row.displayName, row.email].some(value => value?.toLowerCase().includes(text))).slice(0, 6) : [];
}

function fnv(text: string) {
  let hash = 0xcbf29ce484222325n;
  for (const byte of new TextEncoder().encode(text)) hash = ((hash ^ BigInt(byte)) * 0x100000001b3n) & 0xffffffffffffffffn;
  return hash.toString(16).padStart(16, "0");
}
/** The update's fields. The same change to the same revision keeps its key, so repeating it is safe. */
export const sharingUpdate = (data: Sharing, policy: Policy) => ({
  ...policy, expectedRevision: data.revision, idempotencyKey: `chat-sharing:${data.workspaceId}:${data.revision}:${fnv(JSON.stringify(policy))}`,
});
export const chatLink = (chatId: string, workspaceId: string) => `zuse://open/chat/${encodeURIComponent(chatId)}?workspace=${encodeURIComponent(workspaceId)}`;

/** The note over a chat the signed-in member may only read. */
export function viewOnlyNote(sharing: unknown): string | null {
  const row = sharing as { shared?: boolean; canManage?: boolean; isCreator?: boolean; yourPermission?: string; creatorDisplayName?: string | null } | null | undefined;
  if (row?.shared !== true || row.yourPermission !== "view" || row.canManage || row.isCreator) return null;
  return `View only. ${row.creatorDisplayName?.trim() || "The creator"} shared this chat with you.`;
}
