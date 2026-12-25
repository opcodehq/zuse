// What the hosted app showed last, kept in this browser so the next start shows it at once and connects behind it.
// It is the signed-in person's own list: signing out, or the server naming someone else, clears it.
const KEY = "zuse.web.start.v1";
const WORKSPACES = 4;
const CHATS = 200;

export interface SavedAccount { user: { id: string; name?: string | null; email?: string | null }; orgId: string | null }
/** A workspace's chats, and what a new chat there is started from. */
export interface SavedLists { chats: unknown[]; context: unknown }
interface Saved { account: SavedAccount; team: unknown[]; lists: Record<string, SavedLists> }

const listKey = (orgId: string | null) => orgId ?? "";
function read(): Saved | null {
  try {
    const value = JSON.parse(localStorage.getItem(KEY) ?? "null") as Saved | null;
    return value && typeof value.account?.user?.id === "string" && value.account.user.id && Array.isArray(value.team) && value.lists && typeof value.lists === "object" ? value : null;
  } catch { return null; }
}
let saved: Saved | null | undefined;
const current = () => (saved === undefined ? (saved = read()) : saved);
let timer: ReturnType<typeof setTimeout> | undefined;
function write() {
  clearTimeout(timer);
  timer = setTimeout(() => {
    try { if (saved) localStorage.setItem(KEY, JSON.stringify(saved)); } catch { /* The next start waits for the server. */ }
  }, 300);
}

export const savedAccount = () => current()?.account ?? null;
export const savedTeam = (accountId: string) => (current()?.account.user.id === accountId ? current()!.team : []);
export const savedLists = (accountId: string, orgId: string | null): SavedLists => (current()?.account.user.id === accountId ? current()!.lists[listKey(orgId)] : undefined) ?? { chats: [], context: null };

const SIGNED_OUT = "signed-out";
export function forgetStart() {
  saved = null;
  clearTimeout(timer);
  try { localStorage.setItem(KEY, SIGNED_OUT); } catch { /* Nothing was kept. */ }
}
/** Nobody is signed in as far as this browser knows: they signed out, or it has never been here. */
export function expectsSignIn() {
  try { return localStorage.getItem(KEY) === SIGNED_OUT || !Object.keys(localStorage).some(key => key.startsWith("zuse.web.")); } catch { return false; }
}
/** The server named the signed-in person; anyone else's lists go. */
export function keepAccount(account: SavedAccount) {
  const before = current();
  saved = before?.account.user.id === account.user.id ? { ...before, account } : { account, team: [], lists: {} };
  write();
}
export function keepTeam(accountId: string, team: unknown[]) {
  if (current()?.account.user.id !== accountId) return;
  saved = { ...current()!, team };
  write();
}
export function keepLists(accountId: string, orgId: string | null, change: Partial<SavedLists>) {
  const before = current();
  if (before?.account.user.id !== accountId) return;
  const key = listKey(orgId);
  const { [key]: old, ...others } = before.lists;
  const next = { chats: [], context: null, ...old, ...change };
  // The workspace just read goes last, so the ones not opened for longest leave first.
  saved = { ...before, lists: Object.fromEntries([...Object.entries(others).slice(1 - WORKSPACES), [key, { ...next, chats: next.chats.slice(0, CHATS) }]]) };
  write();
}
