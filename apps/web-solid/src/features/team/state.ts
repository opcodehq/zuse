// The signed-in person's workspaces: list, switch, create, join and invite. Every reply is fenced to the owner that asked.
import { hostedBrowser } from "@/core/auth";
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { keepTeam, savedTeam } from "@/core/saved-start";
import { setState } from "@/core/store";
import { bound, boundReply, errorText, newId, owner, ownerKey, user, type Owner } from "@/features/plugins-cloud/account";
import { createEffect, createRoot, createStore } from "solid-js";
import {
  absorbEmails, canBill, canManage, initialWorkspace, isLegacyPersonal, LEGACY_PERSONAL, validEmail,
  type ReceivedInvitation, type Team, type WorkspaceRow,
} from "./model";
import { friendly } from "./changes";

export type InviteOutcome = { email: string; state: "sent" | "already-invited" | "already-member" | "failed"; message?: string };
export type TeamAction = "create" | "select" | "join" | "decline" | "invite" | "rename" | "member" | "defaults" | "preview" | "delete" | "invitation";
interface TeamState {
  /** The account `rows` and `invitations` belong to. They survive switching workspaces. */
  account: string | null;
  rows: WorkspaceRow[];
  loaded: boolean;
  /** False once the server reports team workspaces are turned off. */
  available: boolean;
  invitations: ReceivedInvitation[];
  invitationsLoaded: boolean;
  team: Team | null;
  teamLoading: boolean;
  busy: TeamAction | null;
  /** The invitation, member or workspace the action is on. */
  target: string | null;
  error: string | null;
  notice: string | null;
  /** The workspace just created or joined, shown on the steps that follow. */
  welcome: { id: string; name: string; joined: boolean; role: string; inviter: string | null } | null;
  chips: string[];
  results: InviteOutcome[];
}
const initial = (): TeamState => ({
  account: null, rows: [], loaded: false, available: true, invitations: [], invitationsLoaded: false, team: null, teamLoading: false,
  busy: null, target: null, error: null, notice: null, welcome: null, chips: [], results: [],
});
const [team, setTeam] = createStore<TeamState>(initial());
export { setTeam, team };

const UNAVAILABLE = "Team workspaces aren't available on this server yet.";
let generation = 0;
let autoSelected: string | null = null;

const rememberKey = (account: string) => `zuse.web.workspace:${account}`;
function remembered(account: string) { try { return localStorage.getItem(rememberKey(account)); } catch { return null; } }
function remember(account: string, id: string) { try { localStorage.setItem(rememberKey(account), id); } catch { /* The next session picks the first workspace. */ } }

createRoot(() => {
  createEffect(() => ownerKey(owner()), () => {
    generation++;
    const who = owner();
    if (!who) { autoSelected = null; setTeam(draft => { Object.assign(draft, initial()); }); return; }
    const same = team.account === who.accountId;
    const alreadyLoaded = same && team.loaded;
    setTeam(draft => {
      if (!same) Object.assign(draft, initial(), { account: who.accountId, rows: hostedBrowser() ? structuredClone(savedTeam(who.accountId)) : [] });
      // A new workspace has its own roster and drafts; the list and invitations are the account's.
      else Object.assign(draft, { team: null, teamLoading: false, busy: null, target: null, error: null, chips: [], results: [] });
    });
    if (alreadyLoaded) {
      if (who.organizationId) void loadTeam();
    } else {
      void loadWorkspaceList();
      void loadInvitations();
    }
  });
});
onConnected(() => {
  generation++;
  setTeam(draft => { Object.assign(draft, { busy: null, target: null, teamLoading: false }); });
  if (owner()) { void loadWorkspaceList(); void loadInvitations(); }
});

const FOCUS_REFRESH_COOLDOWN_MS = 20_000;
let lastWorkspaceFocusRefresh = 0;
function refreshWorkspacesOnFocus() {
  if (typeof document !== "undefined" && document.visibilityState !== "visible") return;
  const who = owner();
  if (!who || team.busy) return;
  const now = Date.now();
  if (now - lastWorkspaceFocusRefresh < FOCUS_REFRESH_COOLDOWN_MS) return;
  lastWorkspaceFocusRefresh = now;
  void loadWorkspaceList();
  void loadInvitations();
  if (who.organizationId) void loadTeam(true);
}
if (typeof window !== "undefined") {
  document.addEventListener("visibilitychange", refreshWorkspacesOnFocus);
  window.addEventListener("focus", refreshWorkspacesOnFocus);
}

/** One account-bound request. Null means the account, workspace or connection changed before it answered. */
export async function call<T>(method: string, params: Record<string, unknown>, who: Owner): Promise<{ value: T } | { error: string } | null> {
  const mine = generation;
  try {
    const reply = await rpc.call<unknown>(method, bound(who, params));
    if (mine !== generation) return null;
    if (!boundReply(reply, who)) return { error: "Your workspace changed. Refresh to continue." };
    return { value: reply.data as T };
  } catch (error) {
    return mine === generation ? { error: friendly(errorText(error)) } : null;
  }
}

// Reading ------------------------------------------------------------------------------------------------------------

export const selectedId = () => { const who = owner(); return who ? (who.organizationId ?? (team.rows.some(isLegacyPersonal) ? LEGACY_PERSONAL : null)) : null; };
export const selectedRow = () => team.rows.find(row => row.id === selectedId()) ?? null;
/** The legacy personal workspace has no name of its own; it reads as the account's name. */
export const workspaceName = (row: WorkspaceRow) => row.name || (isLegacyPersonal(row) ? user()?.name || user()?.email || "Personal" : "Workspace");
export const currentWorkspaceName = () => { const row = selectedRow(); return row ? workspaceName(row) : team.welcome?.id === selectedId() ? team.welcome!.name : "Workspace"; };
export const role = () => team.team?.role ?? selectedRow()?.role ?? null;
const inLegacy = () => !owner()?.organizationId && team.rows.some(isLegacyPersonal);
/** A workspace is selected, or the account already belongs to at least one workspace: either way nothing to name. */
export const hasWorkspace = () => !!owner()?.organizationId || team.rows.length > 0 || !team.available;
/** Null until the person's role is known. */
export const canInvite = (): boolean | null => (!team.available || inLegacy() ? false : role() === null ? null : canManage(role()));
export const canPay = (): boolean | null => (!team.available || inLegacy() ? true : role() === null ? null : canBill(role()));
export const teamReady = () => team.loaded && team.invitationsLoaded && team.busy !== "select";
export const hasInvitedAnyone = () => (team.team?.members?.length ?? 0) > 1 || (team.team?.invitations?.length ?? 0) > 0;

export async function loadWorkspaceList() {
  const who = owner();
  if (!who) return;
  const result = await call<{ workspaces?: WorkspaceRow[]; available?: boolean }>(M.CLOUD_WORKSPACE_LIST, { includePersonal: true }, who);
  if (!result) return;
  if ("error" in result) {
    const off = result.error === UNAVAILABLE;
    return setTeam(draft => { Object.assign(draft, { loaded: true, available: !off, error: off ? null : result.error }); });
  }
  const rows = result.value?.workspaces;
  if (!Array.isArray(rows)) return setTeam(draft => { Object.assign(draft, { loaded: true, error: "Couldn't read your workspaces." }); });
  const next = who.organizationId || !hostedBrowser() || autoSelected === who.accountId ? null : initialWorkspace(rows, remembered(who.accountId));
  if (hostedBrowser()) keepTeam(who.accountId, structuredClone(rows));
  setTeam(draft => { Object.assign(draft, { rows, available: (result.value.available ?? true) || rows.length > 0, loaded: !next }); });
  if (next) {
    autoSelected = who.accountId;
    await selectWorkspace(next);
    setTeam(draft => { draft.loaded = true; });
  } else if (who.organizationId) void loadTeam();
}

export async function loadInvitations() {
  const who = owner();
  if (!who) return;
  const result = await call<{ invitations?: ReceivedInvitation[] }>(M.CLOUD_WORKSPACE_INVITATIONS_RECEIVED, {}, who);
  if (!result) return;
  // A failed check never blocks naming a workspace.
  setTeam(draft => {
    draft.invitationsLoaded = true;
    if ("value" in result && Array.isArray(result.value?.invitations)) draft.invitations = result.value.invitations;
  });
}

let teamStale = false;
/** Reads the roster and settings. A quiet read (the page's refresh) keeps what is shown when it fails. */
export async function loadTeam(quiet = false) {
  const who = owner();
  if (!who?.organizationId) return;
  // A change landed while a read was under way: that read may be older than the change.
  if (team.teamLoading) { teamStale = true; return; }
  teamStale = false;
  setTeam(draft => { draft.teamLoading = true; });
  const result = await call<Team>(M.CLOUD_WORKSPACE_TEAM, {}, who);
  if (!result) return;
  setTeam(draft => {
    draft.teamLoading = false;
    if ("error" in result) { if (!quiet || !draft.team) draft.error = result.error; }
    else if (typeof result.value?.role !== "string") draft.error = "Couldn't read this workspace's settings.";
    else {
      const saved = draft.team?.defaults;
      draft.team = result.value;
      if (saved && (result.value.defaults?.revision ?? 0) < saved.revision) draft.team.defaults = saved;
    }
  });
  if (!teamStale) return;
  await Promise.resolve();
  return loadTeam(quiet);
}

// Changing -----------------------------------------------------------------------------------------------------------

export const begin = (busy: TeamAction, target: string | null = null) => setTeam(draft => { Object.assign(draft, { busy, target, error: null, notice: null }); });
export const settle = (change: Partial<TeamState> = {}) => setTeam(draft => { Object.assign(draft, { busy: null, target: null }, change); });

/** Switches workspace. The account status stream then reports it and every owner-bound view reloads. */
export async function selectWorkspace(id: string): Promise<boolean> {
  const who = owner();
  if (!who || team.busy) return false;
  if (id === selectedId()) return true;
  begin("select", id);
  try {
    const status = await rpc.call<Record<string, unknown> | null>(M.SELECT_ORG, { organizationId: id });
    remember(who.accountId, id);
    if (status && typeof status === "object") {
      setState(draft => { draft["account"] = { ...(draft["account"] as Record<string, unknown> | null), ...status }; });
    }
    settle();
    return true;
  } catch (error) {
    settle({ error: errorText(error, "Couldn't open this workspace. Try again.") });
    return false;
  }
}

let createKey: { name: string; key: string } | null = null;
/** Creates and opens a workspace. The key is kept until it succeeds, so a retry never makes two. */
export async function createWorkspace(name: string): Promise<boolean> {
  const who = owner();
  const value = name.trim();
  if (!who || team.busy || !value) return false;
  if (value.length > 64) { setTeam(draft => { draft.error = "Use a name of 64 characters or fewer."; }); return false; }
  if (createKey?.name !== value) createKey = { name: value, key: newId() };
  begin("create");
  const result = await call<{ workspace?: WorkspaceRow }>(M.CLOUD_WORKSPACE_CREATE, { name: value, idempotencyKey: createKey.key }, who);
  if (!result) return false;
  if ("error" in result) { settle({ error: result.error }); return false; }
  createKey = null;
  return arrive(result.value?.workspace, null);
}

async function arrive(workspace: WorkspaceRow | undefined, invitation: ReceivedInvitation | null) {
  if (!workspace?.id) { settle({ error: "Refresh your workspaces and select the new one." }); return false; }
  settle({
    rows: team.rows.some(row => row.id === workspace.id) ? team.rows : [...team.rows, workspace],
    welcome: {
      id: workspace.id, name: workspace.name || "Workspace", joined: !!invitation,
      role: workspace.role ?? invitation?.role ?? (invitation ? "member" : "owner"), inviter: invitation?.inviterName ?? null,
    },
  });
  await Promise.resolve();
  return selectWorkspace(workspace.id);
}

export async function respondToInvitation(id: string, join: boolean): Promise<boolean> {
  const who = owner();
  if (!who || team.busy) return false;
  const found = team.invitations.find(invitation => invitation.id === id);
  const row = found && { ...found };
  const name = row?.workspaceName || "this workspace";
  begin(join ? "join" : "decline", id);
  const result = await call<{ workspace?: WorkspaceRow }>(join ? M.CLOUD_WORKSPACE_INVITATION_ACCEPT : M.CLOUD_WORKSPACE_INVITATION_DECLINE, { invitationId: id }, who);
  if (!result) return false;
  const rest = team.invitations.filter(invitation => invitation.id !== id);
  if ("error" in result) {
    const text = result.error.toLowerCase();
    if (text.includes("no longer available") || text.includes("not found")) settle({ invitations: rest, error: `The invitation to ${name} has expired or was withdrawn. Ask ${row?.inviterName || "the person who invited you"} to send a new one.` });
    else if (text.includes("seat") && text.includes("payment")) settle({ error: `Your seat in ${name} is waiting on the owner's payment. Try again once it's paid.` });
    else settle({ error: `Couldn't ${join ? "join" : "decline the invitation to"} ${name}. ${result.error}` });
    return false;
  }
  setTeam(draft => { draft.invitations = rest; });
  if (!join) { settle({ notice: row?.workspaceName ? `Declined the invitation to ${name}.` : "Invitation declined." }); return true; }
  return arrive(result.value?.workspace, row ?? { id });
}

// Inviting -----------------------------------------------------------------------------------------------------------

/** Text typed or pasted into the invite field; returns what stays in it. */
export function typeInvite(text: string, all = false): string {
  const next = absorbEmails(team.chips, text, all);
  if (next.chips.length !== team.chips.length) setTeam(draft => { draft.chips = next.chips; });
  return next.rest;
}
export const removeChip = (email: string) => setTeam(draft => { draft.chips = draft.chips.filter(chip => chip !== email); });
export const inviteMore = () => setTeam(draft => { draft.results = []; });

/** Sends one invitation per address, in turn. People already here are answered without asking the server. */
export async function sendInvitations(typed = ""): Promise<boolean> {
  const who = owner();
  if (!who?.organizationId || team.busy) return false;
  const chips = absorbEmails(team.chips, typed, true).chips;
  if (!chips.length || chips.some(chip => !validEmail(chip))) { setTeam(draft => { draft.chips = chips; }); return false; }
  const members = new Set((team.team?.members ?? []).filter(member => !member.status || member.status === "active").map(member => member.email?.toLowerCase()));
  setTeam(draft => { draft.chips = []; });
  return deliver(who, chips, members);
}

/** Invites one lapsed address again, leaving whatever is in the composer alone. */
export async function inviteAgain(email: string): Promise<boolean> {
  const who = owner();
  return !!who?.organizationId && !team.busy && deliver(who, [email], new Set());
}

async function deliver(who: Owner, emails: readonly string[], members: ReadonlySet<string | undefined>): Promise<boolean> {
  begin("invite");
  setTeam(draft => { draft.results = []; });
  for (let index = 0; index < emails.length; index++) {
    const email = emails[index]!;
    let outcome: InviteOutcome = { email, state: "already-member" };
    if (!members.has(email.toLowerCase())) {
      setTeam(draft => { draft.target = email; });
      const result = await call<{ duplicate?: boolean }>(M.CLOUD_WORKSPACE_INVITE, { email }, who);
      // The connection or workspace changed underneath: keep what was not sent.
      if (!result) { if (ownerKey(owner()) === ownerKey(who)) setTeam(draft => { draft.chips = absorbEmails(draft.chips, emails.slice(index).join(","), true).chips; }); return false; }
      outcome = "error" in result ? { email, state: "failed", message: result.error } : { email, state: result.value?.duplicate === true ? "already-invited" : "sent" };
    }
    setTeam(draft => { draft.results = [...draft.results, outcome]; });
  }
  settle();
  void loadTeam();
  return true;
}

// Managing -----------------------------------------------------------------------------------------------------------

/** A workspace change that answers with a fresh roster on the next read. */
export async function changeTeam(action: TeamAction, method: string, params: Record<string, unknown>, notice: string, target: string | null = null): Promise<boolean> {
  const who = owner();
  if (!who?.organizationId || team.busy) return false;
  begin(action, target);
  const result = await call<unknown>(method, params, who);
  if (!result) return false;
  if ("error" in result) { settle({ error: result.error }); return false; }
  settle({ notice });
  void loadTeam();
  return true;
}

/**
 * After leaving `id`. A session can't stay in a workspace it no longer belongs to, so it opens the next one, or none,
 * which leads to creating or joining one.
 */
export async function leftWorkspace(id: string, notice: string) {
  const rows = team.rows.filter(row => row.id !== id);
  settle({ rows, team: null, welcome: null });
  await Promise.resolve();
  await selectWorkspace(initialWorkspace(rows, null) ?? LEGACY_PERSONAL);
  setTeam(draft => { draft.notice = notice; });
}
