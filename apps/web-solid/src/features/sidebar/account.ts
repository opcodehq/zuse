// The footer's General-account plan and provider usage limits (crates/viewport sidebar_controls.rs).
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { navigate } from "@/core/view";
import { createEffect, createRoot, createStore } from "solid-js";
import { POLL_MS, retryAfterOwnerChange, turnEnded, usageStale, workingCount } from "./usage-refresh";

interface UsageWindow {
  label: string;
  usedFraction: number;
  resetsAt?: string | null;
}

export interface AgentAccount {
  id: string;
  harness: string;
  active: boolean;
  email?: string | null;
  displayName?: string | null;
  planLabel?: string | null;
  usageWindows: UsageWindow[];
  usageError?: string | null;
}

export const PROVIDERS = [
  { harness: "claude-code", name: "Claude", icon: "claude-mark" },
  { harness: "codex", name: "Codex", icon: "openai-mark" },
  { harness: "grok", name: "Grok", icon: "grok-mark" },
  { harness: "antigravity", name: "Antigravity", icon: "antigravity-mark" },
  { harness: "gemini", name: "Gemini", icon: "gemini-mark" },
  { harness: "kiro", name: "Kiro", icon: "kiro-mark" },
] as const;

const OFFER = "cloud-workspace-standard-v1";

interface AccountState {
  subscribed: boolean | null;
  planError: string | null;
  accountError: string | null;
  pending: { plan: boolean; signin: boolean; checkout: boolean; usage: boolean };
  accounts: AgentAccount[];
  usageLoadedAt: number;
  usageError: string | null;
}

const [account, setAccount] = createStore<AccountState>({
  subscribed: null,
  planError: null,
  accountError: null,
  pending: { plan: false, signin: false, checkout: false, usage: false },
  accounts: [],
  usageLoadedAt: 0,
  usageError: null,
});
export { account };

type Owner = { accountId: string; organizationId: string | null };

export function owner(): Owner | null {
  const value = state.account as { user?: { id?: unknown }; orgId?: unknown } | null;
  const id = value?.user?.id;
  if (typeof id !== "string") return null;
  return { accountId: id, organizationId: typeof value?.orgId === "string" ? value.orgId : null };
}

const ownerKey = () => {
  const o = owner();
  return o ? `${o.accountId}\u0000${o.organizationId ?? ""}` : "";
};

export const signedIn = () => owner() !== null;
export const signingIn = () => account.pending.signin || !!(state.account as { login?: unknown } | null)?.login;
export const available = () => state.connection.kind === "connected";

function cloudSubscribed(data: unknown, at: number): boolean | null {
  const list = (data as { entitlements?: unknown } | null)?.entitlements;
  if (!Array.isArray(list)) return null;
  return list.some((ent: { offerId?: string; status?: string; paidThrough?: number | null }) =>
    ent.offerId === OFFER && ["pending", "active", "grace"].includes(ent.status ?? "") && (typeof ent.paidThrough !== "number" || ent.paidThrough > at),
  );
}

function sameOwner(value: { accountId?: unknown; organizationId?: unknown }, expected: Owner) {
  return value.accountId === expected.accountId && (value.organizationId ?? null) === expected.organizationId;
}

const PLAN_FOCUS_COOLDOWN_MS = 20_000;
let lastPlanRefreshAt = 0;

export function loadPlan(force = false) {
  const expected = owner();
  if (!expected || !available() || account.pending.plan) return;
  const now = Date.now();
  if (!force && lastPlanRefreshAt > 0 && now - lastPlanRefreshAt < PLAN_FOCUS_COOLDOWN_MS) return;
  lastPlanRefreshAt = now;
  const key = ownerKey();
  setAccount(draft => { draft["pending"]!["plan"] = true; });
  const params: Record<string, unknown> = {
    expectedAccountId: expected.accountId,
    expectedOrganizationId: expected.organizationId,
  };
  if (expected.organizationId) params.subscriptionStatusOnly = true;
  rpc
    .call<{ accountId?: string; organizationId?: string | null; data?: unknown }>(M.CLOUD_BILLING_ENTITLEMENTS, params)
    .then(
      (value) => {
        if (key !== ownerKey()) return;
        if (!sameOwner(value, expected)) {
          setAccount(draft => { Object.assign(draft, { planError: "The account changed. Reopen Cloud settings to refresh." }); });
          return;
        }
        const subscribed = cloudSubscribed(value.data, Date.now());
        setAccount(draft => { Object.assign(draft, { subscribed, planError: subscribed === null ? "The Cloud plan is unavailable. Open Cloud settings to retry." : null }); });
      },
      (error: unknown) => {
        if (key === ownerKey()) setAccount(draft => { draft["planError"] = error instanceof Error ? error.message : String(error); });
      },
    )
    .finally(() => setAccount(draft => { draft["pending"]!["plan"] = false; }));
}

const usageVisible = () => typeof document === "undefined" || document.visibilityState === "visible";

/** An automatic refresh. A hidden tab waits: `visibilitychange` refreshes it when it shows. */
const loadUsageInBackground = (force = false) => { if (usageVisible()) loadUsage(force); };
const refreshPlanInBackground = () => { if (usageVisible()) loadPlan(false); };

createRoot(() => {
  createEffect(() => [(ownerKey)(), (() => state.epoch)(), (available)()] as const, () => {
    lastPlanRefreshAt = 0;
    setAccount(draft => { Object.assign(draft, { subscribed: null, planError: null, accountError: null, accounts: [], usageLoadedAt: 0, usageError: null }); });
    loadPlan(true);
    loadUsageInBackground(true);
  });

  // Usage moves as turns run: re-read it when a session stops working.
  let working = 0;
  createEffect(() => workingCount(state.sessions), (count) => {
    const ended = turnEnded(working, count);
    working = count;
    if (ended) loadUsageInBackground();
  });
});

// Keep an open tab current. A hidden tab, or a dropped connection, makes no call.
if (typeof window !== "undefined") {
  setInterval(() => {
    loadUsageInBackground();
    refreshPlanInBackground();
  }, POLL_MS);
  document.addEventListener("visibilitychange", () => {
    loadUsageInBackground();
    refreshPlanInBackground();
  });
  window.addEventListener("focus", () => refreshPlanInBackground());
}

export type PlanLabel = "Loading account" | "Account unavailable" | "Signing in" | "Sign in" | "Account" | "Cloud" | "Free" | "Checking plan";

export function planLabel(): PlanLabel {
  if (!available()) return "Account unavailable";
  if (!state.account) return "Loading account";
  if (signingIn()) return "Signing in";
  if (!signedIn()) return "Sign in";
  if (account.planError) return "Account";
  if (account.subscribed === true) return "Cloud";
  if (account.subscribed === false) return "Free";
  return "Checking plan";
}

export function accountDisabled() {
  return (
    !available() ||
    !state.account ||
    signingIn() ||
    account.pending.checkout ||
    (signedIn() && account.subscribed === null && !account.planError)
  );
}

function openSecure(url: unknown) {
  if (typeof url === "string" && url.startsWith("https://")) window.open(url, "_blank", "noopener");
  else setAccount(draft => { draft["accountError"] = "No secure sign-in or checkout link was returned. Open Settings to retry."; });
}

export function accountAction() {
  if (accountDisabled()) return;
  setAccount(draft => { draft["accountError"] = null; });
  const expected = owner();
  if (!expected) {
    setAccount(draft => { draft["pending"]!["signin"] = true; });
    rpc
      .call<{ url?: string }>(M.CLOUD_ACCOUNT_SIGN_IN, {})
      .then((value) => openSecure(value?.url), (error: unknown) => setAccount(draft => { draft["accountError"] = error instanceof Error ? error.message : String(error); }))
      .finally(() => setAccount(draft => { draft["pending"]!["signin"] = false; }));
  } else if (account.subscribed === false && !account.planError) {
    setAccount(draft => { draft["pending"]!["checkout"] = true; });
    rpc
      .call<{ accountId?: string; organizationId?: string | null; data?: { checkoutUrl?: string } }>(M.CLOUD_BILLING_CHECKOUT, {
        offerId: OFFER,
        expectedAccountId: expected.accountId,
        expectedOrganizationId: expected.organizationId,
      })
      .then(
        (value) => (sameOwner(value, expected) ? openSecure(value.data?.checkoutUrl) : setAccount(draft => { draft["accountError"] = "The account changed. Reopen Cloud settings to refresh."; })),
        (error: unknown) => setAccount(draft => { draft["accountError"] = error instanceof Error ? error.message : String(error); }),
      )
      .finally(() => setAccount(draft => { draft["pending"]!["checkout"] = false; }));
  } else navigate({ kind: "settings", section: "cloud" });
}

export const providerAccount = (harness: string) => account.accounts.find((a) => a.harness === harness && a.active);

export const providerAccounts = (harness: string) => {
  const matched = account.accounts.filter((a) => a.harness === harness);
  if (!matched.some((a) => a.active)) return [];
  return matched.slice().sort((a, b) => Number(b.active) - Number(a.active));
};

/**
 * Refresh quickly while something is missing, otherwise at most once a minute. `force` skips that wait.
 * The engine probes the providers only for a forced list, so every call that passes the wait is forced;
 * the engine still rate-limits each account, less so for a `manual` one: someone clicked Refresh.
 */
export function loadUsage(force = false, manual = false) {
  if (!available() || account.pending.usage) return;
  const missing =
    !!account.usageError ||
    PROVIDERS.some((p) =>
      providerAccounts(p.harness).some((a) => !!a.usageError || !a.usageWindows.length),
    );
  if (!usageStale(Date.now() - account.usageLoadedAt, missing) && !force) return;
  const key = ownerKey();
  setAccount(draft => { draft["pending"]!["usage"] = true; });
  rpc
    .call<{ accounts?: AgentAccount[] }>(M.LIST_AGENT_ACCOUNTS, { forceUsage: true, manual })
    .then(
      (value) => {
        if (key !== ownerKey()) return;
        if (!Array.isArray(value?.accounts)) {
          setAccount(draft => { Object.assign(draft, { usageError: "Could not read provider usage. Refresh to retry.", usageLoadedAt: Date.now() }); });
          return;
        }
        setAccount(draft => {
          Object.assign(draft, {
            accounts: value.accounts!.map((a) => ({ ...a, usageWindows: Array.isArray(a.usageWindows) ? a.usageWindows : [] })),
            usageLoadedAt: Date.now(),
            usageError: null,
          });
        });
      },
      (error: unknown) => {
        if (key === ownerKey()) setAccount(draft => { Object.assign(draft, { usageError: error instanceof Error ? error.message : String(error), usageLoadedAt: Date.now() }); });
      },
    )
    .finally(() => {
      setAccount(draft => { draft["pending"]!["usage"] = false; });
      // The owner changed during the call, so the response was dropped and a call that came in meanwhile returned at once.
      if (retryAfterOwnerChange(key, ownerKey())) loadUsageInBackground();
    });
}

export function resetLabel(resetsAt: string | null | undefined, at: number) {
  const when = resetsAt ? Date.parse(resetsAt) : NaN;
  if (Number.isNaN(when) || when <= at) return "Reset unavailable";
  const minutes = Math.max(0, Math.floor((when - at) / 60_000));
  if (minutes >= 1440) return `Resets in ${Math.floor(minutes / 1440)}d ${Math.floor(minutes / 60) % 24}h`;
  if (minutes >= 60) return `Resets in ${Math.floor(minutes / 60)}h ${String(minutes % 60).padStart(2, "0")}m`;
  return `Resets in ${minutes}m`;
}

export const percentLeft = (w: UsageWindow) => Math.round((1 - Math.min(1, Math.max(0, w.usedFraction))) * 100);
