// Full-page setup for the hosted app: one question per screen, beside the dithered art panel.
// Sign in → plan → GitHub → repositories → agents → environment, then the workspace opens.
import { state } from "@/core/store";
import { BrandMark } from "@/features/composer/assets";
import { addComputer } from "@/features/connection/add";
import { setWebMode, webMode } from "@/features/connection/computers";
import { signOutOfAccount } from "@/features/connection/signin";
import { writeClipboard } from "@/ui/clipboard";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { toast } from "@/ui/primitives";
import { type JSX } from "@solidjs/web";
import { createEffect, createMemo, createSignal, For, Match, onCleanup, Show, Switch } from "solid-js";
import { accountError, accountLoaded, accountSession, login, owner, ownerKey, signedIn, signIn } from "../account";
import { CLOUD_TRIAL_OFFER, count, dollars } from "./money";
import { finishOnboarding, setupLoaded, STEPS, type StepId } from "./onboarding";
import { OnboardingArt } from "./OnboardingArt";
import {
  agentConnected, agentState, buildImage, cancelAgentLogin, checkout, clearAgentError, cloud, configureAgent, connectGithub, connectRepositories,
  githubAction, loadAgents, loadBilling, loadImage, loadRepositories, loadSubscription, startAgentLogin, type AgentId,
} from "./state";
import "./onboarding.css";

export function Onboarding() {
  const [index, setIndex] = createSignal<number | null>(null);
  // Account-bound sources reset when the owner changes; load whatever this account hasn't answered yet.
  createEffect(() => [ownerKey(owner()), cloud.billing.loaded, cloud.repos.loaded, agentState.loaded] as const, ([key, billing, repos, agents]) => {
    if (!key) return;
    if (!billing) void loadBilling();
    if (!repos) void loadRepositories();
    if (!agents) void loadAgents();
  });
  createEffect(() => ownerKey(owner()), () => { setIndex(null); });
  // Open on the first step this account hasn't completed.
  createEffect(() => [setupLoaded(), index()] as const, ([loaded, current]) => {
    if (!loaded || current !== null) return;
    const first = STEPS.findIndex(step => !step.done());
    if (first < 0) finishOnboarding();
    else setIndex(first);
  });
  const advance = () => {
    const current = index() ?? 0;
    const next = STEPS.findIndex((step, i) => i > current && !step.done());
    if (next < 0) finishOnboarding();
    else setIndex(next);
  };
  const back = () => setIndex(i => Math.max(0, (i ?? 0) - 1));
  // A step completed here (checkout finished, GitHub approved, repositories added) moves on by itself.
  // Agents wait for Continue, since more than one can be connected.
  const AUTO: StepId[] = ["plan", "github", "repositories"];
  createEffect(() => { const i = index(); return i === null || !AUTO.includes(STEPS[i]!.id) ? null : `${i}:${STEPS[i]!.done()}`; }, (next, previous) => {
    if (next && previous && next.split(":")[0] === previous.split(":")[0] && previous.endsWith(":false") && next.endsWith(":true")) advance();
  });
  const step = (): StepId | null => { const i = index(); return i === null ? null : STEPS[i]!.id; };
  const goto = (id: StepId) => setIndex(STEPS.findIndex(step => step.id === id));
  const nav = { back, skip: advance, next: advance, goto };
  return (
    <main class="ob">
      <section class="ob-pane">
        <header class="ob-top">
          <Icon name="zuse-logo" size={18} />
          <span class="ob-brand">Zuse</span>
          <span class="ob-spacer" />
          <Show when={signedIn()}>
            <button type="button" class="ob-quiet" onClick={() => void signOutOfAccount()}>Sign out</button>
          </Show>
        </header>
        <div class="ob-column">
          <Switch fallback={<Loading />}>
            <Match when={!signedIn()}><Entry /></Match>
            <Match when={step() === "plan"}><PlanStep {...nav} /></Match>
            <Match when={step() === "github"}><GithubStep {...nav} /></Match>
            <Match when={step() === "repositories"}><RepositoriesStep {...nav} /></Match>
            <Match when={step() === "agents"}><AgentsStep {...nav} /></Match>
            <Match when={step() === "environment"}><EnvironmentStep {...nav} /></Match>
          </Switch>
        </div>
        <Show when={signedIn() && index() !== null}>
          <div class="ob-dots" aria-label={`Step ${(index() ?? 0) + 1} of ${STEPS.length}`}>
            <For each={STEPS}>{(_, i) => <span data-state={i() < (index() ?? 0) ? "done" : i() === index() ? "current" : undefined} />}</For>
          </div>
        </Show>
      </section>
      <OnboardingArt seed={signedIn() ? (index() ?? 0) + 1 : 0} />
    </main>
  );
}

type Nav = { back: () => void; skip: () => void; next: () => void; goto: (id: StepId) => void };

function Step(props: { title: string; sub?: JSX.Element; children?: JSX.Element; footer?: JSX.Element }) {
  return (
    <div class="ob-step">
      <h1 class="ob-title">{props.title}</h1>
      <Show when={props.sub}><p class="ob-sub">{props.sub}</p></Show>
      <div class="ob-body">{props.children}</div>
      <Show when={props.footer}><div class="ob-foot">{props.footer}</div></Show>
    </div>
  );
}

function Footer(props: { back?: () => void; skip?: () => void }) {
  return (
    <>
      <Show when={props.back} fallback={<span />}>
        {back => <button type="button" class="ob-quiet" onClick={() => back()()}><Icon name="arrow-left" size={13} /> Back</button>}
      </Show>
      <Show when={props.skip}>{skip => <button type="button" class="ob-quiet" onClick={() => skip()()}>Skip</button>}</Show>
    </>
  );
}

function Primary(props: { children: JSX.Element; onClick: () => void; disabled?: boolean; busy?: boolean; icon?: string }) {
  return (
    <button type="button" class="ob-primary" disabled={props.disabled || props.busy} aria-busy={props.busy ? "true" : undefined} onClick={() => props.onClick()}>
      <Show when={props.busy} fallback={<Show when={props.icon}>{name => <Icon name={name()} size={15} />}</Show>}>
        <GlyphSpinner box={13} cell={1.5} tone="current" decorative />
      </Show>
      {props.children}
    </button>
  );
}

const ErrorLine = (props: { message: string | null | undefined }) => <Show when={props.message}>{message => <p class="ob-error" role="alert">{message()}</p>}</Show>;

function Loading() {
  return <div class="ob-loading" role="status"><GlyphSpinner box={16} cell={1.75} decorative /><span>Loading your account…</span></div>;
}

/** Before an account: use Zuse Cloud, or reach Zuse already running on your own computer. */
function Entry() {
  const [path, setPath] = createSignal<"choose" | "cloud" | "computer">(webMode() === "cloud" ? "cloud" : "choose");
  const [choice, setChoice] = createSignal<"cloud" | "computer">("cloud");
  return (
    <Switch>
      <Match when={path() === "choose"}>
        <Step title="How do you want to use Zuse?" sub="You can switch later.">
          <div class="ob-list" role="radiogroup" aria-label="Where agents run">
            <For each={[
              { id: "cloud" as const, icon: "dither-cloud", title: "Zuse Cloud", sub: "Agents run on cloud computers. Nothing to install." },
              { id: "computer" as const, icon: "monitor", title: "Your computer", sub: "Connect to Zuse on your desktop. Agents use your own files and tools." },
            ]}>
              {option => (
                <button type="button" class="ob-row ob-choice ob-option" role="radio" aria-checked={choice() === option.id ? "true" : "false"} onClick={() => setChoice(option.id)} onDblClick={() => { setChoice(option.id); setPath(option.id); }}>
                  <span class="ob-mark"><Icon name={option.icon} size={16} /></span>
                  <span class="ob-row-text"><span class="ob-row-title">{option.title}</span><span class="ob-row-sub">{option.sub}</span></span>
                  <span class="ob-radio" aria-hidden="true" />
                </button>
              )}
            </For>
          </div>
          <Primary onClick={() => setPath(choice())}>Continue</Primary>
        </Step>
      </Match>
      <Match when={path() === "cloud"}><SignInStep back={() => setPath("choose")} /></Match>
      <Match when={path() === "computer"}><ComputerStep back={() => setPath("choose")} /></Match>
    </Switch>
  );
}

function SignInStep(props: { back: () => void }) {
  const busy = () => accountSession.busy || !accountLoaded() || state.connection.kind !== "connected";
  return (
    <Step title="Sign in to Zuse" sub="Run coding agents on your repositories from any browser." footer={<Footer back={props.back} />}>
      <Show when={login()?.userCode}>
        {code => <div class="ob-code" role="status"><span>Confirm this code on the sign-in page</span><strong>{code()}</strong></div>}
      </Show>
      <Primary busy={busy()} onClick={() => { setWebMode("cloud"); void signIn(); }}>
        {accountSession.busy ? "Signing in…" : !accountLoaded() || state.connection.kind !== "connected" ? "Loading…" : login() ? "Continue sign-in" : "Continue with Zuse"}
      </Primary>
      <ErrorLine message={accountError()} />
    </Step>
  );
}

/** Pairs this browser with the desktop app through the private link it shows under Remote access. */
function ComputerStep(props: { back: () => void }) {
  const [link, setLink] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const connect = async () => {
    if (busy() || !link().trim()) return;
    setBusy(true);
    setError(null);
    setWebMode("computer");
    try {
      await addComputer(link());
    } catch (failure) {
      setWebMode(null);
      setError(failure instanceof Error ? failure.message : "Paste the private connection link from your computer.");
    } finally {
      setBusy(false);
    }
  };
  return (
    <Step title="Connect your computer" sub="Use Zuse on your desktop from this browser, wherever you are." footer={<Footer back={props.back} />}>
      <div class="ob-steps">
        <Numbered n={1} label="Open Zuse on your computer">
          <button type="button" class="ob-chip" onClick={() => window.open("https://zuse.sh/download", "_blank", "noopener")}>Download<Icon name="arrow-up-right" size={12} /></button>
        </Numbered>
        <Numbered n={2} label="In Settings → Remote access, add a device and copy its private connection link" />
        <Numbered n={3} label="Paste the link here" />
      </div>
      <input class="ob-input" type="url" aria-label="Private connection link" placeholder="https://…#pair=…" autocomplete="off" spellcheck="false" value={link()} onInput={e => { setLink(e.currentTarget.value); setError(null); }} onKeyDown={e => { if (e.key === "Enter") void connect(); }} />
      <Primary disabled={!link().trim()} busy={busy()} onClick={() => void connect()}>Connect</Primary>
      <ErrorLine message={error()} />
      <p class="ob-note">Running <code>zuse serve</code> instead? Paste the link it prints.</p>
    </Step>
  );
}

function PlanStep(props: Nav) {
  const plans = createMemo(() => (cloud.billing.catalog?.plans ?? []).filter(plan => plan.available));
  const [offer, setOffer] = createSignal("");
  const [waiting, setWaiting] = createSignal(false);
  const chosen = () => plans().find(plan => plan.offerId === offer()) ?? plans().find(plan => plan.planId === "cloud") ?? plans()[0] ?? null;
  // Eligible accounts start Cloud with the paid trial; the server says when that is allowed.
  const trial = () => (cloud.billing.catalog?.trialAvailable ? cloud.billing.catalog : null);
  const trialFor = (plan: { planId: string } | null) => (plan?.planId === "cloud" ? trial() : null);
  const days = (count: number) => (count === 7 ? "the first week" : `the first ${count} days`);
  // Checkout finishes in another tab; look again on return and every few seconds meanwhile.
  const check = () => void loadSubscription();
  window.addEventListener("focus", check);
  const timer = setInterval(() => { if (waiting()) check(); }, 4000);
  onCleanup(() => { window.removeEventListener("focus", check); clearInterval(timer); });
  const start = () => {
    const plan = chosen();
    if (!plan) return;
    setWaiting(true);
    void checkout(trialFor(plan) ? CLOUD_TRIAL_OFFER : plan.offerId);
  };
  return (
    <Step
      title="Choose a cloud plan"
      sub={trial() ? `Start Cloud for ${dollars(trial()!.trialPriceMicros)}. Agents run on private cloud computers that keep working after you close this tab.` : "Agents run on private cloud computers that keep working after you close this tab."}
      footer={<Footer skip={props.skip} />}
    >
      <div class="ob-list" role="radiogroup" aria-label="Cloud plans">
        <For each={plans()} fallback={<div class="ob-row ob-muted">Plans are unavailable right now.</div>}>
          {plan => (
            <button type="button" class="ob-row ob-choice" role="radio" aria-checked={chosen()?.offerId === plan.offerId ? "true" : "false"} onClick={() => setOffer(plan.offerId)}>
              <span class="ob-radio" aria-hidden="true" />
              <span class="ob-row-text">
                <span class="ob-row-title">
                  {plan.name}
                  <Show when={trialFor(plan)}>{offer => <span class="ob-tag">{dollars(offer().trialPriceMicros)} for {days(offer().trialDays)}</span>}</Show>
                </span>
                <span class="ob-row-sub">{planDetail(plan)}</span>
              </span>
              <Show
                when={trialFor(plan)}
                fallback={<span class="ob-row-meta">{dollars(plan.priceMicros)}<small>/mo</small></span>}
              >
                {offer => <span class="ob-row-meta ob-price"><span>{dollars(offer().trialPriceMicros)}</span><small>then {dollars(plan.priceMicros)}/mo</small></span>}
              </Show>
            </button>
          )}
        </For>
      </div>
      <Show
        when={!waiting()}
        fallback={
          <div class="ob-wait" role="status">
            <GlyphSpinner box={13} cell={1.5} decorative />
            <span>Finish checkout in the new tab. This page continues on its own.</span>
            <button type="button" class="ob-link" disabled={cloud.billing.subscriptionLoading} onClick={check}>Check again</button>
          </div>
        }
      >
        <Primary disabled={!chosen()} busy={!!cloud.billing.checkoutBusy} onClick={start}>
          {trialFor(chosen()) ? `Start for ${dollars(trial()!.trialPriceMicros)}` : "Continue to checkout"}
        </Primary>
      </Show>
      <Show when={trialFor(chosen())}>
        {offer => <p class="ob-note">{count(offer().trialMachineMinutes)} machine minutes for {days(offer().trialDays)}, then Cloud renews at {dollars(chosen()!.priceMicros)}/month. Once per card and account.</p>}
      </Show>
      <ErrorLine message={cloud.billing.error} />
    </Step>
  );
}

// What sets plans apart: machine size, then included time when there is any.
function planDetail(plan: { maxVcpus: number; maxMemoryMib: number; includedMachineMinutes: number; payAsYouGo: boolean }) {
  const size = `Up to ${plan.maxVcpus} vCPU · ${Math.round(plan.maxMemoryMib / 1024)} GB`;
  const hours = Math.round(plan.includedMachineMinutes / 60);
  return hours > 0 ? `${size} · ${hours} hours included` : plan.payAsYouGo ? `${size} · usage billed monthly` : size;
}

function GithubStep(props: Nav) {
  const github = () => cloud.repos.github;
  return (
    <Step
      title="Connect GitHub"
      sub="Agents only see the repositories you choose, and open pull requests as you."
      footer={<Footer back={props.back} skip={props.skip} />}
    >
      <Show
        when={github()?.configured !== false}
        fallback={<p class="ob-note">GitHub isn't available on this service yet. You can continue and connect it later in Settings.</p>}
      >
        <Primary icon="site-github" busy={cloud.githubConnect.busy === "start"} onClick={() => void connectGithub()}>Continue with GitHub</Primary>
      </Show>
      <ErrorLine message={cloud.githubConnect.error ?? cloud.repos.error} />
      <GithubDialog />
    </Step>
  );
}

/** The GitHub connection in progress, as numbered steps over the page. */
function GithubDialog() {
  const [code, setCode] = createSignal("");
  const op = () => cloud.githubConnect.operation;
  const busy = () => cloud.githubConnect.busy;
  return (
    <Show when={op()}>
      {operation => (
        <Dialog icon={<Icon name="site-github" size={18} />} title="Connect GitHub" onClose={() => void githubAction("cancel")}>
          <Switch>
            <Match when={["created", "authorizing", "exchanging"].includes(operation().state)}>
              <p class="ob-dialog-sub">Approve Zuse in the GitHub tab that just opened.</p>
              <div class="ob-wait" role="status"><GlyphSpinner box={13} cell={1.5} decorative /><span>Waiting for you to approve</span></div>
            </Match>
            <Match when={operation().state === "choosing"}>
              <p class="ob-dialog-sub">{operation().user?.login ? `Signed in as ${operation().user!.login}. ` : ""}Choose where Zuse can see repositories.</p>
              <div class="ob-list">
                <For each={operation().installations ?? []} fallback={<div class="ob-row ob-muted">No installations yet. Install the app, then check again.</div>}>
                  {install => (
                    <div class="ob-row">
                      <span class="ob-row-text"><span class="ob-row-title">{install.accountLogin}</span><Show when={install.suspended}><span class="ob-row-sub">Suspended</span></Show></span>
                      <button type="button" class="ob-secondary" disabled={install.suspended || !!busy()} onClick={() => void githubAction("select", { installationId: install.installationId })}>Connect</button>
                    </div>
                  )}
                </For>
              </div>
              <div class="ob-links">
                <Show when={operation().installUrl?.startsWith("https://github.com/apps/") ? operation().installUrl : null}>
                  {url => <button type="button" class="ob-link" onClick={() => window.open(url(), "_blank", "noopener")}>Install on another account</button>}
                </Show>
                <button type="button" class="ob-link" disabled={!!busy()} onClick={() => void githubAction("status")}>Check again</button>
              </div>
            </Match>
            <Match when={operation().state === "confirming"}>
              <p class="ob-dialog-sub">Signed in as {operation().user?.login ?? "a GitHub account"}. If you didn't just sign in, cancel.</p>
              <Numbered n={1} label="Copy the code shown in the GitHub tab" />
              <Numbered n={2} label="Paste it here">
                <input class="ob-input ob-mono" aria-label="Confirmation code" placeholder="Code" autocomplete="one-time-code" value={code()} onInput={e => setCode(e.currentTarget.value)} onKeyDown={e => { if (e.key === "Enter") void githubAction("confirm", { confirmationCode: code() }); }} />
              </Numbered>
              <Primary busy={busy() === "confirm"} disabled={!code().trim()} onClick={() => void githubAction("confirm", { confirmationCode: code() })}>Confirm</Primary>
            </Match>
            <Match when={["expired", "cancelled", "failed"].includes(operation().state)}>
              <p class="ob-dialog-sub">{operation().state === "expired" ? "The GitHub sign-in expired." : operation().state === "cancelled" ? "The GitHub sign-in was cancelled." : "GitHub couldn't finish connecting."}</p>
              <Primary busy={busy() === "start"} onClick={() => void connectGithub()}>Try again</Primary>
            </Match>
          </Switch>
          <ErrorLine message={cloud.githubConnect.error} />
        </Dialog>
      )}
    </Show>
  );
}

function RepositoriesStep(props: Nav) {
  const [query, setQuery] = createSignal("");
  const [picked, setPicked] = createSignal<string[]>([]);
  const added = createMemo(() => new Set(cloud.repos.projects.map(p => p.repositoryIdentity.replace(/^github\.com\//, "").toLowerCase())));
  const repos = createMemo(() => {
    const needle = query().trim().toLowerCase();
    return (cloud.repos.github?.repositories ?? []).filter(repo => !needle || repo.nameWithOwner.toLowerCase().includes(needle));
  });
  const toggle = (name: string) => setPicked(list => (list.includes(name) ? list.filter(n => n !== name) : [...list, name]));
  const connecting = () => cloud.repos.connecting.length > 0;
  const add = () => {
    const names = new Set(picked());
    const chosen = (cloud.repos.github?.repositories ?? []).filter(repo => names.has(repo.nameWithOwner));
    if (chosen.length) void connectRepositories(chosen);
  };
  return (
    <Step title="Choose repositories" sub="Agents can work in these. Add more any time in Settings." footer={<Footer back={props.back} skip={props.skip} />}>
      <label class="ob-search">
        <Icon name="magnifer" size={14} />
        <input type="search" placeholder="Search repositories…" aria-label="Search repositories" value={query()} onInput={e => setQuery(e.currentTarget.value)} />
      </label>
      <div class="ob-list ob-scroll" role="listbox" aria-multiselectable="true" aria-label="Repositories">
        <For each={repos()} fallback={<div class="ob-row ob-muted">{cloud.repos.listing ? "Loading repositories…" : query() ? "No repositories match." : "No repositories are visible to Zuse yet."}</div>}>
          {repo => {
            const included = () => added().has(repo.nameWithOwner.toLowerCase());
            const selected = () => included() || picked().includes(repo.nameWithOwner);
            return (
              <button type="button" class="ob-row ob-choice" role="option" aria-selected={selected() ? "true" : "false"} disabled={included() || connecting()} onClick={() => toggle(repo.nameWithOwner)}>
                <span class="ob-check" aria-hidden="true"><Show when={selected()}><Icon name="check" size={11} /></Show></span>
                <span class="ob-row-title ob-grow">{repo.nameWithOwner}</span>
                <Show when={included()} fallback={<Show when={repo.isPrivate}><span class="ob-row-meta">Private</span></Show>}><span class="ob-row-meta">Added</span></Show>
              </button>
            );
          }}
        </For>
      </div>
      <div class="ob-list-foot">
        <span>{picked().length ? `${picked().length} selected` : `${repos().length} available`}</span>
        <span class="ob-links">
          <button type="button" class="ob-link" onClick={() => void connectGithub()}>Manage GitHub access</button>
          <button type="button" class="ob-link" disabled={cloud.repos.listing} onClick={() => void loadRepositories()}>Check again</button>
        </span>
      </div>
      <Primary disabled={!picked().length} busy={connecting()} onClick={add}>
        {connecting() ? `Adding ${cloud.repos.connecting.length} ${cloud.repos.connecting.length === 1 ? "repository" : "repositories"}…` : picked().length > 1 ? `Add ${picked().length} repositories` : "Add repository"}
      </Primary>
      <ErrorLine message={cloud.repos.error} />
      <GithubDialog />
    </Step>
  );
}

const AGENTS: { id: AgentId; harness: string; name: string; plan: string; site: string; device: boolean }[] = [
  { id: "claude", harness: "claude-code", name: "Claude Code", plan: "Uses your Claude subscription", site: "Claude", device: false },
  { id: "codex", harness: "codex", name: "Codex", plan: "Uses your ChatGPT plan", site: "OpenAI", device: true },
  { id: "grok", harness: "grok", name: "Grok", plan: "Uses your SuperGrok plan", site: "xAI", device: true },
];

function AgentsStep(props: Nav) {
  const [open, setOpen] = createSignal<AgentId | null>(null);
  const connect = (agent: (typeof AGENTS)[number]) => {
    clearAgentError();
    setOpen(agent.id);
    if (agent.device) void startAgentLogin(agent.id);
  };
  const close = () => { if (agentState.login) void cancelAgentLogin(); setOpen(null); };
  // A device sign-in that completes closes its dialog.
  createEffect(() => open() && agentConnected(open()!), connected => { if (connected) setOpen(null); });
  return (
    <Step title="Connect your agents" sub="Sign in with the subscriptions you already have. Tasks run on your own plans." footer={<Footer back={props.back} skip={props.skip} />}>
      <div class="ob-list">
        <For each={AGENTS}>
          {agent => {
            const connection = () => agentState.connections.find(row => row.agent === agent.id && row.state === "connected");
            return (
              <div class="ob-row">
                <span class="ob-mark"><BrandMark harness={agent.harness} size={16} /></span>
                <span class="ob-row-text">
                  <span class="ob-row-title">{agent.name}</span>
                  <span class="ob-row-sub">{connection() ? `Connected${connection()!.accountLabel ? ` · ${connection()!.accountLabel}` : ""}` : agent.plan}</span>
                </span>
                <Show when={!connection()} fallback={<Icon name="check" size={14} class="ob-ok" />}>
                  <button type="button" class="ob-secondary" disabled={!!agentState.busy} onClick={() => connect(agent)}>Connect</button>
                </Show>
              </div>
            );
          }}
        </For>
      </div>
      <Primary disabled={!agentConnected()} onClick={props.next}>{agentConnected() ? "Continue" : "Connect one to continue"}</Primary>
      <ErrorLine message={open() ? null : agentState.error} />
      <Show when={AGENTS.find(agent => agent.id === open())}>{agent => <AgentDialog agent={agent()} onClose={close} />}</Show>
    </Step>
  );
}

function AgentDialog(props: { agent: (typeof AGENTS)[number]; onClose: () => void }) {
  const [secret, setSecret] = createSignal("");
  const [apiKey, setApiKey] = createSignal(false);
  const login = () => (agentState.login?.agent === props.agent.id ? agentState.login : null);
  const copy = async (text: string) => { if (await writeClipboard(text)) toast("Copied"); };
  const submit = async () => { if (await configureAgent(props.agent.id, apiKey() ? "api-key" : "setup-token", secret())) props.onClose(); };
  return (
    <Dialog icon={<BrandMark harness={props.agent.harness} size={18} />} title={`Connect ${props.agent.name}`} onClose={props.onClose}>
      <Show
        when={props.agent.device && !apiKey()}
        fallback={
          <>
            <Show
              when={!apiKey()}
              fallback={<p class="ob-dialog-sub">Paste an API key. It's stored for your cloud tasks only.</p>}
            >
              <p class="ob-dialog-sub">Create a token with your Claude subscription, then paste it here.</p>
              <Numbered n={1} label="Run this in a terminal">
                <button type="button" class="ob-chip ob-mono" onClick={() => void copy("claude setup-token")}>claude setup-token<Icon name="copy" size={12} /></button>
              </Numbered>
            </Show>
            <Numbered n={apiKey() ? 1 : 2} label={apiKey() ? "API key" : "Paste the token"}>
              <input class="ob-input ob-mono" type="password" aria-label={apiKey() ? "API key" : "Setup token"} autocomplete="off" value={secret()} onInput={e => setSecret(e.currentTarget.value)} onKeyDown={e => { if (e.key === "Enter") void submit(); }} />
            </Numbered>
            <Primary disabled={!secret().trim()} busy={agentState.busy === props.agent.id} onClick={() => void submit()}>Connect</Primary>
            <button type="button" class="ob-link ob-center" onClick={() => { setApiKey(!apiKey()); setSecret(""); }}>{apiKey() ? (props.agent.device ? "Sign in with a code instead" : "Use a setup token instead") : "Use an API key instead"}</button>
          </>
        }
      >
        <p class="ob-dialog-sub">Sign in to {props.agent.site} with a one-time code.</p>
        <Show when={login()} fallback={<div class="ob-wait" role="status"><GlyphSpinner box={13} cell={1.5} decorative /><span>Starting sign-in…</span></div>}>
          {current => (
            <>
              <Numbered n={1} label="Copy this code">
                <button type="button" class="ob-chip ob-mono" disabled={!current().verificationCode} onClick={() => void copy(current().verificationCode ?? "")}>{current().verificationCode ?? "…"}<Icon name="copy" size={12} /></button>
              </Numbered>
              <Numbered n={2} label={`Approve it on ${props.agent.site}`}>
                <button type="button" class="ob-chip" disabled={!current().verificationUrl?.startsWith("https://")} onClick={() => window.open(current().verificationUrl!, "_blank", "noopener")}>Open {props.agent.site}<Icon name="arrow-up-right" size={12} /></button>
              </Numbered>
              <Show
                when={["queued", "authorizing"].includes(current().state)}
                fallback={<><p class="ob-error">{current().state === "expired" ? "The code expired." : "The sign-in didn't finish."}</p><Primary onClick={() => void startAgentLogin(props.agent.id)}>Get a new code</Primary></>}
              >
                <div class="ob-wait" role="status"><GlyphSpinner box={13} cell={1.5} decorative /><span>Waiting for you to approve</span></div>
              </Show>
            </>
          )}
        </Show>
        <button type="button" class="ob-link ob-center" onClick={() => { void cancelAgentLogin(); setApiKey(true); }}>Use an API key instead</button>
      </Show>
      <ErrorLine message={agentState.error} />
    </Dialog>
  );
}

// Build phases, folded into four steps a person can follow.
const PHASES: [string[], string][] = [
  [["queued", "allocate"], "Start a build machine"],
  [["prepare", "building"], "Clone repositories and install agents"],
  [["capture", "sanitizing"], "Save the snapshot"],
  [["verify", "cleanup", "promote", "retire-images"], "Verify and publish"],
];

function EnvironmentStep(props: Nav) {
  const imageState = () => cloud.image.value?.state ?? "unknown";
  const building = () => cloud.image.building || imageState() === "building";
  const ready = () => ["ready", "outdated"].includes(imageState());
  const failed = () => ["failed", "auth-broken"].includes(imageState());
  const repos = () => cloud.repos.projects.length;
  // Arriving here with repositories and no environment starts the first build.
  let started = false;
  createEffect(() => [imageState(), repos(), cloud.image.loading] as const, ([value, count, loading]) => {
    if (started || loading || count === 0 || value !== "not-built") return;
    started = true;
    void buildImage("update");
  });
  const phase = () => {
    if (ready()) return PHASES.length;
    const current = cloud.image.value?.progressPhase ?? (cloud.image.building ? "queued" : "prepare");
    return Math.max(0, PHASES.findIndex(([ids]) => ids.includes(current)));
  };
  return (
    <Step
      title={ready() ? "Your environment is ready" : failed() ? "The environment build failed" : repos() ? "Preparing your environment" : "Add a repository first"}
      sub={repos() ? "Zuse installs your repositories and agents once. Every task starts from this snapshot." : "The environment is built from the repositories you choose."}
      footer={<Footer back={props.back} skip={ready() || building() ? undefined : props.skip} />}
    >
      <Show when={repos()}>
        <ol class="ob-phases">
          <For each={PHASES}>
            {([, label], i) => {
              const status = () => (i() < phase() ? "done" : i() === phase() && building() ? "current" : failed() && i() === phase() ? "error" : "pending");
              return (
                <li data-state={status()}>
                  <Switch fallback={<span class="ob-phase-mark" aria-hidden="true" />}>
                    <Match when={status() === "done"}><Icon name="check" size={13} class="ob-ok" /></Match>
                    <Match when={status() === "current"}><GlyphSpinner box={13} cell={1.5} decorative /></Match>
                    <Match when={status() === "error"}><Icon name="close" size={13} class="ob-error-icon" /></Match>
                  </Switch>
                  <span>{label}</span>
                </li>
              );
            }}
          </For>
        </ol>
        <p class="ob-note">{cloud.repos.projects.map(p => p.displayName).join(", ")}</p>
      </Show>
      <Switch>
        <Match when={ready()}><Primary onClick={() => { finishOnboarding(); }}>Open Zuse</Primary></Match>
        <Match when={failed()}>
          <Primary busy={cloud.image.building} onClick={() => void buildImage("update")}>Try again</Primary>
          <Show when={cloud.image.value?.errorCode}>{code => <p class="ob-error">{code()}</p>}</Show>
        </Match>
        <Match when={building()}><Primary onClick={() => finishOnboarding()}>Continue while it builds</Primary></Match>
        <Match when={!repos()}><Primary onClick={() => props.goto("repositories")}>Choose repositories</Primary></Match>
        <Match when={true}><Primary busy={cloud.image.building || cloud.image.loading} onClick={() => void (cloud.image.value ? buildImage("update") : loadImage())}>Prepare environment</Primary></Match>
      </Switch>
      <ErrorLine message={cloud.image.error} />
    </Step>
  );
}

function Numbered(props: { n: number; label: string; children?: JSX.Element }) {
  return (
    <div class="ob-numbered">
      <span class="ob-n">{props.n}</span>
      <span class="ob-numbered-label">{props.label}</span>
      <Show when={props.children}><span class="ob-numbered-action">{props.children}</span></Show>
    </div>
  );
}

function Dialog(props: { icon: JSX.Element; title: string; onClose: () => void; children: JSX.Element }) {
  const onKey = (event: KeyboardEvent) => { if (event.key === "Escape") props.onClose(); };
  document.addEventListener("keydown", onKey);
  onCleanup(() => document.removeEventListener("keydown", onKey));
  return (
    <div class="ob-scrim" onMouseDown={event => { if (event.target === event.currentTarget) props.onClose(); }}>
      <div class="ob-dialog" role="dialog" aria-modal="true" aria-label={props.title}>
        <div class="ob-dialog-head">
          <span class="ob-mark ob-mark-lg">{props.icon}</span>
          <button type="button" class="ob-close" aria-label="Close" onClick={() => props.onClose()}><Icon name="close" size={14} /></button>
        </div>
        <h2 class="ob-dialog-title">{props.title}</h2>
        {props.children}
      </div>
    </div>
  );
}
