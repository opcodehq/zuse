// Requests and unsaved edits of the Environments page (crates/viewport/src/cloud_repositories/{environment,secrets}).
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { createEffect, createRoot, createSignal, createStore } from "solid-js";
import { bound, boundReply, errorText, owner, ownerKey, type Owner } from "../account";
import { type Draft, edit, merged, receive, resolve, settle } from "./drafts-model";
import { addedNotice, type EnvironmentFields, environmentFields, environmentProblem, environmentRecipe, type EnvironmentVersion, savingNotice, type SecretRow } from "./environment-model";

export interface RepositoryEnvironment {
  version: EnvironmentVersion | null;
  secrets: SecretRow[];
  secretsLoaded: boolean;
  canEditShared: boolean;
  personalAvailable: boolean;
  loading: boolean;
  busy: "save" | "secret" | null;
  error: string | null;
  secretError: string | null;
  notice: string | null;
}
const blank = (): RepositoryEnvironment => ({ version: null, secrets: [], secretsLoaded: false, canEditShared: true, personalAvailable: false, loading: false, busy: null, error: null, secretError: null, notice: null });
const [environments, setEnvironments] = createStore({ rows: {} as Record<string, RepositoryEnvironment | undefined> });
// Edits outlive switching repository or page; only saving or resetting drops them.
const [drafts, setDrafts] = createSignal<Record<string, Draft<EnvironmentFields> | null>>({});
const [selected, selectEnvironment] = createSignal<string | null>(null);
export { selected, selectEnvironment };
createRoot(() => {
  createEffect(() => ownerKey(owner()), (key, previous) => {
    if (key === previous) return;
    setEnvironments(draft => { draft.rows = {}; });
    setDrafts({});
    selectEnvironment(null);
  });
});

export const environment = (id: string) => environments.rows[id] ?? null;
export const environmentDraft = (id: string) => drafts()[id] ?? null;
export const fieldsOf = (id: string): EnvironmentFields | null => {
  const version = environment(id)?.version;
  return version ? merged(environmentDraft(id), environmentFields(version.recipe)) : null;
};
const patch = (id: string, change: Partial<RepositoryEnvironment>) => setEnvironments(draft => { Object.assign((draft.rows[id] ??= blank()), change); });
const setDraft = (id: string, next: (draft: Draft<EnvironmentFields> | null) => Draft<EnvironmentFields> | null) => setDrafts(all => ({ ...all, [id]: next(all[id] ?? null) }));

async function call<T>(method: string, params: Record<string, unknown>, who: Owner): Promise<{ value: T } | { error: string } | null> {
  const current = () => ownerKey(owner()) === ownerKey(who);
  try {
    const reply = await rpc.call<unknown>(method, bound(who, params));
    if (!current()) return null;
    return boundReply(reply, who) ? { value: reply.data as T } : { error: "Your workspace changed. Refresh to continue." };
  } catch (error) { return current() ? { error: errorText(error) } : null; }
}
const isVersion = (value: unknown, id: string): value is EnvironmentVersion => {
  const version = value as EnvironmentVersion | null;
  return version?.projectId === id && typeof version.revision === "number" && !!version.recipe && typeof version.recipe === "object";
};

async function loadSetup(id: string, who: Owner) {
  const result = await call<unknown>(M.CLOUD_PROJECT_ENVIRONMENT, { projectId: id }, who);
  if (!result) return false;
  if ("error" in result) { patch(id, { error: result.error }); return false; }
  if (!isVersion(result.value, id)) { patch(id, { error: "Environment setup could not be verified. Reload before saving." }); return false; }
  const version = result.value;
  patch(id, { version });
  setDraft(id, draft => receive(draft, environmentFields(version.recipe), version.revision));
  return true;
}
async function loadSecrets(id: string, who: Owner) {
  const result = await call<{ secrets?: SecretRow[]; canEditShared?: boolean; personalAvailable?: boolean }>(M.CLOUD_PROJECT_SECRETS, { projectId: id }, who);
  if (!result) return false;
  if ("error" in result) { patch(id, { secretError: result.error }); return false; }
  if (!Array.isArray(result.value?.secrets)) { patch(id, { secretError: "Secret metadata could not be verified. Reload before changing it." }); return false; }
  patch(id, { secrets: result.value.secrets.filter(row => !row.revoked), secretsLoaded: true, canEditShared: result.value.canEditShared !== false, personalAvailable: result.value.personalAvailable === true });
  return true;
}
export async function loadEnvironment(id: string) {
  const who = owner();
  if (!who || environment(id)?.loading) return;
  patch(id, { loading: true, error: null, secretError: null });
  await Promise.all([loadSetup(id, who), loadSecrets(id, who)]);
  if (ownerKey(owner()) === ownerKey(who)) patch(id, { loading: false });
}

export function editEnvironment(id: string, change: Partial<EnvironmentFields>) {
  const version = environment(id)?.version;
  if (version) setDraft(id, draft => edit(draft, environmentFields(version.recipe), version.revision, change));
}
export const discardEnvironment = (id: string) => { setDraft(id, () => null); patch(id, { error: null, notice: null }); };
export function resolveEnvironment(id: string, mine: boolean) {
  const version = environment(id)?.version;
  if (version) setDraft(id, draft => resolve(draft, environmentFields(version.recipe), version.revision, mine));
  patch(id, { error: null });
}
export const environmentNotice = (id: string, notice: string | null) => patch(id, { notice });

async function save(id: string, expectedRevision: number, recipe: EnvironmentVersion["recipe"], notice: string) {
  const who = owner();
  if (!who || environment(id)?.busy) return false;
  patch(id, { busy: "save", error: null, notice: null });
  const result = await call<unknown>(M.CLOUD_PROJECT_ENVIRONMENT_SAVE, { projectId: id, expectedRevision, recipe }, who);
  if (!result) return false;
  patch(id, { busy: null });
  if ("error" in result) {
    const changed = /revision_changed|changed elsewhere/.test(result.error);
    if (changed) await loadSetup(id, who);
    patch(id, { error: changed ? "This setup changed somewhere else while you were editing. Your edits are still here. Check them, then save again." : result.error });
    return false;
  }
  if (!isVersion(result.value, id)) { patch(id, { error: "Environment setup could not be verified. Reload before saving." }); return false; }
  const version = result.value;
  setDraft(id, draft => settle(draft, environmentFields(version.recipe), version.revision));
  // The reply leaves out the version history; keep the shown one until it is read again.
  patch(id, { version: { ...version, canEdit: version.canEdit ?? true, history: version.history?.length ? version.history : environment(id)?.version?.history ?? [] }, notice });
  void loadSetup(id, who);
  return true;
}
export async function saveEnvironment(id: string) {
  const version = environment(id)?.version;
  const draft = environmentDraft(id);
  const fields = fieldsOf(id);
  if (!version || !draft || !fields || draft.conflicts.length) return false;
  const problem = environmentProblem(fields);
  if (problem) { patch(id, { error: problem }); return false; }
  return save(id, draft.revision, environmentRecipe(version.recipe, fields), "Saved. New computers for this repository use this setup.");
}
export function restoreEnvironment(id: string, revision: number) {
  const version = environment(id)?.version;
  const entry = version?.history?.find(row => row.revision === revision);
  if (!version || !entry) return;
  if (environmentDraft(id)) return patch(id, { error: "Save or reset your changes before restoring a version." });
  void save(id, version.revision, entry.recipe, "Restored as a new version.");
}

export type SecretScope = "personal" | "shared";
export const scopeOf = (row: SecretRow): SecretScope => (row.scope === "personal" ? "personal" : "shared");
/** Saves values one at a time. They are sent once and never kept here; resolves to the names that were refused. */
export async function saveSecrets(id: string, rows: readonly (readonly [string, string])[], scope: SecretScope): Promise<string[] | null> {
  const who = owner();
  if (!who || environment(id)?.busy) return null;
  patch(id, { busy: "secret", secretError: null, notice: savingNotice(rows.length) });
  const refused: string[] = [];
  let error: string | null = null;
  for (const [name, value] of rows) {
    const saved = environment(id)?.secrets.find(row => row.name === name && scopeOf(row) === scope);
    const result = await call<unknown>(M.CLOUD_PROJECT_SECRET_SAVE, { projectId: id, name, value, expectedRevision: saved?.revision ?? 0, scope }, who);
    if (!result) return null;
    if ("error" in result) { refused.push(name); error = result.error; }
  }
  // Reading the list again also gives a refused save the revision it needs to work next time.
  await loadSecrets(id, who);
  patch(id, {
    busy: null,
    secretError: refused.length ? `Couldn't save ${refused.join(", ")}. ${error}` : null,
    notice: refused.length === rows.length ? null : scope === "personal" ? "Secret saved. Chats you start in this repository will receive it." : "Secret saved. New computers for this repository will receive it.",
  });
  return refused;
}
export async function deleteSecret(id: string, row: SecretRow) {
  const who = owner();
  if (!who || environment(id)?.busy) return false;
  patch(id, { busy: "secret", secretError: null, notice: null });
  const result = await call<unknown>(M.CLOUD_PROJECT_SECRET_REVOKE, { projectId: id, secretId: row.secretId, expectedRevision: row.revision }, who);
  if (!result) return false;
  const failed = "error" in result ? result.error : null;
  await loadSecrets(id, who);
  patch(id, { busy: null, secretError: failed, notice: failed ? null : "Secret deleted. Running computers keep any value they already received." });
  return !failed;
}
/** Plain variables are part of the setup, so they wait for Save changes. */
export function setVariables(id: string, rows: readonly (readonly [string, string])[]) {
  const fields = fieldsOf(id);
  if (!fields) return;
  editEnvironment(id, { environment: { ...fields.environment, ...Object.fromEntries(rows) } });
  patch(id, { notice: addedNotice(rows.length) });
}
export function removeVariable(id: string, name: string) {
  const fields = fieldsOf(id);
  if (fields) editEnvironment(id, { environment: Object.fromEntries(Object.entries(fields.environment).filter(([key]) => key !== name)) });
}
/** Whether setup commands get a secret; the agent and services always do. */
export function bindSecret(id: string, secretId: string, on: boolean) {
  const bindings = fieldsOf(id)?.secretBindings.filter(other => other !== secretId);
  if (bindings) editEnvironment(id, { secretBindings: on ? [...bindings, secretId] : bindings });
}
