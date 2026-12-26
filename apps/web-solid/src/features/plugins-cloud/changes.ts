// What changed in the signed-in account, as the service says it: one feed for the whole page. A view reads again when
// something it shows changed, never on a timer, so an open page with nothing new asks for nothing (EGRESS-4).
import { createEffect, createRoot, createSignal } from "solid-js";
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { bound, owner, ownerKey } from "./account";
import { readFrame, type Frame } from "./change-frame";

export type ChangeKind = "workspace" | "conversation" | "connection" | "authentication" | "github" | "environment"
  | "task-command-queue" | "task-command-progress" | "machine-image" | "billing" | "computer-request" | "pull-request";

/** Changes that come together are read once. */
const SETTLE = 250;
/** Even a working feed is not trusted for longer than this without a read. */
const TRUST = 5 * 60_000;
const RETRY = [1_000, 2_000, 5_000, 15_000, 30_000];

const followers = new Set<(kinds: ReadonlySet<string> | "all") => void>();
/** Whether changes arrive. While they don't, followers read on their fallback timer. */
const [live, setLive] = createSignal(false);
export const changesLive = live;

let feed: { cancel(): void } | undefined;
let retry: ReturnType<typeof setTimeout> | undefined;
let failures = 0;
let heard: string | null = null;
function open() {
  feed?.cancel();
  feed = undefined;
  clearTimeout(retry);
  setLive(false);
  const who = owner();
  if (!who || state.connection.kind !== "connected") return;
  const key = ownerKey(who);
  const mine = rpc.subscribe<{ accountId?: string; data?: Frame }>(M.CLOUD_EVENTS, bound(who), item => {
    if (key !== ownerKey(owner()) || item?.accountId !== who.accountId || !item.data) return;
    failures = 0;
    const { live: works, changed } = readFrame(item.data, heard === key);
    heard = key;
    if (works !== undefined) setLive(works);
    if (changed) for (const follower of followers) follower(changed);
  }, () => {
    if (feed !== mine) return;
    setLive(false);
    retry = setTimeout(open, RETRY[Math.min(failures++, RETRY.length - 1)]);
  });
  feed = mine;
}
createRoot(() => createEffect(() => ownerKey(owner()), (key, previous) => { if (key !== previous) open(); }));
onConnected(() => { failures = 0; open(); });

/**
 * Runs `read` when one of `kinds` changed. While the feed is down it runs every `fallback` ms instead. A hidden page
 * reads nothing and catches up once when it is shown. The first read is the caller's. `trust`: how long a working feed
 * is believed without a read.
 */
export function followChanges(kinds: readonly ChangeKind[], read: () => void, fallback: number, trust = TRUST): () => void {
  let settle: ReturnType<typeof setTimeout> | undefined;
  let missed = false;
  let last = Date.now();
  const run = () => {
    clearTimeout(settle);
    settle = undefined;
    if (document.hidden) { missed = true; return; }
    missed = false;
    last = Date.now();
    read();
  };
  const follower = (changed: ReadonlySet<string> | "all") => {
    if (changed === "all" || kinds.some(kind => changed.has(kind))) settle ??= setTimeout(run, SETTLE);
  };
  const due = () => Date.now() - last >= (live() ? trust : fallback);
  const timer = setInterval(() => { if (!document.hidden && due()) run(); }, Math.min(fallback, 15_000));
  const shown = () => { if (!document.hidden && (missed || due())) run(); };
  followers.add(follower);
  document.addEventListener("visibilitychange", shown);
  return () => {
    followers.delete(follower);
    clearInterval(timer);
    clearTimeout(settle);
    document.removeEventListener("visibilitychange", shown);
  };
}
