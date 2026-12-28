// Connecting GitHub and AI subscriptions, as dialogs over onboarding or a settings page.
import { BrandMark } from "@/features/composer/assets";
import { writeClipboard } from "@/ui/clipboard";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { toast } from "@/ui/primitives";
import { createEffect, createSignal, For, Match, Show, Switch, untrack } from "solid-js";
import { authError } from "./agent-model";
import { Dialog, ErrorLine, Numbered, Primary, Waiting } from "./OnboardingParts";
import { agentState, cancelAgentLogin, clearAgentError, cloud, configureAgent, connectGithub, githubAction, startAgentLogin, submitAgentCode, type AgentId } from "./state";

/** The GitHub connection in progress, as numbered steps over the page. */
export function GithubDialog() {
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

export interface CloudAgentKind { id: AgentId; harness: string; name: string; plan: string; site: string; method: "token" | "device" | "google"; guide?: string }
export const AGENTS: CloudAgentKind[] = [
  { id: "claude", harness: "claude-code", name: "Claude Code", plan: "Runs on your Claude plan", site: "Claude", method: "token", guide: "https://docs.zuse.sh/how-to/connect-claude-code/" },
  { id: "codex", harness: "codex", name: "Codex", plan: "Runs on your ChatGPT plan", site: "OpenAI", method: "device", guide: "https://docs.zuse.sh/how-to/connect-codex/" },
  { id: "grok", harness: "grok", name: "Grok", plan: "Runs on your SuperGrok plan", site: "xAI", method: "device" },
  { id: "antigravity", harness: "antigravity", name: "Antigravity", plan: "Runs on your Google account", site: "Google", method: "google" },
];

/** Signs one agent in with its subscription, or with an API key. `connectionId` signs an existing account in again. */
export function AgentDialog(props: { agent: CloudAgentKind; connectionId?: string | null; startWithKey?: boolean; onClose: () => void }) {
  const [secret, setSecret] = createSignal("");
  const [apiKey, setApiKey] = createSignal(untrack(() => props.startWithKey === true));
  // An account is renewed the way it was added; a key and a sign-in are different accounts.
  const canSwitch = () => !props.connectionId;
  // This dialog's sign-in finished: the account is in the list behind it.
  createEffect(() => agentState.completed, (done, before) => { if (before !== undefined && done !== before) props.onClose(); });
  const toggle = () => {
    const key = !apiKey();
    setApiKey(key);
    setSecret("");
    clearAgentError();
    if (!key && props.agent.method === "device") void startAgentLogin(props.agent.id, props.connectionId);
  };
  const login = () => (agentState.login?.agent === props.agent.id ? agentState.login : null);
  const copy = async (text: string) => { if (await writeClipboard(text)) toast("Copied"); };
  const submit = async () => { if (await configureAgent(props.agent.id, apiKey() ? "api-key" : "setup-token", secret(), props.connectionId)) props.onClose(); };
  return (
    <Dialog icon={<BrandMark harness={props.agent.harness} size={18} />} title={`${props.connectionId ? "Reconnect" : "Connect"} ${props.agent.name}`} onClose={props.onClose}>
      <Show when={props.agent.method !== "google"} fallback={<GoogleSignIn agent={props.agent} connectionId={props.connectionId} />}>
      <Show
        when={props.agent.method === "device" && !apiKey()}
        fallback={
          <>
            <Show
              when={!apiKey()}
              fallback={<p class="ob-dialog-sub">{props.connectionId ? "The current credential keeps working until the new one is verified." : "Paste an API key. It's stored for your cloud tasks only."}</p>}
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
            <Show when={canSwitch()}><button type="button" class="ob-link ob-center" onClick={toggle}>{apiKey() ? (props.agent.method === "device" ? "Sign in with a code instead" : "Use a setup token instead") : "Use an API key instead"}</button></Show>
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
                fallback={<><p class="ob-error">{current().state === "expired" ? "That code expired." : authError(current().errorCode)}</p><Primary onClick={() => void startAgentLogin(props.agent.id, props.connectionId)}>Get a new code</Primary></>}
              >
                <div class="ob-wait" role="status"><GlyphSpinner box={13} cell={1.5} decorative /><span>Waiting for you to approve</span></div>
              </Show>
            </>
          )}
        </Show>
        <Show when={canSwitch()}><button type="button" class="ob-link ob-center" onClick={() => { void cancelAgentLogin(); setApiKey(true); }}>Use an API key instead</button></Show>
      </Show>
      </Show>
      <Show when={props.agent.guide}>{url => <a class="ob-link ob-center" href={url()} target="_blank" rel="noopener">See every step, with pictures</a>}</Show>
      <ErrorLine message={agentState.error} />
    </Dialog>
  );
}


/** Google shows a code on its own page, pasted back here. */
function GoogleSignIn(props: { agent: CloudAgentKind; connectionId?: string | null }) {
  const [code, setCode] = createSignal("");
  const login = () => (agentState.login?.agent === props.agent.id ? agentState.login : null);
  const submit = () => { if (code().trim()) { void submitAgentCode(code()); setCode(""); } };
  return (
    <>
      <p class="ob-dialog-sub">Sign in with your Google account.</p>
      <Show when={login()} fallback={<Waiting>Opening Google sign-in…</Waiting>}>
        {current => (
          <Show
            when={["queued", "authorizing"].includes(current().state)}
            fallback={<><p class="ob-error">{current().state === "expired" ? "That sign-in expired." : authError(current().errorCode)}</p><Primary onClick={() => void startAgentLogin(props.agent.id, props.connectionId)}>Start again</Primary></>}
          >
            <Show when={current().awaitingCode} fallback={<Waiting>{current().verificationUrl ? "Finishing sign-in…" : "Opening Google sign-in…"}</Waiting>}>
              <Numbered n={1} label="Sign in with Google">
                <button type="button" class="ob-chip" disabled={!current().verificationUrl?.startsWith("https://accounts.google.com/")} onClick={() => window.open(current().verificationUrl!, "_blank", "noopener")}>Open Google<Icon name="arrow-up-right" size={12} /></button>
              </Numbered>
              <Numbered n={2} label="Paste the code it shows">
                <input class="ob-input ob-mono" aria-label="Code from Google" autocomplete="off" value={code()} onInput={e => setCode(e.currentTarget.value)} onKeyDown={e => { if (e.key === "Enter") submit(); }} />
              </Numbered>
              <Primary disabled={!code().trim()} busy={agentState.busy === props.agent.id} onClick={submit}>Connect</Primary>
            </Show>
          </Show>
        )}
      </Show>
    </>
  );
}
