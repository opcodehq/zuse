// Pull requests: what Zuse Review does by itself (crates/ui/src/settings/pull_requests.rs). The engine keeps
// these settings and starts the reviews, so desktop shows and changes the same ones.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { createEffect, createMemo, createSignal, For, Show, untrack } from "solid-js";
import { data, loadAccounts, loadModels, message } from "../data";
import { t } from "../i18n";
import { Card, ErrorStrip, Group, Row, SectionTitle, Select, Switch, WarningStrip } from "../widgets";

type Backend = "codex" | "claude";
interface Repository {
  repository: string;
  autoReview?: boolean;
  fixReviewFindings?: boolean;
}
interface ReviewSettings {
  autoReview: boolean;
  fixReviewFindings: boolean;
  reviewBackend: Backend;
  reviewAccountId: string | null;
  reviewModel: string | null;
  repositories: Repository[];
}
interface View {
  settings: ReviewSettings;
  knownRepositories: string[];
}
type Flag = "autoReview" | "fixReviewFindings";
type Choice = "inherit" | "on" | "off";

const harnessOf = (backend: Backend) => (backend === "codex" ? "codex" : "claude-code");
const backendName = (backend: Backend) => (backend === "codex" ? "Codex" : "Claude");

export function PullRequests() {
  const [value, setValue] = createSignal<View | null>(null);
  const [setup, setSetup] = createSignal<{ installed: boolean; message?: string } | null>(null);
  const [error, setError] = createSignal<string | null>(null);

  const connected = () => state.connection.kind === "connected";
  createEffect(
    () => [state.epoch, connected()] as const,
    ([, ready]) =>
      untrack(() => {
        if (!ready) return;
        void rpc.call<View>(M.GET_REVIEW_SETTINGS, {}).then((next) => (setValue(next), setError(null)), (e) => setError(message(e)));
        void rpc.call<{ installed: boolean; message?: string }>(M.GET_CODE_REVIEW_SETUP, {}).then(setSetup, () => setSetup(null));
        void loadAccounts(false);
      }),
  );
  createEffect(
    () => value()?.settings.reviewBackend,
    (backend) => { if (backend) void loadModels(harnessOf(backend)); },
  );

  const change = async (patch: Record<string, unknown>) => {
    try {
      setValue(await rpc.call<View>(M.SET_REVIEW_SETTINGS, patch));
      setError(null);
    } catch (e) {
      setError(message(e));
    }
  };

  /** Subscription accounts only: an API key would bill per token. */
  const accounts = createMemo(() =>
    (["codex", "claude"] as Backend[]).flatMap((backend) => {
      const own = (data.accounts?.accounts ?? []).filter((a) => a.harness === harnessOf(backend) && a.authKind !== "api-key" && (a.switchable || a.active));
      return own.length
        ? own.map((a) => ({ value: `${backend}:${a.id}`, label: `${backendName(backend)} · ${a.email ?? a.displayName ?? "saved account"}`, active: a.active }))
        : [{ value: `${backend}:`, label: `${backendName(backend)} · this computer's login`, active: true }];
    }),
  );
  const account = (s: ReviewSettings) =>
    (accounts().find((a) => a.value === `${s.reviewBackend}:${s.reviewAccountId ?? ""}`)
      // The computer's own login is the active account when it is listed.
      ?? accounts().find((a) => !s.reviewAccountId && a.active && a.value.startsWith(`${s.reviewBackend}:`)))?.value;
  const models = (s: ReviewSettings) => [
    { value: "default", label: "Account default" },
    ...(data.models[harnessOf(s.reviewBackend)] ?? []).map((m) => ({ value: m.id, label: m.label })),
  ];
  const reviewer = (backend: Backend, accountId: string | null, model: string | null) => change({ reviewer: { backend, accountId, model } });

  const own = (s: ReviewSettings, repository: string) => s.repositories.find((r) => r.repository.toLowerCase() === repository.toLowerCase());
  const choice = (entry: Repository | undefined, flag: Flag): Choice => (entry?.[flag] === undefined ? "inherit" : entry[flag] ? "on" : "off");
  const choose = (s: ReviewSettings, repository: string, flag: Flag, next: Choice) => {
    const entry: Repository = { ...own(s, repository), repository };
    if (next === "inherit") delete entry[flag];
    else entry[flag] = next === "on";
    void change({ repository: entry });
  };

  // Off and unavailable means there is nothing to set up here yet; on and unavailable stays, so it can be turned off.
  const shown = createMemo(() => {
    const v = value();
    if (!v || !setup()) return null;
    const used = v.settings.autoReview || v.settings.fixReviewFindings || v.settings.repositories.length > 0;
    return setup()!.installed || used ? v : null;
  });

  return (
    <>
      <SectionTitle title={t("native-pull_requests", "Pull requests")} description="What Zuse does once a chat opens a pull request." />
      <div class="st-stack">
        <Show when={error()}>{(text) => <ErrorStrip>{text()}</ErrorStrip>}</Show>
        <Show when={setup() && !setup()!.installed}>
          <WarningStrip>{setup()!.message ?? "Zuse Review isn't installed on this device yet."}</WarningStrip>
        </Show>
        <Show when={shown()}>
          {(v) => {
            const s = () => v().settings;
            return (
              <>
                <Group title="Zuse Review" description="Reviews on this computer with your own plan, and posts as the Zuse GitHub app">
                  <Card>
                    <Row title="Review new pull requests" description="Starts a review when one of your chats opens a pull request, and again when it pushes">
                      <Switch label="Review new pull requests" checked={s().autoReview} onChange={(on) => void change({ autoReview: on })} />
                    </Row>
                    <Row title="Review with" description="Runs on this plan and counts toward its limits">
                      <Select
                        label="Review with"
                        width={240}
                        value={account(s())}
                        options={accounts()}
                        onChange={(next) => {
                          const [backend, id] = [next.slice(0, next.indexOf(":")) as Backend, next.slice(next.indexOf(":") + 1)];
                          void reviewer(backend, id || null, backend === s().reviewBackend ? s().reviewModel : null);
                        }}
                      />
                    </Row>
                    <Row title="Model">
                      <Select label="Review model" width={240} value={s().reviewModel ?? "default"} options={models(s())} onChange={(id) => void reviewer(s().reviewBackend, s().reviewAccountId, id === "default" ? null : id)} />
                    </Row>
                    <Row title="Fix what the review finds" description="Sends findings back to the chat that opened the pull request, up to 3 times">
                      <Switch label="Fix what the review finds" checked={s().fixReviewFindings} onChange={(on) => void change({ fixReviewFindings: on })} />
                    </Row>
                  </Card>
                </Group>
                <Show when={v().knownRepositories.length}>
                  <Group title="Repositories" description="Use something else for a repository">
                    <Card>
                      <For each={v().knownRepositories}>
                        {(repository) => (
                          <Row title={repository}>
                            <Select<Choice>
                              label={`Review pull requests in ${repository}`}
                              width={148}
                              value={choice(own(s(), repository), "autoReview")}
                              options={[
                                { value: "inherit", label: "Default review" },
                                { value: "on", label: "Always review" },
                                { value: "off", label: "Never review" },
                              ]}
                              onChange={(next) => choose(s(), repository, "autoReview", next)}
                            />
                            <Select<Choice>
                              label={`Fix review findings in ${repository}`}
                              width={148}
                              value={choice(own(s(), repository), "fixReviewFindings")}
                              options={[
                                { value: "inherit", label: "Default fixes" },
                                { value: "on", label: "Always fix" },
                                { value: "off", label: "Never fix" },
                              ]}
                              onChange={(next) => choose(s(), repository, "fixReviewFindings", next)}
                            />
                          </Row>
                        )}
                      </For>
                    </Card>
                  </Group>
                </Show>
              </>
            );
          }}
        </Show>
      </div>
    </>
  );
}
