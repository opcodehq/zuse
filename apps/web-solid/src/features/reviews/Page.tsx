import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { RpcError } from "@/core/rpc";
import { state } from "@/core/store";

import { Icon } from "@/ui/Icon";
import { Button, Tabs, Spinner } from "@/ui/primitives";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  untrack,
  Show,
} from "solid-js";
import {
  active,
  stageLabel,
  findingPrompt,
  type Run,
  type Report,
  type Request,
  type Disposition,
} from "./model";

import "./reviews.css";
import "@/features/workspace/workspace.css";

const REVIEW_TABS = [
  { value: "findings", label: "Findings" },
  { value: "verification", label: "Verification" },
];
type Account = {
  id: string;
  harness: string;
  email?: string;
  displayName?: string;
  authKind?: string;
  switchable: boolean;
  active: boolean;
};
export function PullRequestReview(props: {
  url: string;
  deviceId?: string;
  head?: string;
  onAdd: (text: string, what: string) => void;
  onReport?: (report: Report | null, run: Run | null) => void;
  focusFinding?: string;
  initialRunId?: string;
  onOpenFiles: () => void;
}) {
  const device = () => props.deviceId ?? state.localDeviceId ?? "";
  const url = () => props.url;
  const [expanded, setExpanded] = createSignal(
    !!untrack(() => props.focusFinding),
  );
  const [backend, setBackend] = createSignal<"codex" | "claude">("codex");
  const [account, setAccount] = createSignal("");
  const [accounts, setAccounts] = createSignal<Account[]>([]);
  const [runs, setRuns] = createSignal<Run[]>([]);
  const [selected, setSelected] = createSignal<string | null>(
    untrack(() => props.initialRunId ?? null),
  );
  const [report, setReport] = createSignal<Report | null>(null);
  const [notice, setNotice] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [loading, setLoading] = createSignal(false);
  const [setup, setSetup] = createSignal<{
    installed: boolean;
    message?: string;
  } | null>(null);
  const [tab, setTab] = createSignal("findings");
  const [filter, setFilter] = createSignal("open");
  const [pending, setPending] = createSignal<Request | null>(null);
  const current = createMemo(() => runs().find((r) => r.id === selected()));
  const target = () => ({
    targetDeviceId: device() === state.localDeviceId ? null : device(),
  });
  const choices = createMemo(() =>
    accounts().filter(
      (a) =>
        a.harness === (backend() === "codex" ? "codex" : "claude-code") &&
        a.authKind !== "api-key" &&
        (a.switchable || a.active),
    ),
  );
  const accountAvailable = () =>
    !account() || choices().some((a) => a.id === account());
  const connected = () => state.connection.kind === "connected";
  let loaded = "";
  let polling = false;
  let settingsSeeded = false;
  let transport = untrack(() => state.transportGeneration);
  createEffect(
    () => state.transportGeneration,
    (value) => {
      if (transport !== value) {
        transport = value;
        setPending(null);
        setAccount("");

        setBusy(false);
      }
    },
  );
  const context = () => `${state.epoch}:${device()}`;
  async function detail(id: string, version?: number) {
    const fence = context();
    setLoading(true);
    try {
      const result = await rpc.call<{ run: Run; report: Report | null }>(
        M.GET_CODE_REVIEW,
        { ...target(), runId: id },
      );
      if (
        fence !== context() ||
        selected() !== id ||
        (version !== undefined && current()?.updatedAt !== version)
      )
        return;
      setReport(result.report);
      props.onReport?.(result.report, result.run);
      loaded = `${id}:${result.run.updatedAt}`;
    } catch (e) {
      if (fence === context() && selected() === id) setNotice(String(e));
    } finally {
      if (fence === context() && selected() === id) setLoading(false);
    }
  }
  async function refresh() {
    if (polling || !connected() || !device()) return;
    polling = true;
    const fence = context();
    try {
      const all = await rpc.call<Run[]>(M.LIST_CODE_REVIEWS, target());
      const rows = all.filter(
        (r) =>
          r.request.url.replace(/\/$/, "").toLowerCase() ===
          url().replace(/\/$/, "").toLowerCase(),
      );
      if (fence !== context()) return;
      setRuns(rows);
      if (!rows.length) props.onReport?.(null, null);
      if (!settingsSeeded && rows.length) {
        const seed = rows.find((r) => r.id === selected()) ?? rows[0];
        if (seed) {
          setBackend(seed.request.backend);
          setAccount(seed.request.accountId ?? "");
        }
        settingsSeeded = true;
      }
      if (!rows.some((r) => r.id === selected()))
        setSelected(rows[0]?.id ?? null);
      const admitted =
        pending() && rows.find((r) => r.id === pending()!.requestId);
      if (admitted) {
        setSelected(admitted.id);
        setPending(null);
      }
      const run = rows.find((r) => r.id === selected());
      if (
        run &&
        loaded !== `${run.id}:${run.updatedAt}` &&
        (!report() || active(run.stage))
      )
        void detail(run.id, run.updatedAt);
    } catch (e) {
      if (fence === context())
        setNotice(
          e instanceof Error
            ? e.message
            : "Couldn't load reviews. Update Zuse on the selected device.",
        );
    } finally {
      polling = false;
    }
  }
  createEffect(
    () => [device(), state.epoch, connected()],
    () =>
      untrack(() => {
        loaded = "";
        settingsSeeded = false;
        setRuns([]);
        setReport(null);
        setSelected(props.initialRunId ?? null);
        setAccounts([]);
        setNotice("");
        setSetup(null);
        const fence = context();
        void refresh();
        void rpc
          .call<{ installed: boolean; message?: string }>(
            M.GET_CODE_REVIEW_SETUP,
            target(),
          )
          .then((value) => {
            if (fence === context()) setSetup(value);
          })
          .catch(() => {
            if (fence === context())
              setSetup({
                installed: false,
                message: "Update Zuse on this runner to enable reviews.",
              });
          });
        if (connected() && device())
          void rpc
            .call<{ accounts: Account[] }>(M.LIST_AGENT_ACCOUNTS, {
              ...target(),
              forceUsage: false,
            })
            .then((value) => {
              if (fence === context()) setAccounts(value.accounts);
            })
            .catch(() => {});
        const timer = setInterval(() => {
          if (!document.hidden) void refresh();
        }, 1800);
        return () => clearInterval(timer);
      }),
  );
  createEffect(
    () => selected(),
    (id) =>
      untrack(() => {
        loaded = "";
        setReport(null);
        if (id) void detail(id);
      }),
  );
  createEffect(
    () => [props.focusFinding, report()] as const,
    ([id, value]) => {
      if (id && value) {
        setExpanded(true);
        setFilter("all");
        requestAnimationFrame(() =>
          document
            .getElementById(`finding-${id}`)
            ?.scrollIntoView({ block: "center" }),
        );
      }
    },
  );
  const select = (run: Run) => {
    setSelected(run.id);
    setTab("findings");
  };
  async function start(previous?: Run) {
    setExpanded(true);
    const request: Request = {
      requestId: crypto.randomUUID(),
      url: previous?.request.url ?? url().trim(),
      backend: previous?.request.backend ?? backend(),
      accountId: previous ? previous.request.accountId : account() || null,
      model: previous?.request.model ?? null,
    };
    const before = pending();
    if (
      before &&
      ["url", "backend", "accountId", "model"].every(
        (k) => before[k as keyof Request] === request[k as keyof Request],
      )
    )
      request.requestId = before.requestId;
    const fence = context();
    setPending(request);
    setBusy(true);
    setNotice("");
    try {
      const run = await rpc.call<Run>(M.START_CODE_REVIEW, {
        ...target(),
        ...request,
      });
      if (fence !== context()) return;
      setRuns([run, ...runs().filter((r) => r.id !== run.id)]);
      setSelected(run.id);
      setPending(null);
      setTab("findings");
    } catch (e) {
      if (fence === context())
        setNotice(
          e instanceof RpcError && e.outcomeUnknown
            ? "The connection dropped before confirmation. History will reconcile when you reconnect; retrying this request won't start a duplicate."
            : e instanceof Error
              ? e.message
              : "Couldn't start review.",
        );
    } finally {
      if (fence === context()) setBusy(false);
    }
  }
  async function action(method: string, params: Record<string, unknown>) {
    const fence = context();
    setNotice("");
    try {
      await rpc.call(method, { ...target(), ...params });
      if (fence === context()) {
        loaded = "";
        void refresh();
      }
    } catch (e) {
      if (fence === context())
        setNotice(e instanceof Error ? e.message : "Review action failed.");
    }
  }
  const findings = createMemo(
    () =>
      report()?.findings.filter(
        (f) =>
          filter() === "all" ||
          (current()?.triage[f.id] ?? "open") === filter(),
      ) ?? [],
  );

  return (
    <section class="pr-review" aria-label="Zuse Review">
      <header class="pr-review-heading">
        <button
          class="pr-review-toggle"
          type="button"
          aria-expanded={expanded() ? "true" : "false"}
          onClick={() => setExpanded(!expanded())}
        >
          <Icon name="eye" size={15} />
          <strong>Zuse Review</strong>
          <span class="ws-muted">
            {current() ? stageLabel(current()!) : "Not reviewed"}
          </span>
          <Icon name="alt-arrow-down" size={12} />
        </button>
        <Show
          when={!current() || !active(current()!.stage)}
          fallback={
            <Button
              size="sm"
              variant="ghost"
              onClick={() =>
                void action(M.CANCEL_CODE_REVIEW, { runId: current()!.id })
              }
            >
              Cancel review
            </Button>
          }
        >
          <Button
            size="sm"
            variant="ghost"
            disabled={
              busy() ||
              !connected() ||
              !accountAvailable() ||
              !setup()?.installed
            }
            onClick={() => void start()}
          >
            {busy()
              ? "Starting…"
              : pending()
                ? "Confirm review"
                : current()
                  ? "Review again"
                  : "Run review"}
          </Button>
        </Show>
      </header>
      <Show when={expanded()}>
        <details class="pr-review-settings">
          <summary>
            {backend() === "codex" ? "Codex" : "Claude"} ·{" "}
            {choices().find((a) => a.id === account())?.email ??
              choices().find((a) => a.id === account())?.displayName ??
              "Device login"}
            <span>Settings</span>
          </summary>
          <form
            class="review-start"
            onSubmit={(e) => {
              e.preventDefault();
              void start();
            }}
          >
            <label>
              Provider
              <select
                aria-label="Review provider"
                value={backend()}
                onChange={(e) => {
                  setBackend(e.currentTarget.value as "codex" | "claude");
                  setAccount("");
                }}
              >
                <option value="codex">Codex subscription</option>
                <option value="claude">Claude subscription</option>
              </select>
            </label>
            <label>
              Account
              <select
                aria-label="Review account"
                value={account()}
                onChange={(e) => setAccount(e.currentTarget.value)}
              >
                <option value="">Device login</option>
                <For each={choices()}>
                  {(a) => (
                    <option value={a.id}>
                      {a.email ?? a.displayName ?? a.id}
                    </option>
                  )}
                </For>
              </select>
            </label>
          </form>
        </details>
        <Show when={setup() && !setup()!.installed}>
          <p role="status" class="review-notice">
            {setup()?.message}
          </p>
        </Show>
        <Show when={!accountAvailable()}>
          <p role="alert" class="review-notice">
            The selected account is unavailable on this runner. Choose an
            account explicitly.
          </p>
        </Show>
        <Show when={notice()}>
          <p class="review-notice" role="alert">
            {notice()}
          </p>
        </Show>
        <div class="reviews-layout">
          <Show when={runs().length > 1}>
            <label class="pr-review-round">
              Review round
              <select
                aria-label="Review round"
                value={selected() ?? ""}
                onChange={(e) => {
                  const run = runs().find(
                    (r) => r.id === e.currentTarget.value,
                  );
                  if (run) select(run);
                }}
              >
                <For each={runs()}>
                  {(r) => (
                    <option value={r.id}>
                      {new Date(r.createdAt).toLocaleString()} · {stageLabel(r)}
                    </option>
                  )}
                </For>
              </select>
            </label>
          </Show>
          <main class="review-detail">
            <Show
              when={current()}
              fallback={
                <p class="reviews-help">
                  Review this pull request with your Codex or Claude
                  subscription.
                </p>
              }
            >
              {(run) => (
                <>
                  <Show
                    when={run().head && props.head && run().head !== props.head}
                  >
                    <p class="review-notice">
                      New commits since this review. Review again to check the
                      current changes.
                    </p>
                  </Show>
                  <Show when={run().head}>
                    <p class="reviews-help">
                      Reviewed <code>{run().head?.slice(0, 8)}</code>
                    </p>
                  </Show>
                  <Show when={active(run().stage)}>
                    <div class="review-progress" role="status">
                      <Spinner label="Review in progress" />
                      <span>
                        {stageLabel(run())}. Findings appear after verification.
                      </span>
                    </div>
                  </Show>
                  <Show when={run().error}>
                    <p role="alert" class="review-notice">
                      {run().error}
                    </p>
                  </Show>
                  <Show when={report()}>
                    {(r) => (
                      <>
                        <p class="review-summary">{r().summary}</p>
                        <Show when={run().stage !== "complete"}>
                          <p class="review-notice">
                            This review is incomplete. Zero findings does not
                            establish that the change is safe.
                          </p>
                        </Show>
                        <Show when={r().scorecard}>
                          {(s) => (
                            <p class="reviews-help">
                              {s().substantiated} substantiated · {s().refuted}{" "}
                              refuted · {s().unresolved} unresolved. Confidence
                              is uncalibrated; tests were not executed.
                            </p>
                          )}
                        </Show>
                        <Tabs
                          label="Review sections"
                          value={tab()}
                          onChange={setTab}
                          items={REVIEW_TABS}
                        />
                        <Show when={tab() === "findings"}>
                          <div class="review-filter">
                            <label>
                              Show{" "}
                              <select
                                aria-label="Filter review findings"
                                value={filter()}
                                onChange={(e) =>
                                  setFilter(e.currentTarget.value)
                                }
                              >
                                <option value="open">Open</option>
                                <option value="resolved">
                                  Resolved manually
                                </option>
                                <option value="irrelevant">Irrelevant</option>
                                <option value="all">All</option>
                              </select>
                            </label>
                          </div>
                          <Show
                            when={findings().length}
                            fallback={
                              <p class="review-empty">
                                {r().status === "complete"
                                  ? "No findings in this view. Review coverage and diagnostics before merging."
                                  : "No verified findings in this view. The review did not finish."}
                              </p>
                            }
                          >
                            <For each={findings()}>
                              {(f) => (
                                <article
                                  class="review-finding"
                                  id={`finding-${f.id}`}
                                >
                                  <div class="review-finding-heading">
                                    <span
                                      class={`review-severity ${f.candidate.severity}`}
                                    >
                                      {f.candidate.severity}
                                    </span>
                                    <h3>{f.candidate.title}</h3>
                                  </div>
                                  <p class="reviews-help">
                                    {f.candidate.location.path}:
                                    {f.candidate.location.start_line} ·{" "}
                                    {f.candidate.location.revision}
                                  </p>
                                  <p>{f.candidate.failure_scenario}</p>
                                  <p>
                                    <strong>Impact: </strong>
                                    {f.candidate.impact}
                                  </p>
                                  <p>
                                    <strong>Suggested fix: </strong>
                                    {f.candidate.suggested_fix}
                                  </p>
                                  <For each={f.candidate.evidence}>
                                    {(e) => (
                                      <details>
                                        <summary>
                                          {e.location.path}:
                                          {e.location.start_line} · Source
                                          evidence
                                        </summary>
                                        <pre>{e.excerpt}</pre>
                                      </details>
                                    )}
                                  </For>
                                  <footer>
                                    <label>
                                      Triage{" "}
                                      <select
                                        aria-label={`Triage ${f.candidate.title}`}
                                        value={run().triage[f.id] ?? "open"}
                                        onChange={(e) =>
                                          void action(M.TRIAGE_CODE_REVIEW, {
                                            runId: run().id,
                                            findingId: f.id,
                                            disposition: e.currentTarget
                                              .value as Disposition,
                                          })
                                        }
                                      >
                                        <option value="open">Open</option>
                                        <option value="resolved">
                                          Resolved manually
                                        </option>
                                        <option value="irrelevant">
                                          Irrelevant
                                        </option>
                                      </select>
                                    </label>
                                    <Button
                                      size="sm"
                                      variant="ghost"
                                      onClick={() =>
                                        props.onAdd(
                                          findingPrompt(run(), f),
                                          "Review finding",
                                        )
                                      }
                                    >
                                      Add to chat
                                    </Button>
                                    <Button
                                      size="sm"
                                      variant="ghost"
                                      disabled={
                                        !!props.head &&
                                        run().head !== props.head
                                      }
                                      onClick={() => props.onOpenFiles()}
                                    >
                                      View in Files
                                    </Button>
                                  </footer>
                                </article>
                              )}
                            </For>
                          </Show>
                        </Show>
                        <Show when={tab() === "verification"}>
                          <For each={r().quality?.hypotheses ?? []}>
                            {(h) => (
                              <article class="review-finding">
                                <h3>{h.candidate.title}</h3>
                                <strong>
                                  {h.assessment?.verdict ?? "Unverified"}
                                </strong>
                                <p>
                                  {h.validation_error ??
                                    h.assessment?.rationale}
                                </p>
                                <Show when={h.assessment}>
                                  <p>
                                    Reachability: {h.assessment?.reachability}
                                  </p>
                                  <p>
                                    Protections checked:{" "}
                                    {h.assessment?.protection_checks}
                                  </p>
                                </Show>
                              </article>
                            )}
                          </For>
                        </Show>
                        <details class="review-diagnostics">
                          <summary>Coverage and diagnostics</summary>
                          <For each={r().snapshot.skipped}>
                            {(s) => (
                              <p>
                                {s.path}: {s.reason}
                              </p>
                            )}
                          </For>
                          <For each={r().warnings}>{(w) => <p>{w}</p>}</For>
                          <p>
                            Findings and triage stay on this runner. They are
                            not automatically posted to GitHub or carried to
                            later review rounds.
                          </p>
                        </details>
                      </>
                    )}
                  </Show>
                  <Show when={!active(run().stage)}>
                    <Button
                      size="sm"
                      variant="ghost"
                      onClick={() => {
                        if (
                          window.confirm(
                            "Remove this review and its source report from this runner?",
                          )
                        )
                          void action(M.DELETE_CODE_REVIEW, {
                            runId: run().id,
                          });
                      }}
                    >
                      Remove from history
                    </Button>
                  </Show>
                  <Show when={loading() && !report() && !active(run().stage)}>
                    <Spinner label="Loading review report" />
                  </Show>
                </>
              )}
            </Show>
          </main>
        </div>
      </Show>
    </section>
  );
}
