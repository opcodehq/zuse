// Account entry. Repository, plan and environment setup happen inside the signed-in workspace.
import { hostedBrowser } from "@/core/auth";
import { state } from "@/core/store";
import { accountLoaded, accountError, accountSession, login, signedIn, signIn } from "@/features/plugins-cloud/account";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import type { JSX } from "@solidjs/web";
import { Show } from "solid-js";
import "./onboarding.css";

export function WebOnboarding(props: { children: JSX.Element }) {
  const visible = () => hostedBrowser() && !location.hash.startsWith("#cloud=") && !signedIn();
  const loading = () => !accountLoaded() || state.connection.kind !== "connected";
  const busy = () => accountSession.busy || loading();
  return <Show when={visible()} fallback={props.children}>
    <main class="web-onboarding">
      <section class="web-signin" aria-labelledby="web-signin-title">
        <Icon name="zuse-logo" size={20} class="web-signin-mark" />
        <h1 id="web-signin-title">Sign in to Zuse</h1>
        <p>Use your Zuse account to open your workspace.</p>
        <Show when={login()?.userCode}>{code => <div class="web-signin-code" role="status"><span>Confirm this code on the sign-in page</span><strong>{code()}</strong></div>}</Show>
        <button type="button" class="web-signin-primary" disabled={busy()} onClick={() => void signIn()}>
          <Show when={busy()}><GlyphSpinner box={12} cell={1.5} tone="current" decorative /></Show>
          {accountSession.busy ? "Signing in…" : loading() ? "Loading…" : login() ? "Continue sign-in" : "Sign in"}
        </button>
        <Show when={accountError()}>{message => <p class="web-signin-error" role="alert">{message()}</p>}</Show>
      </section>
    </main>
  </Show>;
}
