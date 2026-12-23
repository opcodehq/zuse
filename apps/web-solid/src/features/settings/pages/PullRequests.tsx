// Settings → Pull requests: what Zuse does once a chat opens one (crates/ui/src/settings/pull_requests.rs).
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
  return (
    <>
      <SectionTitle
        title={t("native-pull_requests", "Pull requests")}
        description={t("native-pull_requests_description", "What Zuse does once a chat opens a pull request.")}
      />
      <div class="st-stack">
        <ZuseReview />
      </div>
    </>
  );
}

/** What Zuse Review does by itself. The engine keeps these settings and starts the reviews, so desktop shows and changes the same ones. */
function ZuseReview() {
  const [value, setValue] = createSignal<View | null>(null);
  const [setup, setSetup] = createSignal<{ installed: boolean; message?: string } | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  /** Repositories picked here. They stay listed while the page is open, even back on the defaults. */
  const [added, setAdded] = createSignal<string[]>([]);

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

  const add = (repository: string) => setAdded((list) => (list.includes(repository) ? list : [...list, repository]));
  const own = (s: ReviewSettings, repository: string) => s.repositories.find((r) => r.repository.toLowerCase() === repository.toLowerCase());
  const choice = (entry: Repository | undefined, flag: Flag): Choice => (entry?.[flag] === undefined ? "inherit" : entry[flag] ? "on" : "off");
  const choose = (s: ReviewSettings, repository: string, flag: Flag, next: Choice) => {
    add(repository);
    const entry: Repository = { ...own(s, repository), repository };
    if (next === "inherit") delete entry[flag];
    else entry[flag] = next === "on";
    void change({ repository: entry });
  };

  /** Only repositories that differ; the rest are one select away. */
  const listed = (v: View) => {
    const names = v.settings.repositories.map((r) => r.repository);
    for (const name of added()) if (!names.some((n) => n.toLowerCase() === name.toLowerCase())) names.push(name);
    return names.sort((a, b) => a.toLowerCase().localeCompare(b.toLowerCase()));
  };
  const others = (v: View) => {
    const taken = new Set(listed(v).map((name) => name.toLowerCase()));
    return v.knownRepositories.filter((name) => !taken.has(name.toLowerCase())).map((name) => ({ value: name, label: name }));
  };

  // Off and unavailable means there is nothing to set up here yet; on and unavailable stays, so it can be turned off.
  const shown = createMemo(() => {
    const v = value();
    if (!v || !setup()) return null;
    const used = v.settings.autoReview || v.settings.fixReviewFindings || v.settings.repositories.length > 0;
    return setup()!.installed || used ? v : null;
  });

  const missing = () => (setup() && !setup()!.installed ? (setup()!.message ?? "Zuse Review isn't installed on this device yet.") : null);
  const reviewNew = () => t("native-review_new_pull_requests", "Review new pull requests");
  const reviewWith = () => t("native-review_with", "Review with");
  const fixFindings = () => t("native-fix_what_the_review_finds", "Fix what the review finds");
  const addRepository = () => t("native-add_a_repository", "Add a repository");

  return (
    <>
      <Show when={shown() || missing() || error()}>
        <Group title="Zuse Review" description={t("native-zuse_review_description", "Reviews on this computer with your own plan, and posts as the Zuse GitHub app.")}>
          <Show when={shown()}>
            {(v) => {
              const s = () => v().settings;
              return (
                <Card>
                  <Row title={reviewNew()} description={t("native-review_new_pull_requests_description", "Starts a review when one of your chats opens a pull request, and again after each push.")}>
                    <Switch label={reviewNew()} checked={s().autoReview} onChange={(on) => void change({ autoReview: on })} />
                  </Row>
                  <Row title={reviewWith()} description={t("native-review_with_description", "Runs on this plan and counts toward its limits.")}>
                    <Select
                      label={reviewWith()}
                      width={240}
                      value={account(s())}
                      options={accounts()}
                      onChange={(next) => {
                        const [backend, id] = [next.slice(0, next.indexOf(":")) as Backend, next.slice(next.indexOf(":") + 1)];
                        void reviewer(backend, id || null, backend === s().reviewBackend ? s().reviewModel : null);
                      }}
                    />
                  </Row>
                  <Row title={t("native-review_model", "Model")}>
                    <Select label="Review model" width={240} value={s().reviewModel ?? "default"} options={models(s())} onChange={(id) => void reviewer(s().reviewBackend, s().reviewAccountId, id === "default" ? null : id)} />
                  </Row>
                  <Row title={fixFindings()} description={t("native-fix_what_the_review_finds_description", "Sends findings back to the chat that opened the pull request, up to 3 times.")}>
                    <Switch label={fixFindings()} checked={s().fixReviewFindings} onChange={(on) => void change({ fixReviewFindings: on })} />
                  </Row>
                </Card>
              );
            }}
          </Show>
          <Show when={missing()}>{(text) => <WarningStrip>{text()}</WarningStrip>}</Show>
          <Show when={error()}>{(text) => <ErrorStrip>{text()}</ErrorStrip>}</Show>
        </Group>
      </Show>
      <Show when={shown()}>
        {(v) => (
          <Show when={listed(v()).length || others(v()).length}>
            <Group title={t("native-review_repositories", "Repositories")} description={t("native-review_repositories_description", "Override the settings above for one repository.")}>
              <Card>
                <For each={listed(v())}>
                  {(repository) => (
                    <Row title={repository}>
                      <Select<Choice>
                        label={`Review pull requests in ${repository}`}
                        width={148}
                        value={choice(own(v().settings, repository), "autoReview")}
                        options={[
                          { value: "inherit", label: t("native-reviews_default", "Reviews: default") },
                          { value: "on", label: t("native-reviews_always", "Reviews: always") },
                          { value: "off", label: t("native-reviews_never", "Reviews: never") },
                        ]}
                        onChange={(next) => choose(v().settings, repository, "autoReview", next)}
                      />
                      <Select<Choice>
                        label={`Fix review findings in ${repository}`}
                        width={148}
                        value={choice(own(v().settings, repository), "fixReviewFindings")}
                        options={[
                          { value: "inherit", label: t("native-fixes_default", "Fixes: default") },
                          { value: "on", label: t("native-fixes_always", "Fixes: always") },
                          { value: "off", label: t("native-fixes_never", "Fixes: never") },
                        ]}
                        onChange={(next) => choose(v().settings, repository, "fixReviewFindings", next)}
                      />
                    </Row>
                  )}
                </For>
                <Show when={others(v()).length}>
                  <Row title={addRepository()}>
                    <Select label={addRepository()} width={304} value={undefined} placeholder={t("native-choose_a_repository", "Choose a repository")} options={others(v())} onChange={add} />
                  </Row>
                </Show>
              </Card>
            </Group>
          </Show>
        )}
      </Show>
    </>
  );
}
