// Wording and small rules of single sign-on and the audit log, with no components or requests.
export interface SecurityDomain { id: string; domain: string; state: string; record?: { type: string; name: string; value: string } | null }
export interface Connection { id: string; name?: string | null; type?: string | null; state?: string | null }
export interface Security {
  domains: SecurityDomain[]; connection: Connection | null; required: boolean; autoJoin: boolean; defaultRole: string; revision: number;
  /** Whether this session came through the workspace's own connection. */
  signedInWithSso?: boolean;
}

export const verifiedDomains = (value: Security) => value.domains.filter(row => row.state === "verified").map(row => row.domain);
export const connected = (value: Security) => value.connection?.state === "active";

export const domainStatus = (state: string) =>
  state === "verified" ? "Verified" : state === "failed" ? "The record wasn't found. Check it, then verify again." : "Waiting for the DNS record. It can take a few hours to show up.";

/** "OktaSAML" → "Okta (SAML)". */
export function connectionLabel(connection: Connection): string {
  const type = connection.type ?? "";
  const protocol = type.endsWith("SAML") ? "SAML" : type.endsWith("OIDC") ? "OIDC" : "";
  const provider = protocol ? type.slice(0, -protocol.length) : type;
  const known: Record<string, string> = { Azure: "Microsoft Entra ID", Google: "Google Workspace", Generic: "", ADFS: "AD FS" };
  const name = connection.name || (known[provider] ?? provider);
  return [name || "Identity provider", protocol && `(${protocol})`].filter(Boolean).join(" ");
}

/** What the identity provider row says under its title. */
export function connectionStatus(value: Security): string {
  if (!value.connection) return verifiedDomains(value).length ? "Not set up yet. Setup opens in a new tab." : "Verify a domain first, then connect Okta, Microsoft Entra ID, Google Workspace or another provider.";
  if (connected(value)) return `${connectionLabel(value.connection)} · Active`;
  return `${connectionLabel(value.connection)} · ${value.connection.state === "inactive" ? "Turned off" : "Setup isn't finished"}`;
}

/** What the requirement's row says. `refused`: this owner's own session doesn't meet it. */
export const requireStatus = (value: Security, refused: boolean): string =>
  requireBlocked(value) ?? (!value.required ? "Members on your domains must sign in through your identity provider."
    : refused ? "You're not signed in with single sign-on, so cloud chats stay closed for you. Continue with single sign-on to open them."
    : "Members on your domains sign in through your identity provider. Owners can always open these settings.");

/** What the confirmation says: who is shut out, and what still works. */
export const requireDetails = (value: Security): string[] => [
  `Everyone with an address on ${verifiedDomains(value).join(" or ")} must sign in through your identity provider. Until they do, they can't open this workspace.`,
  "People on other domains keep signing in as they do now.",
  "Owners can always open workspace settings, so you can turn this off if your identity provider breaks.",
  "Chats and agents on members' own computers keep working.",
  ...(value.signedInWithSso ? [] : ["To check first that it works, cancel and choose Continue with single sign-on."]),
];

/** Null when single sign-on can be required; otherwise what is missing. */
export const requireBlocked = (value: Security): string | null =>
  value.required ? null : !verifiedDomains(value).length ? "Needs a verified domain and an active identity provider." : !connected(value) ? "Needs an active identity provider." : null;

export interface AuditEntry {
  id: number; summary: string; action: string; createdAt: number;
  actorId: string; actorName?: string | null; actorEmail?: string | null; ip?: string | null; client?: string | null;
}
export interface AuditPage { events: AuditEntry[]; nextCursor: string | null; groups?: { id: string; label: string }[] }
export interface AuditFilter { actor: string; action: string; days: number }

export const RANGES = [{ days: 7, label: "Last 7 days" }, { days: 30, label: "Last 30 days" }, { days: 90, label: "Last 90 days" }, { days: 0, label: "Any time" }];

export const DEFAULT_DAYS = 30;
/** Whether an empty list may be empty because of the filters. */
export const isFiltered = (filter: AuditFilter) => !!(filter.actor || filter.action) || filter.days !== DEFAULT_DAYS && filter.days !== 0;

/** The request behind the chosen filters. */
export function auditQuery(filter: AuditFilter, now = Date.now()): Record<string, unknown> {
  return {
    ...(filter.actor && { actor: filter.actor }),
    ...(filter.action && { action: filter.action }),
    ...(filter.days > 0 && { from: now - filter.days * 86_400_000 }),
  };
}

export const auditActor = (entry: AuditEntry) => (entry.actorName && entry.actorName !== "Member" ? entry.actorName : entry.actorEmail || (entry.actorId ? "Former member" : "Automatic"));
export const auditOrigin = (entry: AuditEntry) => [entry.ip, entry.client].filter(Boolean).join(" · ");
