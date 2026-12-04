import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { RpcError } from "@/core/rpc";
import { state } from "@/core/store";
import { navigate, view } from "@/core/view";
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
  prLabel,
  findingPrompt,
  type Run,
  type Report,
  type Request,
  type Disposition,
} from "./model";
import { draftFor, setDraft, focusComposer } from "@/features/composer/drafts";
import { DiffView } from "@/features/workspace/DiffView";
import { parsePatch } from "@/features/workspace/diff";
import "./reviews.css";
import "@/features/workspace/workspace.css";

const REVIEW_TABS = [
  { value: "findings", label: "Findings" },
  { value: "changes", label: "Changes" },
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
export function ReviewsPage() {
  const route = () => (view.route.kind === "reviews" ? view.route : undefined);
  const [device, setDevice] = createSignal(
    untrack(() => route()?.deviceId ?? state.localDeviceId ?? ""),
  );
  const [url, setUrl] = createSignal(untrack(() => route()?.url ?? ""));
  const [backend, setBackend] = createSignal<"codex" | "claude">("codex");
  const [account, setAccount] = createSignal("");
  const [accounts, setAccounts] = createSignal<Account[]>([]);
  const [runs, setRuns] = createSignal<Run[]>([]);
  const [selected, setSelected] = createSignal<string | null>(null);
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
  let transport = untrack(() => state.transportGeneration);
  createEffect(
    () => state.transportGeneration,
    (value) => {
      if (transport !== value) {
        transport = value;
        setPending(null);
        setAccount("");
        setUrl("");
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
      const rows = await rpc.call<Run[]>(M.LIST_CODE_REVIEWS, target());
      if (fence !== context()) return;
      setRuns(rows);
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
        setRuns([]);
        setReport(null);
        setSelected(null);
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
    () => route()?.url,
    (value) => {
      if (value) setUrl(value);
    },
  );
  const select = (run: Run) => {
    setSelected(run.id);
    setTab("findings");
  };
  async function start(previous?: Run) {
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
    <section class="reviews-page" aria-label="Zuse Review">
      <header class="reviews-heading">
        <div>
          <p class="reviews-eyebrow">ZUSE REVIEW</p>
          <h1>Review the change. Follow the evidence.</h1>
          <p>
            Review a GitHub pull request with your Codex or Claude subscription.
          </p>
        </div>
        <label>
          Runner
          <select
            aria-label="Review runner"
            value={device()}
            onChange={(e) => {
              setDevice(e.currentTarget.value);
              setAccount("");
              setPending(null);
              setBusy(false);
            }}
          >
            <For each={Object.values(state.devices)}>
              {(d) => (
                <option value={d.id}>
                  {d.name}
                  {d.id === state.localDeviceId ? " · This device" : ""}
                </option>
              )}
            </For>
          </select>
        </label>
      </header>
      <form
        class="review-start"
        onSubmit={(e) => {
          e.preventDefault();
          void start();
        }}
      >
        <label class="review-url">
          Pull request
          <input
            aria-label="Pull request to review"
            placeholder="https://github.com/owner/repository/pull/123"
            value={url()}
            onInput={(e) => setUrl(e.currentTarget.value)}
            required
          />
        </label>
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
                <option value={a.id}>{a.email ?? a.displayName ?? a.id}</option>
              )}
            </For>
          </select>
        </label>
        <Button
          type="submit"
          disabled={
            busy() ||
            !connected() ||
            !device() ||
            !accountAvailable() ||
            !setup()?.installed
          }
        >
          {busy() ? "Starting…" : pending() ? "Confirm review" : "Run review"}
        </Button>
      </form>
      <p class="reviews-help">
        Runs on the selected device and continues when you leave this page.
        GitHub access and the private review runner must be installed there.
        Automatic reviews on new pushes are not enabled.
      </p>
      <Show when={setup() && !setup()!.installed}>
        <p role="status" class="review-notice">
          {setup()?.message}
        </p>
      </Show>
      <Show when={!accountAvailable()}>
        <p role="alert" class="review-notice">
          The selected account is unavailable on this runner. Choose an account
          explicitly.
        </p>
      </Show>
      <Show when={notice()}>
        <p class="review-notice" role="alert">
          {notice()}
        </p>
      </Show>
      <div class="reviews-layout">
        <aside class="reviews-history">
          <h2>
            Review history <span>{runs().length}</span>
          </h2>
          <Show
            when={runs().length}
            fallback={
              <div class="review-empty">
                <Icon name="pull-request" size={28} />
                <p>Your reviews will appear here.</p>
              </div>
            }
          >
            <For each={runs()} keyed={(r) => r.id}>
              {(run) => (
                <button
                  class="review-history-row"
                  aria-pressed={selected() === run().id ? "true" : "false"}
                  onClick={() => select(run())}
                >
                  <strong>{prLabel(run().request.url)}</strong>
                  <span class={active(run().stage) ? "review-running" : ""}>
                    {stageLabel(run())}
                  </span>
                  <small>
                    {new Date(run().createdAt).toLocaleString()} ·{" "}
                    {run().request.backend}
                  </small>
                </button>
              )}
            </For>
          </Show>
        </aside>
        <main class="review-detail">
          <Show
            when={current()}
            fallback={
              <div class="review-empty">
                <Icon name="eye" size={34} />
                <h2>A second set of eyes on your pull request</h2>
                <p>
                  Paste a PR above, or select a review to inspect its findings
                  and verification.
                </p>
              </div>
            }
          >
            {(run) => (
              <>
                <header class="review-run-header">
                  <div>
                    <a
                      href={run().request.url}
                      target="_blank"
                      rel="noopener noreferrer"
                    >
                      {prLabel(run().request.url)} ↗
                    </a>
                    <h2 aria-live="polite">{stageLabel(run())}</h2>
                    <Show when={run().head}>
                      <code>{run().head?.slice(0, 12)}</code>
                    </Show>
                  </div>
                  <Show
                    when={active(run().stage)}
                    fallback={
                      <Button
                        disabled={busy() || !connected() || !setup()?.installed}
                        onClick={() => void start(run())}
                      >
                        Run again on latest head
                      </Button>
                    }
                  >
                    <Button
                      variant="ghost"
                      onClick={() =>
                        void action(M.CANCEL_CODE_REVIEW, { runId: run().id })
                      }
                    >
                      Cancel review
                    </Button>
                  </Show>
                </header>
                <Show when={active(run().stage)}>
                  <div class="review-progress" role="status">
                    <Spinner label="Review in progress" />
                    <span>
                      {stageLabel(run())}. Findings appear after verification.
                    </span>
                  </div>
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
                        void action(M.DELETE_CODE_REVIEW, { runId: run().id });
                    }}
                  >
                    Remove from history
                  </Button>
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
                            refuted · {s().unresolved} unresolved. Confidence is
                            uncalibrated; tests were not executed.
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
                              onChange={(e) => setFilter(e.currentTarget.value)}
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
                                    onClick={() => {
                                      const id = view.selectedChatId ?? "";
                                      setDraft(id, {
                                        text: [
                                          draftFor(id).text,
                                          findingPrompt(run(), f),
                                        ]
                                          .filter(Boolean)
                                          .join("\n\n"),
                                      });
                                      navigate({ kind: "chat" });
                                      queueMicrotask(focusComposer);
                                    }}
                                  >
                                    Add to chat
                                  </Button>
                                  <a
                                    href={`${run().request.url}/files`}
                                    target="_blank"
                                    rel="noopener noreferrer"
                                  >
                                    Open PR diff ↗
                                  </a>
                                </footer>
                              </article>
                            )}
                          </For>
                        </Show>
                      </Show>
                      <Show when={tab() === "changes"}>
                        <div class="review-changes">
                          <DiffView
                            label="Reviewed changes"
                            files={parsePatch(r().snapshot.patch)}
                            annotations={r().findings.map((f) => ({
                              id: f.id,
                              path: f.candidate.location.path,
                              revision: f.candidate.location.revision,
                              line: f.candidate.location.start_line,
                              title: f.candidate.title,
                            }))}
                            onFinding={(id) => {
                              setTab("findings");
                              setFilter("all");
                              queueMicrotask(() =>
                                document
                                  .getElementById(`finding-${id}`)
                                  ?.scrollIntoView({
                                    block: "center",
                                    behavior: "smooth",
                                  }),
                              );
                            }}
                          />
                        </div>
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
                                {h.validation_error ?? h.assessment?.rationale}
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
                          Findings and triage stay on this runner. They are not
                          automatically posted to GitHub or carried to later
                          review rounds.
                        </p>
                      </details>
                    </>
                  )}
                </Show>
                <Show when={loading() && !report() && !active(run().stage)}>
                  <Spinner label="Loading review report" />
                </Show>
              </>
            )}
          </Show>
        </main>
      </div>
    </section>
  );
}
