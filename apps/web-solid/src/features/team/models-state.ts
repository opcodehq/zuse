// The workspace's model policy, its API key order and member limits, as settings read and save them.
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { bound, errorText, owner, ownerKey } from "@/features/plugins-cloud/account";
import { createEffect, createRoot, createStore } from "solid-js";
import { friendly } from "./changes";
import {
  contextCatalogs, keysOf, modelGroups, modelList, moveKey, parseMinutes, policyChanged, readLimits, readPolicy, routingProblem, toggleAll, withOverride,
  type KeyRow, type KeyScope, type KeyUpdate, type MemberLimits, type ModelPolicy, type Protocol,
} from "./routing";
import { call } from "./state";

const limitsDraft = () => ({ typed: "", member: null as string | null, memberTyped: "" });
const initial = () => ({
  policy: null as ModelPolicy | null, policyBusy: false, policyError: null as string | null,
  /** The unsaved policy. Neither every model nor any picked is a choice still to be made. */
  allowPersonal: true, everyModel: true, allowed: [] as string[],
  catalogs: [] as unknown[], catalogError: null as string | null,
  keys: [] as KeyRow[], keysBusy: false, keysError: null as string | null,
  limits: null as MemberLimits | null, limitsBusy: false, limitsError: null as string | null, limitsNotice: null as string | null,
  draft: limitsDraft(),
});
const [models, setModels] = createStore(initial());
export { models };

createRoot(() => {
  createEffect(() => ownerKey(owner()), () => { setModels(draft => { Object.assign(draft, initial()); }); });
});
onConnected(() => setModels(draft => { Object.assign(draft, { policyBusy: false, keysBusy: false, limitsBusy: false }); }));

const workspace = () => { const who = owner(); return who?.organizationId ? who : null; };

/** Reads the policy and keys, which anyone who can run chats sees, and limits for the people who pay. */
export function loadModels(access: { run: boolean; bill: boolean }) {
  if (access.run) { void loadPolicy(); void loadKeys(); void loadCatalog(); }
  if (access.bill) void loadLimits();
}

// Policy -------------------------------------------------------------------------------------------------------------

/** Credit models the saved policy leaves out are only in the policy reply, so both make up the picker. */
export const groups = () => modelGroups([...models.catalogs, models.policy?.creditCatalog]);
export const policyDirty = () => !!models.policy && (noModels() || policyChanged(models.policy, models.allowPersonal, models.allowed));
/** The server reads an empty list as every model, so this is never saved. */
export const noModels = () => !models.everyModel && !models.allowed.length;

const takePolicy = (value: unknown, error: string | null = null) => {
  const policy = readPolicy(value);
  setModels(draft => {
    draft.policyError = policy ? error : "Couldn't read the workspace policy.";
    if (!policy) return;
    // The reply to a save may leave the credit catalog out; keep the one already read.
    draft.policy = { ...policy, creditCatalog: policy.creditCatalog ?? draft.policy?.creditCatalog };
    draft.allowPersonal = policy.allowPersonalKeys;
    draft.allowed = [...policy.allowedModels];
    draft.everyModel = !policy.allowedModels.length;
  });
};
export async function loadPolicy() {
  const who = workspace();
  if (!who) return;
  const result = await call<unknown>(M.CLOUD_MODEL_POLICY, {}, who);
  if (!result) return;
  if ("error" in result) setModels(draft => { draft.policyError = result.error; });
  // A change being made is never replaced by a read.
  else if (!policyDirty()) takePolicy(result.value);
}
export async function loadCatalog() {
  const who = workspace();
  if (!who) return;
  setModels(draft => { draft.catalogError = null; });
  const key = ownerKey(who);
  try {
    // This reply isn't wrapped like the others.
    const reply = await rpc.call<(Parameters<typeof contextCatalogs>[0] & { accountId?: string; organizationId?: string | null }) | null>(M.CLOUD_CONTEXT, bound(who));
    if (ownerKey(owner()) !== key || reply?.accountId !== who.accountId || (reply.organizationId ?? null) !== who.organizationId) return;
    setModels(draft => { draft.catalogs = contextCatalogs(reply); });
  } catch (error) {
    if (ownerKey(owner()) === key) setModels(draft => { draft.catalogError = friendly(errorText(error)); });
  }
}
export const setAllowPersonal = (value: boolean) => setModels(draft => { draft.allowPersonal = value; });
export const allowEveryModel = () => setModels(draft => { draft.everyModel = true; draft.allowed = []; });
/** One model, or all of a provider's. */
export const toggleModels = (ids: readonly string[]) => setModels(draft => { draft.everyModel = false; draft.allowed = toggleAll(draft.allowed, ids); });
export const resetPolicy = () => setModels(draft => {
  draft.policyError = null;
  if (draft.policy) { draft.allowPersonal = draft.policy.allowPersonalKeys; draft.allowed = [...draft.policy.allowedModels]; draft.everyModel = !draft.allowed.length; }
});
export async function savePolicy() {
  const who = workspace();
  const saved = models.policy;
  if (!who || !saved || models.policyBusy || noModels()) return;
  const revision = saved.revision;
  const params = { expectedRevision: revision, allowPersonalKeys: models.allowPersonal, allowedModels: [...models.allowed] };
  setModels(draft => { draft.policyBusy = true; draft.policyError = null; });
  const result = await call<unknown>(M.CLOUD_MODEL_POLICY_UPDATE, params, who);
  if (!result) return;
  if ("value" in result) {
    takePolicy(result.value);
    setModels(draft => { draft.policyBusy = false; });
    return loadKeys();
  }
  // Someone else may have saved first; their policy has to be seen before it is replaced.
  const latest = await call<unknown>(M.CLOUD_MODEL_POLICY, {}, who);
  if (!latest) return;
  const policy = "value" in latest ? readPolicy(latest.value) : null;
  if (policy && policy.revision !== revision) takePolicy(policy, "The workspace policy changed elsewhere. Review it, then make your change again.");
  else setModels(draft => { draft.policyError = result.error; });
  setModels(draft => { draft.policyBusy = false; });
}

// API keys -----------------------------------------------------------------------------------------------------------

export async function loadKeys() {
  const who = workspace();
  if (!who) return;
  const result = await call<{ connections?: KeyRow[] }>(M.CLOUD_MODEL_PREFERENCES, {}, who);
  if (!result) return;
  setModels(draft => {
    if ("error" in result) draft.keysError = result.error;
    else if (!Array.isArray(result.value?.connections)) draft.keysError = "Couldn't read the workspace's keys.";
    else draft.keys = result.value.connections;
  });
}
/** Writes priorities one at a time, then reads back the order the server kept. */
async function writeKeys(writes: readonly KeyUpdate[]): Promise<boolean> {
  const who = workspace();
  if (!who) return false;
  let failed: string | null = null;
  for (const write of writes) {
    const result = await call<unknown>(M.CLOUD_MODEL_PREFERENCES_UPDATE, write, who);
    if (!result) return false;
    if ("error" in result) { failed = result.error; break; }
  }
  await loadKeys();
  if (ownerKey(owner()) === ownerKey(who)) setModels(draft => { draft.keysBusy = false; if (failed) draft.keysError = failed; });
  return !failed;
}
export async function reorderKey(scope: KeyScope, index: number, up: boolean) {
  if (models.keysBusy) return;
  const moved = moveKey(models.keys.map(row => ({ ...row })), scope, index, up);
  if (!moved) return;
  setModels(draft => { draft.keysBusy = true; draft.keysError = null; draft.keys = moved.rows; });
  await writeKeys(moved.writes);
}
export async function saveRouting(row: KeyRow, typed: string, endpoint: string, protocol: Protocol | ""): Promise<boolean> {
  if (models.keysBusy) return false;
  const problem = routingProblem(endpoint, protocol);
  if (problem) { setModels(draft => { draft.keysError = problem; }); return false; }
  const write: KeyUpdate = { connectionId: row.connectionId, scope: row.owner, priority: row.priority, allowedModels: modelList(typed), endpoint: endpoint.trim() || null, protocol: protocol || null };
  setModels(draft => { draft.keysBusy = true; draft.keysError = null; });
  return writeKeys([write]);
}
export const clearKeysError = () => setModels(draft => { draft.keysError = null; });
export const keys = (scope: KeyScope) => keysOf(models.keys, scope);

// Member limits ------------------------------------------------------------------------------------------------------

const asText = (minutes: number | null | undefined) => (typeof minutes === "number" ? String(minutes) : "");
const takeLimits = (value: unknown) => setModels(draft => {
  const limits = readLimits(value);
  if (!limits) { draft.limitsError = "Cloud billing returned invalid member limits."; return; }
  draft.limits = limits;
  draft.draft = { ...limitsDraft(), typed: asText(limits.defaultMachineMinutes) };
});
export const limitsDirty = () => !!models.limits && (models.draft.member !== null || parseMinutes(models.draft.typed) !== (models.limits.defaultMachineMinutes ?? null));
export async function loadLimits() {
  const who = workspace();
  if (!who) return;
  const result = await call<unknown>(M.CLOUD_BILLING_MEMBER_LIMITS, {}, who);
  // Servers without member limits refuse this read; the section stays hidden.
  if (result && "value" in result && !limitsDirty()) takeLimits(result.value);
}
export const typeDefaultLimit = (typed: string) => setModels(draft => { draft.draft.typed = typed; draft.limitsNotice = null; });
export const typeMemberLimit = (typed: string) => setModels(draft => { draft.draft.memberTyped = typed; });
export const editMemberLimit = (id: string, limit: number | null) => setModels(draft => { draft.draft.member = id; draft.draft.memberTyped = asText(limit); draft.limitsNotice = null; });
export const resetLimits = () => setModels(draft => { draft.draft = { ...limitsDraft(), typed: asText(draft.limits?.defaultMachineMinutes) }; draft.limitsError = null; });

async function writeLimits(defaultMachineMinutes: number | null, overrides: MemberLimits["overrides"]) {
  const who = workspace();
  const saved = models.limits;
  if (!who || !saved || models.limitsBusy) return;
  const expectedRevision = saved.revision;
  setModels(draft => { draft.limitsBusy = true; draft.limitsError = null; draft.limitsNotice = null; });
  const result = await call<unknown>(M.CLOUD_BILLING_MEMBER_LIMITS_UPDATE, { expectedRevision, defaultMachineMinutes, overrides }, who);
  if (!result) return;
  if ("value" in result) { takeLimits(result.value); setModels(draft => { draft.limitsNotice = "Member limits saved."; }); }
  else {
    setModels(draft => { draft.limitsError = result.error; });
    if (result.error.includes("changed elsewhere")) {
      const latest = await call<unknown>(M.CLOUD_BILLING_MEMBER_LIMITS, {}, who);
      if (!latest) return;
      if ("value" in latest) takeLimits(latest.value);
    }
  }
  setModels(draft => { draft.limitsBusy = false; });
}
export async function saveLimits() {
  const limits = models.limits;
  if (!limits) return;
  const typed = parseMinutes(models.draft.typed);
  const member = models.draft.member;
  const own = member === null ? null : parseMinutes(models.draft.memberTyped);
  if (typed === undefined || own === undefined) {
    setModels(draft => { draft.limitsError = "Enter a whole number of machine minutes, or leave it blank for no limit."; });
    return;
  }
  await writeLimits(typed, member === null ? limits.overrides.map(row => ({ ...row })) : withOverride(limits, member, own));
}
/** `null` is no limit; `undefined` goes back to the workspace default. */
export const setMemberLimit = async (id: string, minutes: null | undefined) => { if (models.limits) await writeLimits(models.limits.defaultMachineMinutes ?? null, withOverride(models.limits, id, minutes)); };
