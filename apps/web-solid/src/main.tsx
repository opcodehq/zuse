import { MultiComputerShell } from "@/features/connection/multi/MultiComputerShell";
import { installComputerBridge } from "@/features/connection/multi/bridge";
import { servePageLink } from "@/features/connection/page-link";
import { hostedBrowser, takeHostedCallback, takePluginReturn } from "@/core/auth";
import { onConnected, rpc, start } from "@/core/connection";
import { M } from "@/core/methods";
import { setState, state } from "@/core/store";
import "@/core/chat";
import { navigate, view } from "@/core/view";
import { PromptLinkScreen } from "@/features/prompt-links/PromptLinkScreen";
import { accountLoaded, signedIn, signIn } from "@/features/plugins-cloud/account";
import { returnToSharedChat, sharedChatWaits } from "@/features/shared-chat/return";
import { finishReturn, plugins } from "@/features/plugins-cloud/plugins/state";
import { startAnalytics } from "@/core/analytics";
import { App } from "@/shell/App";
import "@/shell/shell.css";
import "@/shell/theme";
import "@/shell/viewport";
import "@/ui/primitives.css";
import "@/ui/tokens.css";
import { render } from "@solidjs/web";
import { createEffect, createRoot } from "solid-js";

const callback = takeHostedCallback();
if (callback) {
  const stop = onConnected(() => {
    stop();
    if (!hostedBrowser()) return;
    void rpc.call(M.CLOUD_ACCOUNT_SIGN_IN, callback).catch(error => {
      setState(draft => { draft.account = { error: error instanceof Error ? error.message : "Sign-in failed. Try again." }; });
    });
  });
}

const pluginReturn = takePluginReturn();
if (pluginReturn) createRoot(dispose => {
  // The session answers first: only the account that started the sign-in can finish it.
  createEffect(() => hostedBrowser() && signedIn() && plugins.snapshot !== null, ready => {
    if (!ready) return;
    queueMicrotask(dispose);
    navigate({ kind: "plugins" });
    void finishReturn(pluginReturn);
  });
});

// Someone came from a shared chat to sign in, and goes back to it.
if (sharedChatWaits()) createRoot(dispose => {
  let asked = !!callback;
  // The app opens on the account this browser remembers, which may be signed out by now. Only the server's answer counts.
  createEffect(() => ({ answered: hostedBrowser() && accountLoaded() && state.connection.kind === "connected" && state.accountEpoch === state.epoch, signedIn: signedIn() }), now => {
    if (!now.answered) return;
    if (now.signedIn) {
      queueMicrotask(dispose);
      returnToSharedChat();
    } else if (!asked) {
      asked = true;
      void signIn();
    }
  });
});

// Read-only handle for the e2e harness; the page can already read its own state.
(window as unknown as { __zuse: unknown }).__zuse = { state, view };

installComputerBridge();
servePageLink();
render(() => <><MultiComputerShell><App /></MultiComputerShell><PromptLinkScreen /></>, document.getElementById("root")!);
startAnalytics();
void start();
