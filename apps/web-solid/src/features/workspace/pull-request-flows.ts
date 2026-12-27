// Stacks and the merge queue as the engine reports them, and what each row says. The engine owns
// both; mirrors crates/protocol/src/pull_request_flows.rs.
export const CAPABILITY = "pull-request-flows-v1";

export type MergeService = "zuse" | "github";
export type MergeQueueState = "queued" | "updating" | "waitingForChecks" | "waitingForReview" | "merging" | "merged" | "removed";
export type RestackStep = "waiting" | "rebasing" | "done" | "conflict" | "skipped";

export interface StackEntry {
  number: number;
  title: string;
  url: string;
  headRefName: string;
  baseRefName: string;
  isDraft: boolean;
  /** Why it must be rebased; absent when it already contains the one below. */
  needsRestack?: string;
}

export interface PullRequestStack {
  repository: string;
  base: string;
  /** Top first. A pull request that isn't stacked is its only entry. */
  entries: StackEntry[];
  mergeService: MergeService;
  /** How the repository merges unless told otherwise. */
  mergeMethod?: MergeQueueEntry["method"];
}

export interface Restack {
  id: string;
  repository: string;
  state: "running" | "done" | "conflict" | "failed";
  /** Bottom first, the order they are rebased in. */
  items: { number: number; url: string; step: RestackStep }[];
  message?: string;
  chatId?: string;
  updatedAt: number;
}

export interface MergeQueueEntry {
  url: string;
  repository: string;
  number: number;
  title: string;
  headRefName?: string;
  /** The commit it was last seen at: why it left is about that one. */
  headRefOid?: string;
  state: MergeQueueState;
  position?: number;
  reason?: string;
  method: "squash" | "merge" | "rebase";
  service: MergeService;
  stack?: string;
  addedAt: number;
  updatedAt: number;
}

export interface PullRequestFlows {
  restacks: Restack[];
  /** In queue order, finished entries last. */
  queue: MergeQueueEntry[];
}

const STATE_LABELS: Record<MergeQueueState, string> = {
  queued: "Queued",
  updating: "Updating",
  waitingForChecks: "Waiting on checks",
  waitingForReview: "Awaiting review",
  merging: "Merging",
  merged: "Merged",
  removed: "Left the queue",
};
const STEP_LABELS: Record<RestackStep, string> = { waiting: "Waiting", rebasing: "Rebasing", done: "Restacked", conflict: "Conflict", skipped: "Not restacked" };

export type Tone = "running" | "success" | "danger" | "warning" | "merged" | "muted";
export interface RowStatus {
  label: string;
  tone: Tone;
  /** The full explanation, when there is one. */
  detail?: string;
}

export const finished = (entry: MergeQueueEntry) => entry.state === "merged" || entry.state === "removed";

/** "2nd in queue". */
export function place(position: number): string {
  const tens = position % 100;
  const suffix = tens > 10 && tens < 14 ? "th" : (["th", "st", "nd", "rd"][position % 10] ?? "th");
  return `${position}${suffix} in queue`;
}

export function queueStatus(entry: MergeQueueEntry): RowStatus {
  const label = entry.state === "queued" && entry.position ? place(entry.position) : STATE_LABELS[entry.state];
  const tone: Tone = entry.state === "merged" ? "merged" : entry.state === "removed" ? "danger" : entry.state === "updating" || entry.state === "merging" ? "running" : "muted";
  return { label, tone, detail: entry.reason };
}

export const queued = (flows: PullRequestFlows, url: string) => flows.queue.find((entry) => entry.url === url);

/** What is waiting to merge. Finished ones show on the pull request itself. */
export const repositoryQueue = (flows: PullRequestFlows, repository: string) =>
  flows.queue.filter((entry) => !finished(entry) && entry.repository.toLowerCase() === repository.toLowerCase());

/** The first of `members` that couldn't merge. The rest left with it. */
const firstRemoved = (members: MergeQueueEntry[]) => members.filter((entry) => entry.state === "removed").sort((a, b) => a.addedAt - b.addedAt || a.number - b.number)[0];

/**
 * Why a pull request, now at `head`, is no longer in the queue, for the lists it is in. Those that only left
 * with the one below have nothing of their own to say, and a new commit is a new start.
 */
export function removal(flows: PullRequestFlows, url: string, head?: string): string | null {
  const entry = queued(flows, url);
  if (!entry || entry.headRefOid !== head) return null;
  const members = entry.stack ? flows.queue.filter((other) => other.stack === entry.stack) : [entry];
  return firstRemoved(members) === entry ? (entry.reason ?? null) : null;
}

/** Whether `url` can queue on its own: what it is stacked on merges first. */
export function canQueue(stack: PullRequestStack, flows: PullRequestFlows, url: string): boolean {
  const own = queued(flows, url);
  if (own && own.state !== "removed") return false;
  const below = stack.entries[stack.entries.findIndex((entry) => entry.url === url) + 1];
  const waits = below && queued(flows, below.url);
  return !below || (!!waits && waits.state !== "removed");
}

/** The latest restack that touched the stack `url` is in: one that starts higher up doesn't list those below it. */
export function restackFor(flows: PullRequestFlows, url: string, stack: PullRequestStack | null): Restack | undefined {
  const urls = new Set([url, ...(stack?.entries ?? []).map((entry) => entry.url)]);
  return flows.restacks.filter((restack) => restack.items.some((item) => urls.has(item.url))).reduce<Restack | undefined>((latest, restack) => (!latest || restack.updatedAt >= latest.updatedAt ? restack : latest), undefined);
}

/** Whether there is a stack to show: one left alone keeps it while it needs a restack, or one is under way or stopped, until it merges or closes. */
export function stackShown(stack: PullRequestStack, flows: PullRequestFlows, url: string, open: boolean): boolean {
  const restack = restackFor(flows, url, stack);
  return stack.entries.length + (queued(flows, url)?.stack ? 1 : 0) > 1 || (open && (stack.entries.some((entry) => entry.needsRestack) || (!!restack && restack.state !== "done")));
}

export interface StackRow {
  number: number;
  title: string;
  url: string;
  state: "OPEN" | "MERGED";
  isDraft: boolean;
  branch: string;
  status?: RowStatus;
}

/**
 * The stack top first, each pull request once: the open ones, then those its merge already landed, in
 * the order they were stacked.
 */
export function stackRows(stack: PullRequestStack, flows: PullRequestFlows, url: string): StackRow[] {
  const own = queued(flows, url);
  const landed = (link: string) => queued(flows, link)?.state === "merged";
  const restack = restackFor(flows, url, stack);
  // The stack can still have one that has just merged.
  const rows: StackRow[] = stack.entries.filter((entry) => !landed(entry.url)).map((entry) => {
    const inQueue = queued(flows, entry.url);
    // On its own in the queue, its properties say so.
    const said = entry.url === url && !!inQueue && !inQueue.stack;
    const step = restack && restack.state !== "done" ? restack.items.find((item) => item.url === entry.url)?.step : undefined;
    let status: RowStatus | undefined;
    if (inQueue && !finished(inQueue)) status = said ? undefined : queueStatus(inQueue);
    else if (step && (restack!.state === "running" || step === "conflict"))
      status = { label: STEP_LABELS[step], tone: step === "rebasing" ? "running" : step === "conflict" ? "danger" : step === "done" ? "success" : "muted" };
    else if (entry.needsRestack) status = { label: "Needs restack", tone: "warning", detail: entry.needsRestack };
    return { number: entry.number, title: entry.title, url: entry.url, state: "OPEN", isDraft: entry.isDraft, branch: entry.headRefName, status };
  });
  // They were added from the bottom up.
  const members = own?.stack ? flows.queue.filter((entry) => entry.stack === own.stack).sort((a, b) => b.addedAt - a.addedAt || b.number - a.number) : [];
  const row = (entry: MergeQueueEntry): StackRow => ({ number: entry.number, title: entry.title, url: entry.url, state: entry.state === "merged" ? "MERGED" : "OPEN", isDraft: false, branch: entry.headRefName ?? "", status: queueStatus(entry) });
  // Once this one merged, GitHub no longer lists those above it.
  const above = landed(url) ? members.filter((entry) => !finished(entry) && !rows.some((shown) => shown.url === entry.url)) : [];
  return [...rows, ...above.map(row), ...members.filter((entry) => entry.state === "merged").map(row)];
}

/** What a restack finished no longer needs one, before the stack is read again. */
export function afterRestack(stack: PullRequestStack, restack: Restack): PullRequestStack {
  const done = new Set(restack.items.filter((item) => item.step === "done").map((item) => item.url));
  return { ...stack, entries: stack.entries.map((entry) => (done.has(entry.url) ? { ...entry, needsRestack: undefined } : entry)) };
}

/** A chat has the conflict and is working on it, so there is nothing else to do here. */
export function handedOver(stack: PullRequestStack, flows: PullRequestFlows, url: string): boolean {
  const restack = restackFor(flows, url, stack);
  const conflict = restack?.items.find((item) => item.step === "conflict");
  return restack?.state === "conflict" && !!restack.chatId && stack.entries.some((entry) => entry.url === conflict?.url);
}

export interface StackNote {
  text: string;
  tone: "danger" | "muted";
  chatId?: string;
  /** The pull request it can be cleared through, once nobody is on it. */
  clear?: string;
}

/** Why a restack or a merge of the stack stopped. How far one has come shows on the rows themselves. */
export function stackNote(stack: PullRequestStack, flows: PullRequestFlows, url: string): StackNote | null {
  const restack = restackFor(flows, url, stack);
  const group = queued(flows, url)?.stack;
  const members = group ? flows.queue.filter((entry) => entry.stack === group) : [];
  if (members.some((entry) => !finished(entry))) return null;
  const stopped = firstRemoved(members);
  if (restack && (!stopped || restack.updatedAt >= stopped.updatedAt)) {
    const resolving = handedOver(stack, flows, url);
    const item = restack.items.find((row) => row.step === "conflict") ?? restack.items[0];
    return restack.message ? { text: restack.message, tone: resolving ? "muted" : "danger", chatId: restack.chatId, clear: resolving ? undefined : item?.url } : null;
  }
  return stopped ? { text: `Stopped at #${stopped.number}: ${stopped.reason ?? "It left the queue"}.`, tone: "danger", clear: stopped.url } : null;
}

export interface StackActions {
  /** Why a restack is needed. */
  restack?: string;
  /**
   * The one button for merging the stack, which stays in place: "off" when it can't merge now (`why` unless the
   * stack itself says), "stop" to take out `url`, the lowest still waiting, and the rest with it.
   */
  merge?: { kind: "merge" } | { kind: "off"; why?: string } | { kind: "stop"; url?: string };
}

export function stackActions(stack: PullRequestStack, flows: PullRequestFlows, url: string): StackActions {
  const busy = restackFor(flows, url, stack)?.state === "running" || handedOver(stack, flows, url);
  const waiting = stack.entries.filter((entry) => { const row = queued(flows, entry.url); return !!row && !finished(row); }).length;
  const group = queued(flows, url)?.stack;
  const merging = flows.queue.filter((entry) => !finished(entry) && !!entry.stack && (entry.stack === group || stack.entries.some((pr) => pr.url === entry.url)));
  const draft = [...stack.entries].reverse().find((entry) => entry.isDraft);
  const merge = (): StackActions["merge"] => {
    if (merging.length) return { kind: "stop", url: merging.find((entry) => entry.state !== "merging")?.url };
    if (stack.entries.length < 2) return undefined;
    if (draft) return { kind: "off", why: `#${draft.number} is a draft` };
    return { kind: busy || waiting === stack.entries.length ? "off" : "merge" };
  };
  return { restack: busy || waiting ? undefined : [...stack.entries].reverse().find((entry) => entry.needsRestack)?.needsRestack, merge: merge() };
}

/** Changes to these mean the stack itself may have changed, so it is read again. */
export function stackKey(flows: PullRequestFlows, url: string, stack: PullRequestStack | null): string {
  const restack = restackFor(flows, url, stack);
  const group = queued(flows, url)?.stack;
  const merged = flows.queue.filter((entry) => entry.url === url || (group && entry.stack === group)).map((entry) => `${entry.number}:${finished(entry) ? entry.state : ""}`);
  return JSON.stringify([restack?.id, restack?.state, merged]);
}
