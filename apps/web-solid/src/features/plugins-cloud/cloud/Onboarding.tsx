// Full-page setup for the hosted app: one question per screen, beside the art, in the desktop app's order
// (crates/viewport/src/onboarding). Everything here works with a browser alone.
import { state } from "@/core/store";
import { BrandMark } from "@/features/composer/assets";
import { draftCloudChat } from "@/features/composer/cloud";
import { addComputer } from "@/features/connection/add";
import { setWebMode } from "@/features/connection/computers";
import { signOutOfAccount } from "@/features/connection/signin";
import { InviteComposer, InviteResults, inviteReady } from "@/features/team/Invite";
import { expiryLabel, roleLabel, validEmail } from "@/features/team/model";
import { inviteMore, sendInvitations, team } from "@/features/team/state";
import { DiscordConnect } from "@/features/team/Discord";
import { SlackConnect } from "@/features/team/Slack";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { createEffect, createMemo, createSignal, For, Match, onCleanup, Show, Switch } from "solid-js";
import { accountError, accountLoaded, accountSession, login, openExternal, owner, ownerKey, signedIn, signIn, user } from "../account";
import { AgentDialog, AGENTS, GithubDialog, type CloudAgentKind } from "./ConnectDialogs";
import { STARTER_TASKS, workspaceSuggestion } from "./flow";
import { baseBuild, buildBaseComputer, loadMachine, machine, rebuildMachine, repositorySlug, setupChatPrompt } from "./machine";
import { CLOUD_TRIAL_OFFER, dollars } from "./money";
import { buyPlan, canGoBack, closeOnboarding, currentStep, goBack, joinWorkspace, leadsToBaseComputer, manualOnboarding, nameWorkspace, next, onboardingReady, otherPlan, planActive, skipStep } from "./onboarding";
import { Connected, Dialog, ErrorLine, Footer, IconTile, ListRow, Note, Numbered, Primary, Step, Waiting } from "./OnboardingParts";
import { FALLBACK_CATALOG, offerFeatures, SETUP_CALL_URL, vcpuHoursLabel } from "./plans";
import {
  agentConnected, agentState, cancelAgentLogin, canManageRepositories, checkoutPhase, checkoutSlow, clearAgentError, cloud, connectGithub, connectRepositories,
  loadAgents, loadBilling, loadContext, loadRepositories, loadSubscription, loadWorkspaces, reopenCheckout, startAgentLogin, type AgentId,
} from "./state";
import type { PlanOffer } from "./types";
import "./onboarding.css";

const footer = (skipLabel?: string) => <Footer back={canGoBack() ? goBack : undefined} skip={skipStep} skipLabel={skipLabel} />;

export function Onboarding() {
  // Account-bound sources reset when the workspace changes; only load once onboarding is actually shown.
  createEffect(() => [onboardingReady(), ownerKey(owner()), cloud.billing.loaded, cloud.repos.loaded, agentState.loaded, cloud.context.loaded, cloud.workspaces.loaded, machine.loaded] as const, ([ready, key, billing, repos, agents, context, workspaces, base]) => {
    if (!ready || !key) return;
    if (!context) void loadContext();
    if (!workspaces) void loadWorkspaces();
    if (!billing) void loadBilling();
    if (!repos) void loadRepositories();
    if (!agents) void loadAgents();
    if (!base) void loadMachine();
  });
  const art = () => !(currentStep() === "plan" && choosingPlan());
  return (
    <main class="ob" aria-label="Set up Zuse" data-art={art() ? undefined : "false"}>
      <section class="ob-pane">
        <header class="ob-top">
          <Icon name="zuse-logo" size={18} />
          <span class="ob-brand">Zuse</span>
          <span class="ob-spacer" />
          <Show when={manualOnboarding()}>
            <button type="button" class="ob-quiet" onClick={() => closeOnboarding()}>Back to app</button>
          </Show>
          <Show when={signedIn()}>
            <button type="button" class="ob-quiet" onClick={() => void signOutOfAccount()}>Sign out</button>
          </Show>
        </header>
        <div class="ob-column" data-wide={art() ? undefined : "true"}>
          <Show when={team.welcome && currentStep() !== "workspace"}>
            <p class="ob-arrival" role="status"><Icon name="check" size={13} />{team.welcome!.joined ? `You joined ${team.welcome!.name}` : `${team.welcome!.name} is ready`}</p>
          </Show>
          <Switch fallback={<Loading />}>
            <Match when={!signedIn()}><Entry /></Match>
            <Match when={!onboardingReady()}><Loading /></Match>
            <Match when={currentStep() === "workspace"}><WorkspaceStep /></Match>
            <Match when={currentStep() === "invite"}><InviteStep /></Match>
            <Match when={currentStep() === "repositories"}><RepositoriesStep /></Match>
            <Match when={currentStep() === "agents"}><AgentsStep /></Match>
            <Match when={currentStep() === "anywhere"}><AnywhereStep /></Match>
            <Match when={currentStep() === "plan"}><PlanStep /></Match>
            <Match when={currentStep() === "base-computer"}><BaseComputerStep /></Match>
          </Switch>
        </div>
      </section>
      <Show when={art()}><div class="ob-art" aria-hidden="true" /></Show>
    </main>
  );
}

function Loading() {
  return <div class="ob-loading" role="status"><GlyphSpinner box={16} cell={1.75} decorative /><span>Loading your account…</span></div>;
}

// Sign in ------------------------------------------------------------------------------------------------------------

function Entry() {
  const [computer, setComputer] = createSignal(false);
  return <Show when={!computer()} fallback={<ComputerStep back={() => setComputer(false)} />}><SignInStep computer={() => setComputer(true)} /></Show>;
}

function SignInStep(props: { computer: () => void }) {
  const connecting = () => !accountLoaded() || state.connection.kind !== "connected";
  return (
    <Step title="Sign in to Zuse" sub="Your workspace, repositories and agents follow you to every computer.">
      <Show when={login()?.userCode}>
        {code => <div class="ob-code" role="status"><span>Confirm this code on the sign-in page</span><strong>{code()}</strong></div>}
      </Show>
      <Primary busy={accountSession.busy || connecting()} onClick={() => { setWebMode("cloud"); void signIn(); }}>
        {accountSession.busy ? "Opening sign-in…" : connecting() ? "Connecting…" : "Sign in or create an account"}
      </Primary>
      <ErrorLine message={accountError()} />
      <button type="button" class="ob-link ob-center" onClick={() => props.computer()}>Connect to Zuse on your own computer instead</button>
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

// Workspace and team -------------------------------------------------------------------------------------------------

function WorkspaceStep() {
  const [own, setOwn] = createSignal(false);
  const [typed, setTyped] = createSignal<string | null>(null);
  const name = () => typed() ?? workspaceSuggestion(user());
  const invitation = () => (own() ? undefined : team.invitations[0]);
  const create = () => { if (name().trim() && !team.busy) void nameWorkspace(name()); };
  return (
    <Show
      when={invitation()}
      fallback={
        <Step title="Name your workspace" sub="Your team, repositories and agents live here. You can rename it any time.">
          <input class="ob-input ob-input-lg" aria-label="Workspace name" maxlength={64} autocomplete="organization" autofocus value={name()} disabled={!!team.busy} onInput={e => setTyped(e.currentTarget.value)} onKeyDown={e => { if (e.key === "Enter") create(); }} />
          <Primary disabled={!name().trim()} busy={!!team.busy} onClick={create}>{team.busy ? "Creating…" : "Continue"}</Primary>
          <ErrorLine message={team.error} />
          <Show when={own() && team.invitations.length}>
            <button type="button" class="ob-link ob-center" onClick={() => setOwn(false)}>Join an invitation instead</button>
          </Show>
        </Step>
      }
    >
      {first => (
        <Step title={`Join ${first().workspaceName ?? "your team"}`} sub="You were invited. Join to work with your team's repositories and agents.">
          <div class="ob-list">
            <For each={team.invitations}>
              {row => (
                <ListRow
                  mark={<IconTile icon="home" />}
                  title={row.workspaceName ?? "Workspace"}
                  sub={[`${row.inviterName ?? "A teammate"} invited you as ${roleLabel(row.role)}`, expiryLabel(row.expiresAt)].filter(Boolean).join(" · ")}
                >
                  <Show when={team.invitations.length > 1}>
                    <button type="button" class="ob-secondary" disabled={!!team.busy} onClick={() => void joinWorkspace(row.id)}>{team.target === row.id ? "Joining…" : "Join"}</button>
                  </Show>
                </ListRow>
              )}
            </For>
          </div>
          <Primary busy={!!team.busy} onClick={() => void joinWorkspace(first().id)}>{team.busy ? "Joining…" : `Join ${first().workspaceName ?? "workspace"}`}</Primary>
          <ErrorLine message={team.error} />
          <button type="button" class="ob-link ob-center" onClick={() => setOwn(true)}>Create my own workspace instead</button>
        </Step>
      )}
    </Show>
  );
}

function InviteStep() {
  const [typed, setTyped] = createSignal("");
  const ready = () => inviteReady(typed());
  const sending = () => team.busy === "invite";
  const finished = () => !sending() && team.results.length > 0 && !team.chips.length && !typed().trim();
  const anySent = () => team.results.some(row => row.state === "sent");
  const heading = () => (finished() ? (anySent() ? "Invitations sent" : "No new invitations sent") : "Invite your team");
  const sub = () => (!finished()
    ? "Teammates share this workspace's repositories, agents and billing. Their chats stay private until they share them."
    : anySent() ? "They'll get an email with a link to join. You can invite more any time from Settings → Workspace." : "Nobody new was invited. Each address below says why.");
  const send = async () => {
    if (finished()) return next();
    const text = typed();
    setTyped("");
    await sendInvitations(text);
  };
  return (
    <Step title={heading()} sub={sub()} footer={finished() ? undefined : footer()}>
      <InviteResults />
      <Show when={!finished()} fallback={<button type="button" class="ob-link ob-start" onClick={inviteMore}>Invite more people</button>}>
        <InviteComposer typed={typed()} onTyped={setTyped} onSubmit={() => void send()} />
      </Show>
      <Primary disabled={!finished() && (!ready().length || !ready().every(validEmail))} busy={sending()} onClick={() => void send()}>
        {finished() ? "Continue" : sending() ? "Sending…" : ready().length > 1 ? `Send ${ready().length} invitations` : ready().length === 1 ? "Send invitation" : "Add an email to invite"}
      </Primary>
      <ErrorLine message={team.error} />
    </Step>
  );
}

// Repositories -------------------------------------------------------------------------------------------------------

function RepositoriesStep() {
  const github = () => cloud.repos.github;
  const connected = () => !!github()?.installations.some(install => !install.suspended);
  const loading = () => !github() && !cloud.repos.error;
  // GitHub approval happens in another tab; look again on return.
  const check = () => { if (!cloud.githubConnect.operation) void loadRepositories(); };
  window.addEventListener("focus", check);
  onCleanup(() => window.removeEventListener("focus", check));
  return (
    <Show when={connected() || cloud.repos.projects.length > 0} fallback={
      <Step title="Connect GitHub" sub="Agents work in their own cloud computer and only see the repositories you pick." footer={footer()}>
        <Show when={github()?.configured !== false} fallback={<><Note>GitHub isn't available on this service yet. You can connect it later in Settings.</Note><Primary onClick={next}>Continue</Primary></>}>
          <Primary icon="site-github" busy={loading() || cloud.githubConnect.busy === "start"} onClick={() => void connectGithub()}>{loading() ? "Checking GitHub…" : "Continue with GitHub"}</Primary>
        </Show>
        <ErrorLine message={cloud.githubConnect.error ?? cloud.repos.error} />
        <GithubDialog />
      </Step>
    }>
      <ChooseRepositories />
    </Show>
  );
}

function ChooseRepositories() {
  const [query, setQuery] = createSignal("");
  const [picked, setPicked] = createSignal<string[]>([]);
  const added = createMemo(() => new Set(cloud.repos.projects.map(project => repositorySlug(project).toLowerCase())));
  const all = () => cloud.repos.github?.repositories ?? [];
  const repos = createMemo(() => {
    const needle = query().trim().toLowerCase();
    return needle ? all().filter(repo => repo.nameWithOwner.toLowerCase().includes(needle)) : all();
  });
  // A repository that was added is no longer waiting; one that failed stays picked to try again.
  const waiting = createMemo(() => picked().filter(name => !added().has(name.toLowerCase())));
  const connecting = () => cloud.repos.connecting.length > 0;
  const toggle = (name: string) => setPicked(list => (list.includes(name) ? list.filter(other => other !== name) : [...list, name]));
  const [adding, setAdding] = createSignal(false);
  const add = async () => {
    const names = new Set(waiting());
    setAdding(true);
    await connectRepositories(all().filter(repo => names.has(repo.nameWithOwner)));
  };
  createEffect(() => [adding(), connecting(), waiting().length] as const, ([started, busy, left]) => {
    if (!started || busy) return;
    if (!left) { setAdding(false); next(); }
    else if (cloud.repos.error) setAdding(false);
  });
  return (
    <Step title="Choose repositories" sub="Agents can work on these. Add more any time in Settings." footer={footer()}>
      <label class="ob-search">
        <Icon name="magnifer" size={14} />
        <input type="search" placeholder="Search repositories…" aria-label="Search repositories" value={query()} onInput={e => setQuery(e.currentTarget.value)} />
      </label>
      <div class="ob-list ob-scroll" role="listbox" aria-multiselectable="true" aria-label="Repositories">
        <For each={repos()} fallback={<div class="ob-row ob-muted">{cloud.repos.listing || cloud.repos.githubLoading ? "Loading repositories…" : query() ? "No repositories match." : "No repositories are visible to Zuse yet."}</div>}>
          {repo => {
            const included = () => added().has(repo.nameWithOwner.toLowerCase());
            const selected = () => included() || picked().includes(repo.nameWithOwner);
            return (
              <button type="button" class="ob-row ob-choice" role="option" aria-selected={selected() ? "true" : "false"} disabled={included() || connecting()} onClick={() => toggle(repo.nameWithOwner)}>
                <span class="ob-check" aria-hidden="true"><Show when={selected()}><Icon name="check" size={11} /></Show></span>
                <span class="ob-row-title ob-grow">{repo.nameWithOwner}</span>
                <span class="ob-row-meta">{included() ? "Added" : repo.isPrivate ? "Private" : ""}</span>
              </button>
            );
          }}
        </For>
      </div>
      <div class="ob-list-foot">
        <span>{waiting().length ? `${waiting().length} selected` : `${repos().length} available`}</span>
        <span class="ob-links">
          <button type="button" class="ob-link" onClick={() => void connectGithub()}>Manage GitHub access</button>
          <button type="button" class="ob-link" disabled={cloud.repos.listing} onClick={() => void loadRepositories()}>Check again</button>
        </span>
      </div>
      <Primary disabled={!waiting().length && !added().size} busy={connecting()} onClick={() => (waiting().length ? void add() : next())}>
        {connecting() ? "Adding…" : waiting().length > 1 ? `Add ${waiting().length} repositories` : waiting().length ? "Add 1 repository" : added().size ? "Continue" : "Choose one to continue"}
      </Primary>
      <ErrorLine message={cloud.githubConnect.error ?? cloud.repos.error} />
      <GithubDialog />
    </Step>
  );
}

// Subscriptions and integrations -------------------------------------------------------------------------------------

function AgentsStep() {
  const [open, setOpen] = createSignal<AgentId | null>(null);
  const connect = (agent: CloudAgentKind) => {
    clearAgentError();
    setOpen(agent.id);
    if (agent.method !== "token") void startAgentLogin(agent.id);
  };
  const close = () => { if (agentState.login) void cancelAgentLogin(); setOpen(null); };
  // A sign-in that completes closes its dialog.
  createEffect(() => open() && agentConnected(open()!), done => { if (done) setOpen(null); });
  return (
    <Step title="Bring your AI subscriptions" sub="Run cloud agents on the plans you already pay for. Only your chats in this workspace use them." footer={footer()}>
      <div class="ob-list">
        <For each={AGENTS}>
          {agent => (
            <ListRow mark={<span class="ob-mark"><BrandMark harness={agent.harness} size={16} /></span>} title={agent.name} sub={agent.plan}>
              <Show when={!agentConnected(agent.id)} fallback={<Connected />}>
                <button type="button" class="ob-secondary" aria-label={`Connect ${agent.name}`} disabled={!!agentState.busy} onClick={() => connect(agent)}>Connect</button>
              </Show>
            </ListRow>
          )}
        </For>
      </div>
      <Primary disabled={!agentConnected()} onClick={next}>{agentConnected() ? "Continue" : "Connect one to continue"}</Primary>
      <ErrorLine message={open() ? null : agentState.error} />
      <Show when={AGENTS.find(agent => agent.id === open())}>{agent => <AgentDialog agent={agent()} onClose={close} />}</Show>
    </Step>
  );
}

function AnywhereStep() {
  return (
    <Step title="Work from anywhere" sub="Agents get more done when they're where you already work." footer={footer()}>
      <div class="ob-list">
        <SlackConnect />
        <DiscordConnect />
        <ListRow mark={<IconTile icon="site-linear" />} title="Linear" sub="Hand issues to agents"><span class="ob-row-meta">In Plugins after setup</span></ListRow>
        <ListRow mark={<IconTile icon="laptop" />} title="Desktop app" sub="Optional. Run agents on your own computer">
          <button type="button" class="ob-secondary" onClick={() => openExternal("https://www.zuse.sh/download")}>Download</button>
        </ListRow>
        <ListRow mark={<IconTile icon="smartphone" />} title="Phone" sub="Open code.zuse.sh in your phone's browser"><Connected label="Ready" /></ListRow>
      </div>
      <Primary onClick={next}>Continue</Primary>
    </Step>
  );
}

// Plan and base computer ---------------------------------------------------------------------------------------------

const choosingPlan = () => !planActive() && checkoutPhase().kind !== "waiting";
const offerName = (offerId: string) =>
  offerId === CLOUD_TRIAL_OFFER ? "Cloud trial" : (cloud.billing.catalog ?? FALLBACK_CATALOG).plans.find(plan => plan.offerId === offerId)?.name ?? "Cloud";

function PlanStep() {
  // Paying can finish in another tab; look again on return.
  const check = () => void loadSubscription();
  window.addEventListener("focus", check);
  onCleanup(() => window.removeEventListener("focus", check));
  const phase = checkoutPhase;
  return (
    <Switch>
      <Match when={planActive()}>
        <Step title="Cloud is ready" sub="Your plan is active. Next, the computer every cloud chat starts from." footer={<span />}>
          <div class="ob-list">
            <ListRow mark={<IconTile icon="cloud" />} title="Cloud is active" sub="Ready for this workspace's cloud chats"><Connected label="Paid" /></ListRow>
            <ListRow mark={<IconTile icon="calendar" />} title="1-on-1 setup call" sub="Included with your subscription. We'll help set up your repositories, agents, and team.">
              <button type="button" class="ob-secondary" onClick={() => openExternal(SETUP_CALL_URL)}>Book a call</button>
            </ListRow>
          </div>
          <Primary onClick={next}>{leadsToBaseComputer() ? "Set up your base computer" : "Continue"}</Primary>
        </Step>
      </Match>
      <Match when={phase().kind === "waiting" ? (phase() as { offerId: string; url: string | null }) : null}>
        {waiting => (
          <Step title="Finish checkout in your browser" sub="Your plan starts as soon as the payment goes through." footer={<><button type="button" class="ob-quiet" onClick={otherPlan}><Icon name="arrow-left" size={13} /> Choose another plan</button><button type="button" class="ob-quiet" onClick={skipStep}>Not now</button></>}>
            <div class="ob-list"><ListRow mark={<span class="ob-mark"><GlyphSpinner box={14} cell={1.5} decorative /></span>} title={checkoutSlow() ? "Still waiting for your payment" : "Waiting for checkout"} sub={offerName(waiting().offerId)} /></div>
            <Note>{checkoutSlow() ? "If you closed the checkout tab, reopen it, or choose another plan." : "Pay in the browser tab that opened. This page moves on by itself once your plan is active."}</Note>
            <Primary icon="arrow-up-right" disabled={!waiting().url} onClick={reopenCheckout}>Reopen checkout</Primary>
          </Step>
        )}
      </Match>
      <Match when={phase().kind !== "waiting"}><ChoosePlan /></Match>
    </Switch>
  );
}

function ChoosePlan() {
  const catalog = () => cloud.billing.catalog ?? FALLBACK_CATALOG;
  const failed = () => { const phase = checkoutPhase(); return phase.kind === "failed" ? phase : null; };
  const contact = () => { const url = catalog().enterpriseContactUrl; if (url.startsWith("mailto:")) location.href = url; else openExternal(url); };
  return (
    <Step wide title="Choose a plan for Cloud" sub="Cloud agents work on their own computers and keep going after you close this tab." footer={<Footer back={canGoBack() ? goBack : undefined} />}>
      <Show when={cloud.billing.subscribed !== null} fallback={<><Waiting>Checking your workspace's plan…</Waiting><ErrorLine message={cloud.billing.error} /></>}>
        <Show when={failed()}>
          {failure => (
            <div class="ob-alert" role="alert">
              <Icon name="danger-triangle" size={16} />
              <span class="ob-row-text"><span class="ob-row-title">Checkout couldn't start</span><span class="ob-row-sub">{failure().error}</span></span>
              <button type="button" class="ob-secondary" onClick={() => buyPlan(failure().offerId)}>Try again</button>
            </div>
          )}
        </Show>
        <div class="ob-plans">
          <For each={catalog().plans}>{offer => <PlanCard offer={offer} />}</For>
          <div class="ob-plan">
            <div class="ob-plan-head"><span>Enterprise</span></div>
            <p class="ob-plan-price"><strong>Custom</strong></p>
            <p class="ob-plan-note">For your team</p>
            <button type="button" class="ob-plan-action" onClick={contact}>Contact us</button>
            <ul><li>vCPU-hours sized to your team</li><li>Larger computers on request</li><li>Invoicing and priority support</li></ul>
          </div>
        </div>
        <div class="ob-plan-foot">
          <button type="button" class="ob-link" onClick={skipStep}>Not now</button>
          <Note>You can choose a plan any time in Settings → Billing.</Note>
        </div>
      </Show>
    </Step>
  );
}

function PlanCard(props: { offer: PlanOffer }) {
  const catalog = () => cloud.billing.catalog ?? FALLBACK_CATALOG;
  const starter = () => props.offer.planId === "cloud";
  const trial = () => starter() && catalog().trialAvailable && cloud.billing.subscribed === false;
  const offerId = () => (trial() ? CLOUD_TRIAL_OFFER : props.offer.offerId);
  const monthly = () => dollars(props.offer.priceMicros);
  const first = () => (catalog().trialDays === 7 ? "first week" : `first ${catalog().trialDays} days`);
  const opening = () => cloud.billing.checkoutBusy === offerId();
  return (
    <div class="ob-plan" data-featured={starter() ? "true" : undefined}>
      <div class="ob-plan-head"><span>{props.offer.name}</span><Show when={starter()}><span class="ob-tag">{trial() ? `${dollars(catalog().trialPriceMicros)} ${first()}` : "Recommended"}</span></Show></div>
      <p class="ob-plan-price"><strong>{trial() ? dollars(catalog().trialPriceMicros) : monthly()}</strong><span>{trial() ? first() : "/mo"}</span></p>
      <p class="ob-plan-note">{trial() ? `${vcpuHoursLabel(catalog().trialMachineMinutes)}, then ${monthly()}/mo. Once per card and account.` : "Billed monthly"}</p>
      <button type="button" class="ob-plan-action" data-primary={starter() ? "true" : undefined} disabled={!props.offer.available || !!cloud.billing.checkoutBusy} onClick={() => buyPlan(offerId())}>
        {opening() ? "Opening checkout…" : trial() ? `Start for ${dollars(catalog().trialPriceMicros)}` : `Choose ${props.offer.name}`}
      </button>
      <ul><For each={offerFeatures(props.offer)}>{line => <li>{line}</li>}</For></ul>
    </div>
  );
}

const projects = () => cloud.repos.projects.map(repositorySlug);
const carries = () => (projects().length === 1 ? "1 repository" : `${projects().length} repositories`);

function BaseComputerStep() {
  createEffect(() => [machine.loaded, machine.value?.revision, machine.value?.imageState, cloud.billing.subscribed, cloud.repos.projects.length] as const, () => { buildBaseComputer(); });
  const build = baseBuild;
  const editable = () => canManageRepositories() && machine.value?.canEdit !== false;
  const status = () => {
    const now = build();
    switch (now.kind) {
      case "loading": return { text: "Getting ready…", pill: "Starting", meter: 0.02 };
      case "starting": case "queued": return { text: `Waiting for a build machine · ${carries()}`, pill: "Queued", meter: 0.04 };
      case "building": return { text: `${now.phase} · ${carries()}`, pill: "Building", meter: now.fraction };
      case "ready": return { text: `Built with ${carries()}`, pill: "Ready", meter: null };
      case "failed": return { text: now.reason.replace("Its output is below.", "Its output is in Settings → Base computer.").replace("Details are below.", "Details are in Settings → Base computer."), pill: "Failed", meter: null };
    }
  };
  const open = () => {
    const prompt = setupChatPrompt(projects());
    const project = cloud.context.projects[0]?.projectId ?? cloud.repos.projects[0]?.projectId;
    next();
    draftCloudChat(prompt, { projectId: project, setup: true });
  };
  return (
    <Step title="This is your base computer" sub="Every cloud chat starts from it. We're building it now with the repositories you connected." footer={<Footer back={canGoBack() ? goBack : undefined} skip={editable() ? skipStep : undefined} skipLabel="Skip the setup chat" />}>
      <div class="ob-list">
        <ListRow mark={<IconTile icon="monitor" />} title="Base computer" sub={status().text}>
          <span class="ob-pill" data-tone={build().kind === "ready" ? "ready" : build().kind === "failed" ? "error" : undefined}>{status().pill}</span>
          <Show when={build().kind === "failed" && editable()}><button type="button" class="ob-secondary" disabled={!!machine.busy} onClick={() => void rebuildMachine()}>Try again</button></Show>
        </ListRow>
        <Show when={status().meter !== null}>
          <div class="ob-meter" role="progressbar" aria-label="Build progress" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round((status().meter ?? 0) * 100)}><span style={{ width: `${(status().meter ?? 0) * 100}%` }} /></div>
        </Show>
        <div class="ob-repos">
          <For each={projects().slice(0, 4)}>{name => <span class="ob-repo"><Icon name="site-github" size={12} />{name}</span>}</For>
          <Show when={projects().length > 4}><Note>and {projects().length - 4} more</Note></Show>
        </div>
      </div>
      <ErrorLine message={machine.error} />
      <ol class="ob-explain">
        <li><strong>Built with your repositories</strong><span>Your {carries()} {projects().length === 1 ? "is" : "are"} copied in, so every chat starts with the code already there.</span></li>
        <li><strong>The setup agent checks what they need</strong><span>It reads your code, works out the tools it uses, like Rust or Node, and tests a setup script that installs them.</span></li>
        <li><strong>You review and apply</strong><span>{editable() ? "It tells you what it will install and why. Nothing changes until you press Rebuild in the chat." : "Its proposal waits for an owner or admin to review and rebuild."}</span></li>
      </ol>
      <Show when={editable()} fallback={<Primary onClick={next}>Continue</Primary>}><Primary onClick={open}>Open the setup chat</Primary></Show>
    </Step>
  );
}

// First task ---------------------------------------------------------------------------------------------------------

/** "Give your agent its first job", over the app. It drafts a chat and never sends one. */
export function FirstTask() {
  const [task, setTask] = createSignal(0);
  const [picked, setPicked] = createSignal("");
  const repositories = () => cloud.repos.projects;
  const chosen = () => repositories().find(project => project.projectId === picked()) ?? repositories()[0] ?? null;
  const groups = [...new Set(STARTER_TASKS.map(row => row.group))];
  const start = () => {
    const project = chosen();
    const prompt = STARTER_TASKS[task()]!.prompt;
    next();
    draftCloudChat(prompt, { projectId: project?.projectId });
  };
  return (
    <Dialog wide title="Give your agent its first job" onClose={skipStep}>
      <p class="ob-dialog-sub">
        <Show when={chosen()} fallback="It opens as a new chat you can edit before sending.">
          {project => <>It works on <code class="ob-inline">{repositorySlug(project())}</code> in a cloud computer while you look around, then reports back.</>}
        </Show>
      </p>
      <Show when={repositories().length > 1}>
        <div class="ob-chips" role="radiogroup" aria-label="Repository">
          <For each={repositories().slice(0, 6)}>
            {project => <button type="button" class="ob-chip ob-round" role="radio" aria-checked={chosen()?.projectId === project.projectId ? "true" : "false"} onClick={() => setPicked(project.projectId)}>{repositorySlug(project)}</button>}
          </For>
        </div>
      </Show>
      <div role="radiogroup" aria-label="Task">
        <For each={groups}>
          {group => (
            <div class="ob-task-group">
              <span class="ob-task-heading">{group}</span>
              <div class="ob-tasks">
                <For each={STARTER_TASKS.filter(row => row.group === group)}>
                  {row => {
                    const index = STARTER_TASKS.indexOf(row);
                    return (
                      <button type="button" class="ob-task" role="radio" aria-checked={task() === index ? "true" : "false"} onClick={() => setTask(index)} onDblClick={() => { setTask(index); start(); }}>
                        <span class="ob-task-top"><Icon name={row.icon} size={16} /><span class="ob-row-meta">{row.tag}</span></span>
                        <span class="ob-task-title">{row.title}</span>
                        <span class="ob-row-sub">{row.detail}</span>
                      </button>
                    );
                  }}
                </For>
              </div>
            </div>
          )}
        </For>
      </div>
      <div class="ob-dialog-actions">
        <button type="button" class="ob-quiet" onClick={skipStep}>Skip</button>
        <button type="button" class="ob-primary ob-primary-sm" onClick={start}>Start task</button>
      </div>
    </Dialog>
  );
}
