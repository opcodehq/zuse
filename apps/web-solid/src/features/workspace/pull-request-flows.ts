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
  number?: number;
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

/** Why a pull request is no longer in the queue, for the lists it is in. */
export function removalText(entry: MergeQueueEntry | undefined): string | null {
  if (entry?.state !== "removed") return null;
  return entry.reason ? `Left the queue: ${entry.reason}` : "Left the queue";
}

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
    const step = restack && restack.state !== "done" ? restack.items.find((item) => item.url === entry.url)?.step : undefined;
    let status: RowStatus | undefined;
    if (inQueue && !finished(inQueue)) status = queueStatus(inQueue);
    else if (step && (restack!.state === "running" || step === "conflict"))
      status = { label: STEP_LABELS[step], tone: step === "rebasing" ? "running" : step === "conflict" ? "danger" : step === "done" ? "success" : "muted" };
    else if (entry.needsRestack) status = { label: "Needs restack", tone: "warning", detail: entry.needsRestack };
    else if (inQueue) status = queueStatus(inQueue);
    return { number: entry.number, title: entry.title, url: entry.url, state: "OPEN", isDraft: entry.isDraft, branch: entry.headRefName, status };
  });
  // They were added from the bottom up.
  const members = own?.stack ? flows.queue.filter((entry) => entry.stack === own.stack).sort((a, b) => b.addedAt - a.addedAt || b.number - a.number) : [];
  const row = (entry: MergeQueueEntry): StackRow => ({ number: entry.number, title: entry.title, url: entry.url, state: entry.state === "merged" ? "MERGED" : "OPEN", isDraft: false, branch: "", status: queueStatus(entry) });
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
  tone: "danger" | "warning" | "muted";
  chatId?: string;
}

/** What is under the stack: why it needs attention, how far a merge has come, or why it can't start. */
export function stackNote(stack: PullRequestStack, flows: PullRequestFlows, url: string): StackNote | null {
  const note = progressNote(stack, flows, url);
  const blocked = stackActions(stack, flows, url).blocked;
  if (!blocked) return note;
  return note ? { ...note, text: `${note.text} ${blocked}` } : { text: blocked, tone: "muted" };
}

function progressNote(stack: PullRequestStack, flows: PullRequestFlows, url: string): StackNote | null {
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
  if (restack && restack.state !== "done" && restack.message && restack.updatedAt >= newest) return { text: restack.message, tone: handedOver(stack, flows, url) ? "muted" : "danger", chatId: restack.chatId };
  if (stopped && (!restack || newest > restack.updatedAt)) return { text: `Stopped at #${stopped.number}: ${stopped.reason ?? "It left the queue"}.`, tone: "danger" };
  const behind = [...stack.entries].reverse().find((entry) => entry.needsRestack);
  return behind ? { text: `#${behind.number} needs a restack: ${behind.needsRestack}.`, tone: "warning" } : null;
}

export interface StackActions {
  restack: boolean;
  merge: boolean;
  /** The stack is merging, so it can't be started again. */
  merging: boolean;
  /** Why the stack can't be merged when nothing else is under way. */
  blocked?: string;
}

export function stackActions(stack: PullRequestStack, flows: PullRequestFlows, url: string): StackActions {
  const busy = restackFor(flows, url, stack)?.state === "running" || handedOver(stack, flows, url);
  const waiting = stack.entries.filter((entry) => { const row = queued(flows, entry.url); return !!row && !finished(row); }).length;
  const group = queued(flows, url)?.stack;
  const merging = flows.queue.some((entry) => !finished(entry) && !!entry.stack && (entry.stack === group || stack.entries.some((pr) => pr.url === entry.url)));
  const mergeable = stack.entries.length > 1 && !busy && !merging && waiting < stack.entries.length;
  const draft = [...stack.entries].reverse().find((entry) => entry.isDraft);
  return {
    restack: stack.entries.some((entry) => entry.needsRestack) && !busy && !waiting,
    merge: mergeable && !draft,
    merging,
    blocked: mergeable && !waiting && draft ? `#${draft.number} is a draft, so the stack can't merge yet.` : undefined,
  };
}

/** Changes to these mean the stack itself may have changed, so it is read again. */
export function stackKey(flows: PullRequestFlows, url: string, stack: PullRequestStack | null): string {
  const restack = restackFor(flows, url, stack);
  const group = queued(flows, url)?.stack;
  const merged = flows.queue.filter((entry) => entry.url === url || (group && entry.stack === group)).map((entry) => `${entry.number}:${finished(entry) ? entry.state : ""}`);
  return JSON.stringify([restack?.id, restack?.state, merged]);
}
