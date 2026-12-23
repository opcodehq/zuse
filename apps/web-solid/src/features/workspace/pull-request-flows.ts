// Stacks and the merge queue as the engine reports them, and what each row says. The engine owns
// both; mirrors crates/protocol/src/pull_request_flows.rs.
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
  number?: number;
  mergeService: MergeService;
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
  waitingForChecks: "Waiting for checks",
  waitingForReview: "Waiting for review",
  merging: "Merging",
  merged: "Merged",
  removed: "Removed",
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
export const serviceName = (service: MergeService) => (service === "github" ? "GitHub's merge queue" : "Zuse merge queue");

export function queueStatus(entry: MergeQueueEntry): RowStatus {
  const label = entry.state === "queued" && entry.position ? `Queued, number ${entry.position}` : STATE_LABELS[entry.state];
  const tone: Tone = entry.state === "merged" ? "merged" : entry.state === "removed" ? "danger" : entry.state === "updating" || entry.state === "merging" ? "running" : "muted";
  return { label, tone, detail: entry.reason };
}

export const queued = (flows: PullRequestFlows, url: string) => flows.queue.find((entry) => entry.url === url);

export const repositoryQueue = (flows: PullRequestFlows, repository: string) =>
  flows.queue.filter((entry) => entry.repository.toLowerCase() === repository.toLowerCase());

/** The latest restack that touched the stack `url` is in: one that starts higher up doesn't list those below it. */
export function restackFor(flows: PullRequestFlows, url: string, stack: PullRequestStack | null): Restack | undefined {
  const urls = new Set([url, ...(stack?.entries ?? []).map((entry) => entry.url)]);
  return flows.restacks.filter((restack) => restack.items.some((item) => urls.has(item.url))).reduce<Restack | undefined>((latest, restack) => (!latest || restack.updatedAt >= latest.updatedAt ? restack : latest), undefined);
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
 * The stack top first, with those one "Merge stack" already merged kept below the open ones, so its
 * progress reads as one list.
 */
export function stackRows(stack: PullRequestStack, flows: PullRequestFlows, url: string): StackRow[] {
  const urls = new Set(stack.entries.map((entry) => entry.url));
  const group = queued(flows, url)?.stack;
  const restack = restackFor(flows, url, stack);
  const rows: StackRow[] = stack.entries.map((entry) => {
    const inQueue = queued(flows, entry.url);
    const step = restack && restack.state !== "done" ? restack.items.find((item) => item.url === entry.url)?.step : undefined;
    let status: RowStatus | undefined;
    if (inQueue && !finished(inQueue)) status = queueStatus(inQueue);
    else if (step && (restack!.state === "running" || step === "conflict"))
      status = { label: STEP_LABELS[step], tone: step === "rebasing" ? "running" : step === "conflict" ? "danger" : step === "done" ? "success" : "muted" };
    else if (entry.needsRestack) status = { label: "Needs restack", tone: "warning", detail: entry.needsRestack };
    else if (inQueue) status = queueStatus(inQueue);
    return { number: entry.number, title: entry.title, url: entry.url, state: "OPEN", isDraft: entry.isDraft, branch: entry.headRefName, status };
  });
  const merged = group ? flows.queue.filter((entry) => entry.stack === group && entry.state === "merged" && !urls.has(entry.url)) : [];
  // Bottom merged first, so the latest one sits right under the open ones.
  merged.sort((a, b) => b.updatedAt - a.updatedAt || b.number - a.number);
  return [...rows, ...merged.map((entry): StackRow => ({ number: entry.number, title: entry.title, url: entry.url, state: "MERGED", isDraft: false, branch: "", status: queueStatus(entry) }))];
}

/** What a restack finished no longer needs one, before the stack is read again. */
export function afterRestack(stack: PullRequestStack, restack: Restack): PullRequestStack {
  const done = new Set(restack.items.filter((item) => item.step === "done").map((item) => item.url));
  return { ...stack, entries: stack.entries.map((entry) => (done.has(entry.url) ? { ...entry, needsRestack: undefined } : entry)) };
}

/** The one sentence under the stack: why it needs attention, or how far a merge has come. */
export function stackNote(stack: PullRequestStack, flows: PullRequestFlows, url: string): { text: string; tone: "danger" | "warning" | "muted"; chatId?: string } | null {
  const restack = restackFor(flows, url, stack);
  if (restack?.state === "running") return null;
  const group = queued(flows, url)?.stack;
  const members = group ? flows.queue.filter((entry) => entry.stack === group) : [];
  const merged = members.filter((entry) => entry.state === "merged").length;
  const active = members.filter((entry) => !finished(entry));
  if (active.length) return { text: `Merging from the bottom up. ${merged} of ${members.length} merged.`, tone: "muted" };
  // The first that couldn't merge explains the rest, which left because of it.
  const stopped = members.filter((entry) => entry.state === "removed").sort((a, b) => a.number - b.number)[0];
  const newest = Math.max(0, ...members.map((entry) => entry.updatedAt));
  if (restack && restack.state !== "done" && restack.message && restack.updatedAt >= newest) return { text: restack.message, tone: "danger", chatId: restack.chatId };
  if (stopped && (!restack || newest > restack.updatedAt)) return { text: `Stopped at #${stopped.number}: ${stopped.reason ?? "It left the queue."}`, tone: "danger" };
  const behind = [...stack.entries].reverse().find((entry) => entry.needsRestack);
  return behind ? { text: `#${behind.number} needs a restack: ${behind.needsRestack}.`, tone: "warning" } : null;
}

export interface StackActions {
  restack: boolean;
  merge: boolean;
  /** Why the stack can't be merged now, as a hint on the disabled control. */
  blocked?: string;
}

export function stackActions(stack: PullRequestStack, flows: PullRequestFlows, url: string): StackActions {
  const running = restackFor(flows, url, stack)?.state === "running";
  const merging = stack.entries.some((entry) => { const row = queued(flows, entry.url); return !!row && !finished(row); });
  const behind = stack.entries.some((entry) => entry.needsRestack);
  const draft = [...stack.entries].reverse().find((entry) => entry.isDraft);
  return {
    restack: behind && !running && !merging,
    merge: stack.entries.length > 1 && !running && !stack.entries.every((entry) => { const row = queued(flows, entry.url); return !!row && !finished(row); }),
    blocked: draft ? `#${draft.number} is a draft.` : undefined,
  };
}

/** Changes to these mean the stack itself may have changed, so it is read again. */
export function stackKey(flows: PullRequestFlows, url: string, stack: PullRequestStack | null): string {
  const restack = restackFor(flows, url, stack);
  const group = queued(flows, url)?.stack;
  const merged = flows.queue.filter((entry) => entry.url === url || (group && entry.stack === group)).map((entry) => `${entry.number}:${finished(entry) ? entry.state : ""}`);
  return JSON.stringify([restack?.id, restack?.state, merged]);
}
