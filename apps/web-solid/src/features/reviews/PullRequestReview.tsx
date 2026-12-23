// Zuse Review inside the pull request pane: one button, live progress while it runs, and the
// result posted to GitHub as a pull request review (so it lands in Feedback and the checks list).
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { RpcError } from "@/core/rpc";
import { state } from "@/core/store";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { IconButton, Menu, type MenuItem } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, For, Show, untrack } from "solid-js";
import { active, autoLine, backendName, findingLocation, openLine, outdated, resolvedFindings, samePr, severityLabel, statusLine, type AutoReview, type Backend, type Choice, type Detail, type Finding, type Request, type ReviewThread, type Run } from "./model";

import "./reviews.css";

type Account = { id: string; harness: string; email?: string; displayName?: string; authKind?: string; switchable: boolean; active: boolean };
type Setup = { installed: boolean; message?: string };

const CHOICE_KEY = "zuse.review.choice";
const openExternal = (url: string) => window.open(url, "_blank", "noopener,noreferrer");
const harnessOf = (backend: Backend) => (backend === "codex" ? "codex" : "claude-code");

function storedChoice(): Choice | null {
  try {
    const value = JSON.parse(localStorage.getItem(CHOICE_KEY) ?? "null") as Choice | null;
    return value && (value.backend === "codex" || value.backend === "claude") ? { backend: value.backend, accountId: value.accountId ?? null } : null;
  } catch {
    return null;
  }
}

export function PullRequestReview(props: {
  url: string;
  deviceId?: string;
  head?: string;
  /** GitHub review threads, so a finding resolved there counts as resolved here. */
  threads?: ReviewThread[] | null;
  onPosted?: () => void;
  onOpenFinding?: (finding: Finding) => void;
}) {
  const device = () => props.deviceId ?? state.localDeviceId ?? "";
  const target = () => ({ targetDeviceId: device() === state.localDeviceId ? null : device() });
  const connected = () => state.connection.kind === "connected";
  const [expanded, setExpanded] = createSignal(true);
  const [runs, setRuns] = createSignal<Run[]>([]);
  const [auto, setAuto] = createSignal<AutoReview | null>(null);
  const [setup, setSetup] = createSignal<Setup | null>(null);
  const [accounts, setAccounts] = createSignal<Account[]>([]);
  const [picked, setPicked] = createSignal<Choice | null>(storedChoice());
  const [starting, setStarting] = createSignal(false);
  const [notice, setNotice] = createSignal("");
  const latest = () => runs()[0];
  const [detail, setDetail] = createSignal<Detail | null>(null);
  const running = () => !!latest() && active(latest()!.stage);

  const usable = createMemo(() => accounts().filter((a) => a.authKind !== "api-key" && (a.switchable || a.active)));
  /** What the button will run with: the person's pick, else the last run's, else Codex on the device login. */
  const choice = createMemo<Choice>(() => {
    const base = picked() ?? (latest() ? { backend: latest()!.request.backend, accountId: latest()!.request.accountId } : { backend: "codex" as Backend, accountId: null });
    // A removed account quietly falls back to the device login rather than blocking the button.
    if (base.accountId && accounts().length && !usable().some((a) => a.id === base.accountId)) return { ...base, accountId: null };
    return base;
  });
  const accountName = (c: Choice) => {
    const a = c.accountId ? usable().find((x) => x.id === c.accountId) : usable().find((x) => x.harness === harnessOf(c.backend) && x.active);
    return a?.email ?? a?.displayName ?? "signed-in account";
  };
  const options = createMemo<Choice[]>(() =>
    (["codex", "claude"] as Backend[]).flatMap((backend): Choice[] => {
      const own = usable().filter((a) => a.harness === harnessOf(backend));
      return own.length ? own.map((a) => ({ backend, accountId: a.id })) : [{ backend, accountId: null }];
    }),
  );
  const isPicked = (c: Choice) => {
    const now = choice();
    if (now.backend !== c.backend) return false;
    if (now.accountId === c.accountId) return true;
    // The device login is the active account when it is listed.
    const activeId = usable().find((a) => a.harness === harnessOf(c.backend) && a.active)?.id;
    return (now.accountId ?? activeId) === (c.accountId ?? activeId);
  };
  const pick = (c: Choice) => {
    setPicked(c);
    try {
      localStorage.setItem(CHOICE_KEY, JSON.stringify(c));
    } catch {
      /* private mode */
    }
  };

  const context = () => `${state.epoch}:${device()}`;
  let polling = false;
  let lastSeen = "";
  let lastRefresh = 0;
  /** Pane reads asked for because a run read a newer commit than the pane shows, per run. */
  let caughtUp = { run: "", reads: 0 };
  async function refresh() {
    if (polling || !connected() || !device()) return;
    polling = true;
    lastRefresh = Date.now();
    const fence = context();
    try {
      const [value, automatic] = await Promise.all([
        rpc.call<Run[] | null>(M.LIST_CODE_REVIEWS, target()),
        // An older device has no automatic review.
        rpc.call<AutoReview | null>(M.GET_AUTO_REVIEW, { ...target(), url: props.url }).catch(() => null),
      ]);
      const rows = (Array.isArray(value) ? value : []).filter((r) => r?.request && samePr(r.request.url, props.url));
      if (fence !== context()) return;
      setRuns(rows);
      setAuto(automatic);
      // Refresh the pane once a run lands on GitHub so the posted comments show up in Feedback.
      const head = rows[0];
      const seen = head ? `${head.id}:${head.stage}` : "";
      const landed = lastSeen && seen !== lastSeen && head?.stage === "complete" && head.reviewUrl;
      if (head && caughtUp.run !== head.id) caughtUp = { run: head.id, reads: 0 };
      // A review can finish on a commit the pane hasn't read yet, and a read just after a push can still be the old one.
      const behind = head?.stage === "complete" && outdated(head, props.head) && caughtUp.reads < 3;
      if (behind) caughtUp.reads++;
      if (landed || behind) props.onPosted?.();
      lastSeen = seen;
    } catch {
      // An older device has no review methods; setup already explains that, so stay quiet here.
      if (fence === context()) setRuns([]);
    } finally {
      polling = false;
    }
  }

  createEffect(
    () => [device(), state.epoch, connected()] as const,
    () =>
      untrack(() => {
        setRuns([]);
        setAuto(null);
        setSetup(null);
        setAccounts([]);
        setNotice("");
        lastSeen = "";
        if (!connected() || !device()) return;
        const fence = context();
        void refresh();
        void rpc
          .call<Setup | null>(M.GET_CODE_REVIEW_SETUP, target())
          .then((value) => fence === context() && setSetup(value && typeof value.installed === "boolean" ? value : { installed: false, message: "Update Zuse on this device to run reviews." }))
          .catch(() => fence === context() && setSetup({ installed: false, message: "Update Zuse on this device to run reviews." }));
        void rpc
          .call<{ accounts: Account[] }>(M.LIST_AGENT_ACCOUNTS, { ...target(), forceUsage: false })
          .then((value) => fence === context() && setAccounts(Array.isArray(value?.accounts) ? value.accounts : []))
          .catch(() => {});
        // Fast while a run is live, slow otherwise; the check runs often so a new run is seen at once.
        const timer = setInterval(() => {
          if (!document.hidden && (running() || Date.now() - lastRefresh > 8000)) void refresh();
        }, 1500);
        return () => clearInterval(timer);
      }),
  );

  // The engine decides a finished run's findings; GitHub threads say which posted ones are resolved.
  let findingsFor = "";
  createEffect(
    () => (latest()?.stage === "complete" ? `${latest()!.id}:${latest()!.updatedAt}` : ""),
    (key) =>
      untrack(() => {
        if (key === findingsFor) return;
        findingsFor = key;
        setDetail(null);
        if (!key) return;
        const fence = context();
        void rpc
          .call<Detail | null>(M.GET_CODE_REVIEW, { ...target(), runId: latest()!.id })
          .then((value) => fence === context() && findingsFor === key && setDetail(Array.isArray(value?.findings) ? value : null))
          .catch(() => {});
      }),
  );
  const rows = () => detail()?.findings ?? [];
  const resolved = createMemo(() => resolvedFindings(props.threads));
  const stale = () => outdated(latest(), props.head);

  // A retry after an unconfirmed start reuses its ID, so it can't start a second review.
  let unconfirmed: Request | null = null;
  async function start() {
    if (starting() || running()) return;
    const c = choice();
    const request: Request =
      unconfirmed && unconfirmed.backend === c.backend && unconfirmed.accountId === c.accountId
        ? unconfirmed
        : { requestId: crypto.randomUUID(), url: props.url, backend: c.backend, accountId: c.accountId, model: null };
    const fence = context();
    setStarting(true);
    setNotice("");
    try {
      const run = await rpc.call<Run>(M.START_CODE_REVIEW, { ...target(), ...request });
      unconfirmed = null;
      if (fence !== context()) return;
      setRuns([run, ...runs().filter((r) => r.id !== run.id)]);
      lastSeen = `${run.id}:${run.stage}`;
    } catch (e) {
      if (fence !== context()) return;
      if (e instanceof RpcError && e.outcomeUnknown) {
        unconfirmed = request;
        setNotice("Lost the connection while starting. Press Review again; it won't start a duplicate.");
      } else setNotice(e instanceof Error ? e.message : "Couldn't start the review.");
    } finally {
      if (fence === context()) setStarting(false);
    }
  }
  async function cancel() {
    const run = latest();
    if (!run) return;
    try {
      await rpc.call(M.CANCEL_CODE_REVIEW, { ...target(), runId: run.id });
      void refresh();
    } catch (e) {
      setNotice(e instanceof Error ? e.message : "Couldn't cancel the review.");
    }
  }

  const menu = createMemo<MenuItem[]>(() => {
    const items: MenuItem[] = options().map((c) => ({
      label: `${backendName(c.backend)} · ${accountName(c)}`,
      icon: isPicked(c) ? "check" : c.backend === "codex" ? "codex-mark" : "claude-mark",
      onSelect: () => pick(c),
    }));
    if (latest()?.reviewUrl) items.push({ label: "", separator: true }, { label: "Open review on GitHub", icon: "arrow-up-right", onSelect: () => openExternal(latest()!.reviewUrl!) });
    if (running()) items.push({ label: "", separator: true }, { label: "Cancel review", icon: "stop", danger: true, onSelect: () => void cancel() });
    return items;
  });
  const disabled = () => starting() || running() || !connected() || setup()?.installed !== true;
  const error = () => notice() || (latest() && !active(latest()!.stage) ? latest()!.error : null);
  /** Why the button is off on this device; a plain note, not an error. */
  const note = () => (setup() && !setup()!.installed ? setup()!.message : null) ?? (running() ? null : auto()?.reason);
  const status = () => statusLine(latest(), props.head, auto());
  const line = (text: string) => [text, autoLine(auto(), latest(), props.head)].filter(Boolean).join(" · ");

  return (
    <section class="ws-pr-section pr-review" aria-label="Zuse Review">
      <div class="ws-pr-section-head">
        <button type="button" class="ws-pr-section-toggle" aria-expanded={expanded() ? "true" : "false"} onClick={() => setExpanded(!expanded())}>
          Zuse Review
          <Icon name={expanded() ? "alt-arrow-down" : "alt-arrow-right"} size={12} class="ws-faint" />
        </button>
        <div class="ws-grow" />
        <Show when={latest()?.reviewUrl}>
          {(href) => <IconButton icon="arrow-up-right" label="Open review on GitHub" size="sm" iconSize={12} onClick={() => openExternal(href())} />}
        </Show>
      </div>
      <Show when={expanded()}>
        <Show
          when={!running() && rows().length}
          fallback={
            <p class="pr-review-status" role="status">
              {line(status())}
            </p>
          }
        >
          <div class="pr-review-result" role="status">
            <p class="pr-review-headline">{detail()?.headline || status()}</p>
            <p class="pr-review-status">
              {line(openLine(rows(), resolved()) ?? status())}
              {stale() ? " · new commits since this review" : ""}
            </p>
          </div>
          <div class="pr-review-findings" role="list" aria-label="Review findings">
            <For each={rows()}>
              {(row) => (
                <button
                  type="button"
                  role="listitem"
                  class="pr-review-finding"
                  data-resolved={row.posted && resolved().has(row.id) ? "" : undefined}
                  data-unposted={row.posted ? undefined : ""}
                  onClick={() => props.onOpenFinding?.(row)}
                >
                  <span class="pr-review-finding-title">
                    <span class="pr-review-severity" data-severity={row.severity}>
                      {severityLabel(row.severity)}
                    </span>
                    <span class="ws-truncate">{row.title}</span>
                  </span>
                  <span class="pr-review-finding-where ws-truncate">{findingLocation(row)}</span>
                </button>
              )}
            </For>
          </div>
        </Show>
        <Show when={running() && latest()?.activity?.length}>
          <div class="pr-review-log" aria-label="Review progress">
            <For each={latest()?.activity ?? []}>{(line) => <p>{line}</p>}</For>
          </div>
        </Show>
        <div class="pr-review-run" data-running={running() ? "true" : undefined}>
          <button type="button" class="pr-review-go" disabled={disabled()} onClick={() => void start()}>
            <Show when={running() || starting()} fallback={<Icon name="zuse-logo" size={14} />}>
              <GlyphSpinner cell={1.75} decorative />
            </Show>
            {running() ? "Reviewing" : starting() ? "Starting" : latest() ? "Review again" : "Review"}
          </button>
          <Menu
            placement="bottom-end"
            items={menu()}
            trigger={(triggerProps) => (
              <button type="button" {...triggerProps} class="pr-review-more" aria-label="Review options">
                <Icon name="alt-arrow-down" size={12} />
              </button>
            )}
          />
        </div>
        <p class="pr-review-meta">
          {backendName(choice().backend)} · {accountName(choice())}
        </p>
        <Show when={error()}>
          <p class="pr-review-error" role="alert">
            {error()}
          </p>
        </Show>
        <Show when={!error() && note()}>
          <p class="pr-review-note">{note()}</p>
        </Show>
      </Show>
    </section>
  );
}
