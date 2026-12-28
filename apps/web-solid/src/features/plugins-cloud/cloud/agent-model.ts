// How a person's coding-agent accounts read on the AI subscriptions page (crates/viewport/src/cloud_repositories/agents.rs).
export interface Account { connectionId: string; agent: string; method: string; state: string; accountLabel?: string | null; errorCode?: string | null; ownerScope?: string | null; credentialUpdate?: { state: string } | null }

export const accountName = (row: Account) => row.accountLabel?.trim() || ({ "api-key": "API key", "setup-token": "Setup token" } as Record<string, string>)[row.method] || "Signed in";
/** Servers that predate workspaces send no scope: those accounts are the person's own. */
export const shared = (row: Account) => row.ownerScope === "workspace";
export const interactive = (method: string) => method === "device-code" || method === "google-sign-in";
const updating = (row: Account) => ["queued", "authorizing", "pending"].includes(row.credentialUpdate?.state ?? "");
export const verifying = (row: Account) => row.state === "pending" || updating(row);

export function accountStatus(row: Account): { label: string; tone: "ok" | "warn" | "error" | "outline"; busy: boolean } {
  if (verifying(row)) return { label: "Verifying", tone: "outline", busy: true };
  if (row.state === "connected") return { label: "Connected", tone: "ok", busy: false };
  return row.state === "reconnect-required" ? { label: "Signed out", tone: "warn", busy: false } : { label: "Failed", tone: "error", busy: false };
}
const ERRORS: Record<string, string> = {
  auth_account_mismatch: "That was a different account. Sign in with the original one, or add it as another account.",
  auth_identity_review_required: "This connection needs a review before it can be reused. Add another account instead.",
  auth_code_rejected: "Google didn't accept that code. Start sign-in again for a new one.",
  auth_token_rejected: "That wasn't accepted. Make a new one and paste all of it.",
  auth_verification_timeout: "Checking it took too long. Try again.",
  auth_tool_unavailable: "Antigravity sign-in isn't available on this server yet.",
};
export const authError = (code: string | null | undefined) => ERRORS[code ?? ""] ?? "Sign-in failed.";
export interface Supports { device: boolean; credential: boolean }
/** Why an existing account can't be renewed here, or null when it can. */
export function renewBlocked(row: Account, supports: Supports): string | null {
  if (interactive(row.method)) return supports.device ? null : "Update the server to sign this connection in again.";
  return supports.credential ? null : "Update the server to replace this credential.";
}
export const renewLabel = (row: Account) => (interactive(row.method) ? "Sign in again" : "Replace credential");

export const KEY_PROVIDERS: { agent: "claude" | "codex" | "grok"; name: string }[] = [{ agent: "claude", name: "Anthropic" }, { agent: "codex", name: "OpenAI" }, { agent: "grok", name: "xAI" }];
export const keyProvider = (agent: string) => KEY_PROVIDERS.find(row => row.agent === agent)?.name ?? "API";
