// Managing a workspace: rename, members, invitations, defaults and deletion. One change runs at a time (`team.busy`).
import { M } from "@/core/methods";
import { newId, owner, ownerKey } from "@/features/plugins-cloud/account";
import { createEffect, createRoot, createStore } from "solid-js";
import { billingDetails, deletion, type Confirmation, type DeletionPreview, type SeatPreview } from "./changes";
import type { NewChatSharing, WorkspaceDefaults } from "./model";
import { begin, call, changeTeam, currentWorkspaceName, leftWorkspace, loadTeam, loadWorkspaceList, setTeam, settle, team } from "./state";

const initial = () => ({ confirm: null as Confirmation | null, deletion: null as string | null });
const [manage, setManage] = createStore(initial());
export { manage };
/** Kept until the server accepts, so retrying a change whose answer was lost never asks for a second one. */
let renameKey: { intent: string; key: string } | null = null;
let deleteKey: string | null = null;
/** Binds each deletion preview reply to the exact dialog opening that requested it. */
let previewToken = 0;

createRoot(() => {
  createEffect(() => ownerKey(owner()), () => { renameKey = null; deleteKey = null; previewToken++; setManage(draft => { Object.assign(draft, initial()); }); });
});

const open = (confirm: Confirmation | null) => setManage(draft => { draft.confirm = confirm; });
export const cancelChange = () => { if (!team.busy) { previewToken++; open(null); setTeam(draft => { draft.error = null; }); } };

export async function renameWorkspace(name: string): Promise<boolean> {
  const who = owner();
  const value = name.trim(), expectedName = currentWorkspaceName();
  if (!who?.organizationId || team.busy || !value || value === expectedName) return false;
  const intent = `${expectedName}\n${value}`;
  if (renameKey?.intent !== intent) renameKey = { intent, key: `workspace-rename:${newId()}` };
  begin("rename");
  const result = await call<{ workspace?: { name?: string } }>(M.CLOUD_WORKSPACE_NAME_UPDATE, { name: value, expectedName, idempotencyKey: renameKey.key, reason: "Renamed in workspace settings" }, who);
  if (!result) return false;
  if ("error" in result) { settle({ error: result.error }); return false; }
  renameKey = null;
  const saved = result.value?.workspace?.name || value;
  settle({ notice: "Workspace renamed.", rows: team.rows.map(row => (row.id === who.organizationId ? { ...row, name: saved } : row)) });
  void loadWorkspaceList();
  return true;
}

/** Asks what a member change costs, then opens its confirmation. */
export async function previewChange(change: Confirmation): Promise<void> {
  const who = owner();
  if (!who?.organizationId || team.busy) return;
  begin("preview", String(change.body.membershipId));
  // A preview is asked for without the terms of the one before it.
  const body = { ...change.body };
  delete body.expectedPreview;
  const result = await call<{ preview?: SeatPreview; previewFingerprint?: string }>(M.CLOUD_WORKSPACE_MEMBER_UPDATE, { ...body, previewOnly: true }, who);
  if (!result) return;
  const preview = "value" in result ? result.value?.preview : null;
  if ("error" in result) { settle({ error: result.error }); return open(null); }
  if (typeof preview?.seatBilling !== "boolean") { settle({ error: "Couldn't check what this change costs. Refresh and try again." }); return open(null); }
  settle();
  const fingerprint = result.value.previewFingerprint;
  open({ ...change, details: billingDetails(preview), body: fingerprint ? { ...body, expectedPreview: fingerprint } : body });
}

/** Opens the deletion confirmation dialog immediately and loads the workspace impact summary. */
export async function previewDeletion(): Promise<void> {
  const who = owner();
  if (!who?.organizationId || team.busy) return;
  const workspace = currentWorkspaceName();
  deleteKey ??= `workspace-delete:${newId()}`;
  const key = deleteKey;
  const token = ++previewToken;
  setTeam(draft => { draft.error = null; });
  // Open immediately so clicking Delete always gives instant feedback.
  open(deletion(who.organizationId, workspace, null, key, true));
  const result = await call<{ preview?: DeletionPreview }>(
    M.CLOUD_WORKSPACE_DELETION_REQUEST,
    { previewOnly: true, idempotencyKey: `workspace-delete-preview:${newId()}`, reason: "Review deletion from workspace settings" },
    who,
  );
  // Ignore if the user closed/reopened the dialog or switched workspace while preview loaded.
  if (!result || token !== previewToken || manage.confirm?.kind !== "delete") return;
  if ("error" in result) {
    open(deletion(who.organizationId, workspace, null, key, false));
    setTeam(draft => { draft.error = result.error; });
    return;
  }
  const preview = result.value?.preview ?? null;
  if (preview?.alreadyRequested) {
    open(null);
    deleteKey = null;
    await leftWorkspace(who.organizationId, `${workspace} is already being deleted.`);
    return;
  }
  open(deletion(who.organizationId, workspace, preview, key, false));
}

export async function confirmChange(): Promise<void> {
  const who = owner();
  const change = manage.confirm && { ...manage.confirm, body: { ...manage.confirm.body } };
  if (!who?.organizationId || !change || team.busy || change.loading) return;
  begin(change.kind === "delete" ? "delete" : "member");
  const result = await call<unknown>(change.kind === "delete" ? M.CLOUD_WORKSPACE_DELETION_REQUEST : M.CLOUD_WORKSPACE_MEMBER_UPDATE, change.body, who);
  // The connection dropped: whether it landed is unknown, so the dialog closes and the roster reloads.
  if (!result) { if (ownerKey(owner()) === ownerKey(who)) open(null); return; }
  if ("error" in result) {
    settle({ error: result.error });
    if (change.kind !== "member" || !result.error.toLowerCase().includes("billing preview changed")) return;
    await Promise.resolve();
    await previewChange(change);
    if (manage.confirm) setTeam(draft => { draft.error ??= "The price changed. Review the new terms before confirming."; });
    return;
  }
  open(null);
  if (change.kind === "delete") {
    deleteKey = null;
    return leftWorkspace(who.organizationId, change.success);
  }
  if (change.leaving) return leftWorkspace(who.organizationId, change.success);
  settle({ notice: change.success });
  void loadTeam();
}

/** Where a requested deletion stands. Reading it is optional, so a failure says nothing. */
export async function loadDeletion(): Promise<void> {
  const who = owner();
  if (!who?.organizationId) return;
  const result = await call<{ deletion?: { state?: string } | null }>(M.CLOUD_WORKSPACE_DELETION, {}, who);
  if (result && "value" in result) setManage(draft => { draft.deletion = result.value?.deletion?.state?.replaceAll("_", " ") ?? null; });
}

export const resendInvitation = (id: string, email: string) => changeTeam("invitation", M.CLOUD_WORKSPACE_INVITE_RESEND, { invitationId: id }, `Sent the invitation to ${email} again.`, id);
export const cancelInvitation = (id: string, email: string) => changeTeam("invitation", M.CLOUD_WORKSPACE_INVITE_REVOKE, { invitationId: id }, `Cancelled the invitation to ${email}.`, id);

export async function setNewChatSharing(newChatSharing: NewChatSharing): Promise<void> {
  const who = owner();
  const saved = team.team?.defaults;
  if (!who?.organizationId || !saved || team.busy || saved.newChatSharing === newChatSharing) return;
  begin("defaults");
  const result = await call<WorkspaceDefaults>(M.CLOUD_WORKSPACE_DEFAULTS_UPDATE, { newChatSharing, expectedRevision: saved.revision }, who);
  if (!result) return;
  if ("error" in result) {
    settle({ error: result.error });
    // Someone else may have changed it: show what is saved now, so trying again can work.
    return loadTeam(true);
  }
  settle();
  if (typeof result.value?.newChatSharing === "string") setTeam(draft => { if (draft.team) draft.team.defaults = result.value; });
}
