// Single sign-on settings of the open workspace (owners and admins). Every change answers with the saved settings.
import { hostedBrowser } from "@/core/auth";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { errorText, openExternal, owner, ownerKey } from "@/features/plugins-cloud/account";
import { createEffect, createRoot, createStore } from "solid-js";
import type { Security } from "./security-model";
import { call, loadWorkspaceList } from "./state";

type Busy = "domain" | "verify" | "remove" | "setup" | "save" | "sign-in" | null;
const initial = () => ({ data: null as Security | null, error: null as string | null, busy: null as Busy, target: null as string | null });
const [security, setSecurity] = createStore(initial());
export { security };

createRoot(() => {
  createEffect(() => ownerKey(owner()), (key, before) => { if (key !== before) setSecurity(draft => { Object.assign(draft, initial()); }); });
});

export const clearSecurityError = () => setSecurity(draft => { draft.error = null; });

async function run(busy: Busy, method: string, params: Record<string, unknown>, target: string | null = null): Promise<Security | null> {
  const who = owner();
  if (!who?.organizationId || security.busy) return null;
  setSecurity(draft => { Object.assign(draft, { busy, target, error: null }); });
  const result = await call<Security>(method, params, who);
  if (!result) return null;
  setSecurity(draft => {
    Object.assign(draft, { busy: null, target: null });
    if ("error" in result) draft.error = result.error;
    else draft.data = result.value;
  });
  // Someone else changed them first: show what is saved, so trying again can work.
  if ("error" in result) { if (busy === "save") void loadSecurity(true); return null; }
  return result.value;
}

/** A quiet read (coming back from setup) keeps what is shown when it fails. */
export async function loadSecurity(quiet = false) {
  const who = owner();
  if (!who?.organizationId || security.busy) return;
  const result = await call<Security>(M.CLOUD_WORKSPACE_SECURITY, {}, who);
  if (!result || security.busy) return;
  setSecurity(draft => {
    if ("value" in result) { if (!quiet || !draft.data) draft.error = null; draft.data = result.value; }
    else if (!quiet || !draft.data) draft.error = result.error;
  });
}

export const addDomain = async (domain: string) => !!(await run("domain", M.CLOUD_WORKSPACE_DOMAIN_ADD, { domain }));
export const verifyDomain = (id: string) => run("verify", M.CLOUD_WORKSPACE_DOMAIN_VERIFY, { domainId: id }, id);
export const removeDomain = async (id: string) => !!(await run("remove", M.CLOUD_WORKSPACE_DOMAIN_REMOVE, { domainId: id }, id));
export async function saveSecurity(change: Partial<Pick<Security, "required" | "autoJoin" | "defaultRole">>) {
  const now = security.data;
  if (!now) return false;
  const next = { required: now.required, autoJoin: now.autoJoin, defaultRole: now.defaultRole, ...change };
  const saved = !!(await run("save", M.CLOUD_WORKSPACE_SECURITY_UPDATE, { ...next, expectedRevision: now.revision }));
  // The list says whether this session meets the requirement.
  if (saved && "required" in change) void loadWorkspaceList();
  return saved;
}

/** Opens the identity provider's setup pages. The link works for a few minutes, so each click asks for a new one. */
export async function openSetup() {
  const who = owner();
  if (!who?.organizationId || security.busy) return;
  // Opened during the click, so pop-up blockers allow it.
  const tab = window.open("about:blank", "_blank");
  if (tab) tab.opener = null;
  setSecurity(draft => { Object.assign(draft, { busy: "setup", error: null }); });
  const result = await call<{ url: string }>(M.CLOUD_WORKSPACE_SSO_SETUP, {}, who);
  if (!result) return tab?.close();
  setSecurity(draft => { draft.busy = null; if ("error" in result) draft.error = result.error; });
  const url = "value" in result ? result.value.url : null;
  if (!url?.startsWith("https://")) return tab?.close();
  if (tab) tab.location.href = url;
  else openExternal(url);
}

/** Signs in again through the workspace's identity provider. Resolves to an error message, or null once it is under way. */
export async function signInWithSso(organizationId: string): Promise<string | null> {
  const tab = hostedBrowser() ? null : window.open("about:blank", "_blank");
  if (tab) tab.opener = null;
  try {
    const progress = await rpc.call<{ url?: string }>(M.CLOUD_ACCOUNT_SIGN_IN, hostedBrowser() ? { organizationId } : { browser: true, organizationId });
    const url = progress?.url?.startsWith("https://") ? progress.url : null;
    if (url && hostedBrowser()) location.assign(url);
    else if (url && tab) tab.location.href = url;
    else tab?.close();
    return null;
  } catch (error) {
    tab?.close();
    return errorText(error, "Couldn't start single sign-on. Try again.");
  }
}

/** The same from the Security group, which shows the error itself. */
export async function continueWithSso() {
  const organization = owner()?.organizationId;
  if (!organization || security.busy) return;
  setSecurity(draft => { Object.assign(draft, { busy: "sign-in", error: null }); });
  const error = await signInWithSso(organization);
  setSecurity(draft => { Object.assign(draft, { busy: null, error }); });
}
