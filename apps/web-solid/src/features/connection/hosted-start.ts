// The hosted app opens on what it showed last and connects behind it.
import { setHostedBrowser } from "@/core/auth";
import { rpc, setAccountStart } from "@/core/connection";
import { M } from "@/core/methods";
import { expectsSignIn, forgetStart, keepAccount, savedAccount, type SavedAccount } from "@/core/saved-start";
import { setState, state } from "@/core/store";
import { createEffect, createRoot, createSignal } from "solid-js";

const [started, setStarted] = createSignal(false);
/** Whether the app is up from its saved lists. */
export const startedFromSaved = started;
const [entry, setEntry] = createSignal<"signIn" | "returning" | null>(null);
/** The sign-in page is what this visit opens on, before the server has said so: nobody is signed in here, or the
 * browser is just back from signing in. */
export const entryFirst = () => entry() !== null;
/** The account answered and the app or the setup took over. */
export const endEntry = () => { setEntry(null); };
export const returning = () => entry() === "returning";

export function startFromSaved() {
  // A sign-in on its way back names a new account.
  const back = new URL(location.href).searchParams.has("code");
  const saved = back ? null : savedAccount();
  if (saved) {
    setHostedBrowser(true);
    rpc.hold();
    setState(draft => { draft.account = { ...saved }; draft.accountEpoch = draft.epoch; });
    setStarted(true);
  } else if (back || expectsSignIn()) {
    setHostedBrowser(true);
    rpc.hold();
    setEntry(back ? "returning" : "signIn");
  }
  setAccountStart(settle);
  createRoot(() => {
    // A sign-in that failed offers another.
    createEffect(() => !!(state.account as { error?: string | null } | null)?.error, failed => { if (failed && returning()) setEntry("signIn"); });
    createEffect(() => (state.connection.kind === "connected" ? (state.account as { user?: SavedAccount["user"] | null; orgId?: string | null } | null) : null), account => {
      if (!account) return;
      if (account.user?.id) keepAccount({ user: { id: account.user.id, name: account.user.name ?? null, email: account.user.email ?? null }, orgId: account.orgId ?? null });
      else if (account.user === null) forgetStart();
    });
  });
}

/** The account this connection is signed in to, in the workspace the browser had open. */
async function settle(): Promise<Record<string, unknown> | null> {
  type Status = Record<string, unknown> & { user?: { id?: string } | null; orgId?: string | null };
  const status = await rpc.call<Status | null>(M.CLOUD_ACCOUNT_STATUS).catch(() => null);
  const saved = savedAccount();
  if (!status?.user?.id || status.orgId || !saved?.orgId || saved.user.id !== status.user.id) return status;
  // A new session starts in no workspace. One the person has left stays closed, and the app then picks another.
  const chosen = await rpc.call<Record<string, unknown> | null>(M.SELECT_ORG, { organizationId: saved.orgId }).catch(() => null);
  return chosen ? { ...status, ...chosen } : status;
}
