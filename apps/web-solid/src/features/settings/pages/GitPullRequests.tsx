// Settings → Git & pull requests: commit identity, branch prefix, pull request
// defaults (You overrides + Org defaults), and review bot allowlist.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { bound, boundReply, errorText, owner, signedIn } from "@/features/plugins-cloud/account";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { ActionButton, Card, ErrorStrip, Group, Row, SectionTitle, Segmented, Select, type Option } from "../widgets";

type CommitAuthorMode = "you-with-zuse-co-author" | "you" | "zuse-with-you-co-author" | "zuse";
type PullRequestOpenAs = "ready" | "draft";
type EventAction = "wake" | "context" | "ignore";

interface ReviewBotEntry {
  login: string;
  seenAt?: number | null;
}

interface GitIdentitySettings {
  commitAuthor: CommitAuthorMode;
  commitEmail?: string | null;
  branchPrefix: string;
}

interface PullRequestPolicySettings {
  openAs: PullRequestOpenAs;
  openInZuseButton: boolean;
  humanFeedback: EventAction;
  ciResults: EventAction;
  conflictResponse: EventAction;
  mergeConflictMaxThreadAgeDays: number;
  reviewBotFeedback: EventAction;
  reviewBots: ReviewBotEntry[];
}

interface PullRequestPolicyOverrides {
  openAs?: PullRequestOpenAs | null;
  openInZuseButton?: boolean | null;
  humanFeedback?: EventAction | null;
  ciResults?: EventAction | null;
  conflictResponse?: EventAction | null;
  mergeConflictMaxThreadAgeDays?: number | null;
  reviewBotFeedback?: EventAction | null;
  reviewBots?: ReviewBotEntry[] | null;
}

interface BotIdentity {
  name: string;
  login: string;
  email: string;
  userId: number;
}

interface GitPrSettingsBundle {
  personalGit: GitIdentitySettings;
  personalOverrides: PullRequestPolicyOverrides;
  orgDefaults?: PullRequestPolicySettings | null;
  effective: {
    git: GitIdentitySettings;
    policy: PullRequestPolicySettings;
  };
  canEditOrg: boolean;
  inOrg: boolean;
  botIdentity?: BotIdentity | null;
}

const DEFAULT_GIT: GitIdentitySettings = {
  commitAuthor: "you",
  commitEmail: null,
  branchPrefix: "zuse",
};

const DEFAULT_POLICY: PullRequestPolicySettings = {
  openAs: "ready",
  openInZuseButton: true,
  humanFeedback: "wake",
  ciResults: "wake",
  conflictResponse: "wake",
  mergeConflictMaxThreadAgeDays: 3,
  reviewBotFeedback: "ignore",
  reviewBots: [],
};

const COMMIT_AUTHOR_OPTIONS: Option<CommitAuthorMode>[] = [
  { value: "you-with-zuse-co-author", label: "You, Zuse co-author", detail: "Your account authors, Zuse credited as co-author" },
  { value: "you", label: "You", detail: "Your account authors, no co-author" },
  { value: "zuse-with-you-co-author", label: "Zuse, you co-author", detail: "The Zuse bot authors, you credited as co-author" },
  { value: "zuse", label: "Zuse", detail: "The Zuse bot authors, no co-author" },
];

const ACTION_LABEL: Record<EventAction, string> = {
  wake: "React",
  context: "Context",
  ignore: "Ignore",
};

const OPEN_AS_LABEL: Record<PullRequestOpenAs, string> = {
  ready: "Ready for review",
  draft: "Draft",
};

function formatSeen(ms?: number | null): string {
  if (!ms) return "—";
  const secs = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (secs < 60) return "Just now";
  if (secs < 3600) return `${Math.floor(secs / 60)}m ago`;
  if (secs < 86_400) return `${Math.floor(secs / 3600)}h ago`;
  return `${Math.floor(secs / 86_400)}d ago`;
}

export function GitPullRequests() {
  const [tab, setTab] = createSignal<"you" | "org">("you");
  const [bundle, setBundle] = createSignal<GitPrSettingsBundle | null>(null);
  const [loading, setLoading] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [botDraft, setBotDraft] = createSignal("");

  async function load(who = owner()) {
    if (!who) {
      setBundle(null);
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const reply = await rpc.call<unknown>(M.GET_GIT_PR_SETTINGS, bound(who, {}));
      if (boundReply(reply, who)) {
        const next = reply.data as GitPrSettingsBundle;
        setBundle(next);
        if (!next.inOrg) setTab("you");
      }
    } catch (err) {
      setError(errorText(err));
    } finally {
      setLoading(false);
    }
  }

  createEffect(
    () => owner(),
    (who) => {
      void load(who);
    },
  );

  const personalGit = createMemo(() => bundle()?.personalGit ?? DEFAULT_GIT);
  const personalOverrides = createMemo(() => bundle()?.personalOverrides ?? {});
  const orgDefaults = createMemo(() => bundle()?.orgDefaults ?? DEFAULT_POLICY);
  const effectivePolicy = createMemo(() => bundle()?.effective.policy ?? DEFAULT_POLICY);
  const inOrg = createMemo(() => bundle()?.inOrg === true);
  const canEditOrg = createMemo(() => bundle()?.canEditOrg === true);

  const openAsValue = createMemo(() =>
    inOrg() ? (personalOverrides().openAs ?? "org") : effectivePolicy().openAs,
  );
  const openAsOptions = createMemo<Option<string>[]>(() =>
    inOrg()
      ? [
          { value: "org", label: `${OPEN_AS_LABEL[orgDefaults().openAs]} · Org` },
          { value: "ready", label: "Ready for review" },
          { value: "draft", label: "Draft" },
        ]
      : [
          { value: "ready", label: "Ready for review" },
          { value: "draft", label: "Draft" },
        ],
  );
  const openInZuseValue = createMemo(() => {
    if (inOrg()) {
      const v = personalOverrides().openInZuseButton;
      return v === undefined || v === null ? "org" : v ? "shown" : "hidden";
    }
    return effectivePolicy().openInZuseButton ? "shown" : "hidden";
  });
  const openInZuseOptions = createMemo<Option<string>[]>(() =>
    inOrg()
      ? [
          { value: "org", label: `${orgDefaults().openInZuseButton ? "Shown" : "Hidden"} · Org` },
          { value: "shown", label: "Shown" },
          { value: "hidden", label: "Hidden" },
        ]
      : [
          { value: "shown", label: "Shown" },
          { value: "hidden", label: "Hidden" },
        ],
  );
  const humanFeedbackValue = createMemo(() =>
    inOrg() ? (personalOverrides().humanFeedback ?? "org") : effectivePolicy().humanFeedback,
  );
  const ciResultsValue = createMemo(() =>
    inOrg() ? (personalOverrides().ciResults ?? "org") : effectivePolicy().ciResults,
  );
  const conflictResponseValue = createMemo(() =>
    inOrg() ? (personalOverrides().conflictResponse ?? "org") : effectivePolicy().conflictResponse,
  );
  const reviewBotFeedbackValue = createMemo(() =>
    inOrg() ? (personalOverrides().reviewBotFeedback ?? "org") : effectivePolicy().reviewBotFeedback,
  );
  const orgOpenInZuseValue = createMemo(() => (orgDefaults().openInZuseButton ? "shown" : "hidden"));

  async function savePersonal(nextGit: GitIdentitySettings, nextOverrides: PullRequestPolicyOverrides) {
    const who = owner();
    if (!who) return;
    setError(null);
    setBundle((prev) =>
      prev
        ? {
            ...prev,
            personalGit: nextGit,
            personalOverrides: nextOverrides,
            effective: {
              git: nextGit,
              policy: {
                openAs: nextOverrides.openAs ?? (prev.orgDefaults?.openAs ?? DEFAULT_POLICY.openAs),
                openInZuseButton:
                  nextOverrides.openInZuseButton ?? (prev.orgDefaults?.openInZuseButton ?? DEFAULT_POLICY.openInZuseButton),
                humanFeedback:
                  nextOverrides.humanFeedback ?? (prev.orgDefaults?.humanFeedback ?? DEFAULT_POLICY.humanFeedback),
                ciResults: nextOverrides.ciResults ?? (prev.orgDefaults?.ciResults ?? DEFAULT_POLICY.ciResults),
                conflictResponse:
                  nextOverrides.conflictResponse ?? (prev.orgDefaults?.conflictResponse ?? DEFAULT_POLICY.conflictResponse),
                mergeConflictMaxThreadAgeDays:
                  nextOverrides.mergeConflictMaxThreadAgeDays ??
                  (prev.orgDefaults?.mergeConflictMaxThreadAgeDays ?? DEFAULT_POLICY.mergeConflictMaxThreadAgeDays),
                reviewBotFeedback:
                  nextOverrides.reviewBotFeedback ??
                  (prev.orgDefaults?.reviewBotFeedback ?? DEFAULT_POLICY.reviewBotFeedback),
                reviewBots: nextOverrides.reviewBots ?? (prev.orgDefaults?.reviewBots ?? DEFAULT_POLICY.reviewBots),
              },
            },
          }
        : prev,
    );
    try {
      const reply = await rpc.call<unknown>(
        M.SET_PERSONAL_GIT_PR_SETTINGS,
        bound(who, { personalGit: nextGit, personalOverrides: nextOverrides }),
      );
      if (boundReply(reply, who)) {
        setBundle(reply.data as GitPrSettingsBundle);
      }
    } catch (err) {
      setError(errorText(err));
    }
  }

  async function saveOrg(nextOrg: PullRequestPolicySettings) {
    const who = owner();
    if (!who || !canEditOrg()) return;
    setError(null);
    setBundle((prev) => (prev ? { ...prev, orgDefaults: nextOrg } : prev));
    try {
      const reply = await rpc.call<unknown>(M.SET_ORG_GIT_PR_SETTINGS, bound(who, { orgDefaults: nextOrg }));
      if (boundReply(reply, who)) {
        setBundle(reply.data as GitPrSettingsBundle);
      }
    } catch (err) {
      setError(errorText(err));
    }
  }

  function updateGit(patch: Partial<GitIdentitySettings>) {
    void savePersonal({ ...personalGit(), ...patch }, personalOverrides());
  }

  function updateOverride(patch: Partial<PullRequestPolicyOverrides>) {
    void savePersonal(personalGit(), { ...personalOverrides(), ...patch });
  }

  function updateOrg(patch: Partial<PullRequestPolicySettings>) {
    void saveOrg({ ...orgDefaults(), ...patch });
  }

  function actionOptions(orgVal: EventAction, includeOrg: boolean): Option<string>[] {
    const base: Option<string>[] = [
      { value: "wake", label: "React" },
      { value: "context", label: "Context" },
      { value: "ignore", label: "Ignore" },
    ];
    return includeOrg ? [{ value: "org", label: `${ACTION_LABEL[orgVal]} · Org` }, ...base] : base;
  }

  function addBot(forOrg: boolean) {
    const login = botDraft().trim().replace(/^@/, "").toLowerCase();
    if (!login) return;
    setBotDraft("");
    if (forOrg) {
      const list = orgDefaults().reviewBots;
      if (!list.some((b) => b.login.toLowerCase() === login)) {
        updateOrg({ reviewBots: [...list, { login }] });
      }
    } else {
      const list = effectivePolicy().reviewBots;
      if (!list.some((b) => b.login.toLowerCase() === login)) {
        updateOverride({ reviewBots: [...list, { login }] });
      }
    }
  }

  function removeBot(forOrg: boolean, login: string) {
    if (forOrg) {
      updateOrg({ reviewBots: orgDefaults().reviewBots.filter((b) => b.login.toLowerCase() !== login.toLowerCase()) });
    } else {
      updateOverride({
        reviewBots: effectivePolicy().reviewBots.filter((b) => b.login.toLowerCase() !== login.toLowerCase()),
      });
    }
  }

  function BotList(props: { bots: ReviewBotEntry[]; forOrg: boolean; editable: boolean }) {
    return (
      <Group title="Bot list" description="Only these GitHub bots can leave feedback Zuse acts on">
        <Card>
          <div class="st-row">
            <div style={{ display: "flex", flex: "1", gap: "12px", "align-items": "center" }}>
              <span class="st-desc" style={{ flex: "1", "font-weight": "500" }}>Bot</span>
              <span class="st-desc" style={{ width: "88px", "font-weight": "500" }}>Seen</span>
            </div>
            <Show when={props.editable}>
              <div style={{ display: "flex", gap: "6px", "align-items": "center" }}>
                <input
                  type="text"
                  class="st-field"
                  placeholder="coderabbitai[bot]"
                  value={botDraft()}
                  onInput={(e) => setBotDraft(e.currentTarget.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.preventDefault();
                      addBot(props.forOrg);
                    }
                  }}
                  style={{ width: "164px" }}
                />
                <ActionButton tone="outlined" onClick={() => addBot(props.forOrg)}>
                  + Add
                </ActionButton>
              </div>
            </Show>
          </div>
          <Show
            when={props.bots.length > 0}
            fallback={
              <div class="st-row">
                <span class="st-desc">No review bots</span>
              </div>
            }
          >
            <For each={props.bots}>
              {(entry) => (
                <div class="st-row">
                  <div style={{ display: "flex", flex: "1", gap: "12px", "align-items": "center" }}>
                    <span class="st-row-title" style={{ flex: "1", "font-family": "var(--font-mono)" }}>
                      {entry.login}
                    </span>
                    <span class="st-desc" style={{ width: "88px" }}>
                      {formatSeen(entry.seenAt)}
                    </span>
                  </div>
                  <Show when={props.editable}>
                    <ActionButton tone="quiet" onClick={() => removeBot(props.forOrg, entry.login)}>
                      Remove
                    </ActionButton>
                  </Show>
                </div>
              )}
            </For>
          </Show>
        </Card>
      </Group>
    );
  }

  return (
    <>
      <SectionTitle title="Git & pull requests" description="How Zuse commits and handles pull requests" />
      <Show when={!signedIn()}>
        <div class="st-stack">
          <Card>
            <Row title="Sign in to Zuse" description="Sign in to configure cloud Git identity, pull request defaults, and review bots." />
          </Card>
        </div>
      </Show>
      <Show when={signedIn()}>
        <Show when={inOrg()}>
          <div style={{ "margin-top": "16px" }}>
            <Segmented
              label="Settings scope"
              size="sm"
              value={tab()}
              options={[
                { value: "you", label: "You" },
                { value: "org", label: "Org" },
              ]}
              onChange={setTab}
            />
          </div>
        </Show>
        <Show when={error()}>
          {(msg) => <ErrorStrip>{msg()}</ErrorStrip>}
        </Show>
        <Show when={loading() && !bundle()}>
          <p class="st-desc">Loading Git & pull request settings…</p>
        </Show>

        <Show when={tab() === "you"}>
          <div class="st-stack">
            <Group title="Git" description="Commit identity and branch names">
              <Card>
                <Row
                  title="Commit author"
                  description="Who authors and co-authors Zuse's commits and opens pull requests; comments & edits default to Zuse"
                >
                  <Select
                    label="Commit author"
                    width={216}
                    value={personalGit().commitAuthor}
                    options={COMMIT_AUTHOR_OPTIONS}
                    onChange={(commitAuthor) => updateGit({ commitAuthor })}
                  />
                </Row>
                <Row
                  title="Commit email"
                  description="A verified email from your GitHub account, defaults to a private address"
                >
                  <input
                    type="email"
                    class="st-field"
                    placeholder="you@company.com"
                    value={personalGit().commitEmail ?? ""}
                    onBlur={(e) => {
                      const trimmed = e.currentTarget.value.trim();
                      updateGit({ commitEmail: trimmed || null });
                    }}
                    style={{ width: "216px" }}
                  />
                </Row>
                <Row title="Branch prefix" description="Prefix for new Zuse branches">
                  <div style={{ display: "flex", "align-items": "center", gap: "6px" }}>
                    <input
                      type="text"
                      class="st-field"
                      placeholder="zuse"
                      value={personalGit().branchPrefix}
                      onBlur={(e) => updateGit({ branchPrefix: e.currentTarget.value.trim() })}
                      style={{ width: "148px" }}
                    />
                    <span class="st-desc">/</span>
                  </div>
                </Row>
              </Card>
            </Group>

            <Group
              title="Pull requests"
              description={
                inOrg()
                  ? "Personal overrides for threads you start; Org default inherits the organization setting"
                  : "Defaults for pull requests Zuse opens and tracks"
              }
            >
              <Card>
                <Row
                  title="Open pull requests as"
                  description="Drafts stay unpublished until you ask for a ready pull request"
                >
                  <Select
                    label="Open pull requests as"
                    width={196}
                    value={openAsValue()}
                    options={openAsOptions()}
                    onChange={(v) => updateOverride({ openAs: v === "org" ? null : (v as PullRequestOpenAs) })}
                  />
                </Row>
                <Row
                  title="Open in Zuse button"
                  description="Adds an Open in Zuse button to pull requests Zuse opens"
                >
                  <Select
                    label="Open in Zuse button"
                    width={196}
                    value={openInZuseValue()}
                    options={openInZuseOptions()}
                    onChange={(v) => updateOverride({ openInZuseButton: v === "org" ? null : v === "shown" })}
                  />
                </Row>
                <Row title="Human feedback" description="Reviews and comments from people who can write to the repository">
                  <Select
                    label="Human feedback"
                    width={196}
                    value={humanFeedbackValue()}
                    options={actionOptions(orgDefaults().humanFeedback, inOrg())}
                    onChange={(v) => updateOverride({ humanFeedback: v === "org" ? null : (v as EventAction) })}
                  />
                </Row>
                <Row title="CI results" description="When checks fail or settle on a pull request Zuse opened">
                  <Select
                    label="CI results"
                    width={196}
                    value={ciResultsValue()}
                    options={actionOptions(orgDefaults().ciResults, inOrg())}
                    onChange={(v) => updateOverride({ ciResults: v === "org" ? null : (v as EventAction) })}
                  />
                </Row>
                <Row title="Conflict response" description="When an open pull request becomes conflicted">
                  <Select
                    label="Conflict response"
                    width={196}
                    value={conflictResponseValue()}
                    options={actionOptions(orgDefaults().conflictResponse, inOrg())}
                    onChange={(v) => updateOverride({ conflictResponse: v === "org" ? null : (v as EventAction) })}
                  />
                </Row>
                <Row
                  title="Merge-conflict max thread age"
                  description="Conflict updates wake threads active within this many days"
                >
                  <div style={{ display: "flex", "align-items": "center", gap: "6px" }}>
                    <input
                      type="number"
                      min={0}
                      max={365}
                      class="st-field"
                      value={effectivePolicy().mergeConflictMaxThreadAgeDays}
                      onChange={(e) => {
                        const n = Number.parseInt(e.currentTarget.value, 10);
                        if (!Number.isNaN(n) && n >= 0 && n <= 365) {
                          updateOverride({ mergeConflictMaxThreadAgeDays: n });
                        }
                      }}
                      style={{ width: "72px" }}
                    />
                    <span class="st-desc">days</span>
                  </div>
                </Row>
              </Card>
            </Group>

            <Group title="Review bots">
              <Card>
                <Row title="Review bot feedback" description="Reviews and comments from listed bots">
                  <Select
                    label="Review bot feedback"
                    width={196}
                    value={reviewBotFeedbackValue()}
                    options={actionOptions(orgDefaults().reviewBotFeedback, inOrg())}
                    onChange={(v) => updateOverride({ reviewBotFeedback: v === "org" ? null : (v as EventAction) })}
                  />
                </Row>
              </Card>
            </Group>

            <Show when={!inOrg()}>
              <BotList bots={effectivePolicy().reviewBots} forOrg={false} editable={true} />
            </Show>
          </div>
        </Show>

        <Show when={tab() === "org" && inOrg()}>
          <div class="st-stack">
            <Group title="Pull requests" description="Organization default for all members; personal overrides win">
              <Card>
                <Row
                  title="Open pull requests as"
                  description="Drafts stay unpublished until you ask for a ready pull request"
                >
                  <Select
                    label="Open pull requests as"
                    width={196}
                    disabled={!canEditOrg()}
                    value={orgDefaults().openAs}
                    options={[
                      { value: "ready", label: "Ready for review" },
                      { value: "draft", label: "Draft" },
                    ]}
                    onChange={(openAs) => updateOrg({ openAs })}
                  />
                </Row>
                <Row
                  title="Open in Zuse button"
                  description="Adds an Open in Zuse button to pull requests Zuse opens"
                >
                  <Select
                    label="Open in Zuse button"
                    width={196}
                    disabled={!canEditOrg()}
                    value={orgOpenInZuseValue()}
                    options={[
                      { value: "shown", label: "Shown" },
                      { value: "hidden", label: "Hidden" },
                    ]}
                    onChange={(v) => updateOrg({ openInZuseButton: v === "shown" })}
                  />
                </Row>
                <Row title="Human feedback" description="Reviews and comments from people who can write to the repository">
                  <Select
                    label="Human feedback"
                    width={196}
                    disabled={!canEditOrg()}
                    value={orgDefaults().humanFeedback}
                    options={actionOptions(orgDefaults().humanFeedback, false)}
                    onChange={(v) => updateOrg({ humanFeedback: v as EventAction })}
                  />
                </Row>
                <Row title="CI results" description="When checks fail or settle on a pull request Zuse opened">
                  <Select
                    label="CI results"
                    width={196}
                    disabled={!canEditOrg()}
                    value={orgDefaults().ciResults}
                    options={actionOptions(orgDefaults().ciResults, false)}
                    onChange={(v) => updateOrg({ ciResults: v as EventAction })}
                  />
                </Row>
                <Row title="Conflict response" description="When an open pull request becomes conflicted">
                  <Select
                    label="Conflict response"
                    width={196}
                    disabled={!canEditOrg()}
                    value={orgDefaults().conflictResponse}
                    options={actionOptions(orgDefaults().conflictResponse, false)}
                    onChange={(v) => updateOrg({ conflictResponse: v as EventAction })}
                  />
                </Row>
                <Row
                  title="Merge-conflict max thread age"
                  description="Conflict updates wake threads active within this many days"
                >
                  <div style={{ display: "flex", "align-items": "center", gap: "6px" }}>
                    <input
                      type="number"
                      min={0}
                      max={365}
                      disabled={!canEditOrg()}
                      class="st-field"
                      value={orgDefaults().mergeConflictMaxThreadAgeDays}
                      onChange={(e) => {
                        const n = Number.parseInt(e.currentTarget.value, 10);
                        if (!Number.isNaN(n) && n >= 0 && n <= 365) {
                          updateOrg({ mergeConflictMaxThreadAgeDays: n });
                        }
                      }}
                      style={{ width: "72px" }}
                    />
                    <span class="st-desc">days</span>
                  </div>
                </Row>
              </Card>
            </Group>

            <Group title="Review bots">
              <Card>
                <Row title="Review bot feedback" description="Reviews and comments from listed bots">
                  <Select
                    label="Review bot feedback"
                    width={196}
                    disabled={!canEditOrg()}
                    value={orgDefaults().reviewBotFeedback}
                    options={actionOptions(orgDefaults().reviewBotFeedback, false)}
                    onChange={(v) => updateOrg({ reviewBotFeedback: v as EventAction })}
                  />
                </Row>
              </Card>
            </Group>

            <BotList bots={orgDefaults().reviewBots} forOrg={true} editable={canEditOrg()} />
          </div>
        </Show>
      </Show>
    </>
  );
}
