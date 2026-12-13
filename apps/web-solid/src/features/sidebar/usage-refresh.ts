// When the footer's provider usage limits are worth re-reading. The engine probes the providers only
// for a forced list and rate-limits those itself (30 s per account), so these rules only avoid pointless calls.

/** Minimum age of usage that is complete. */
export const FRESH_MS = 60_000;
/** Minimum age of usage that has an error or an empty provider. */
export const RETRY_MS = 5_000;
/** How often an open tab re-reads usage on its own. */
export const POLL_MS = 5 * 60_000;

export const usageStale = (ageMs: number, missing: boolean) => ageMs >= (missing ? RETRY_MS : FRESH_MS);

/** Sessions whose agent is mid-turn. Usage moves as turns run. */
export const workingCount = (sessions: Record<string, { status?: string } | undefined>) =>
  Object.values(sessions).filter((session) => session?.status === "working").length;

/** A turn ended when fewer sessions are working than before. */
export const turnEnded = (before: number, after: number) => after < before;

/** A response for another owner is dropped, so the current owner has no usage until a new call starts. */
export const retryAfterOwnerChange = (requestKey: string, currentKey: string) => requestKey !== currentKey;
