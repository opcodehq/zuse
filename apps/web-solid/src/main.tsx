import { MultiComputerShell } from "@/features/connection/multi/MultiComputerShell";
import { installComputerBridge } from "@/features/connection/multi/bridge";
import { hostedBrowser, takeHostedCallback, takePluginReturn } from "@/core/auth";
import { beforeReading, rpc, start } from "@/core/connection";
import { M } from "@/core/methods";
import { setState, state } from "@/core/store";
import "@/core/chat";
import { navigate, view } from "@/core/view";
import { signedIn } from "@/features/plugins-cloud/account";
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
// Someone signed in already may be back with a new session: finished first, so nothing is read with the old one.
if (callback) beforeReading(async () => {
  if (!hostedBrowser()) return;
  await rpc.call(M.CLOUD_ACCOUNT_SIGN_IN, callback).catch(error => {
    const message = error instanceof Error ? error.message : "Sign-in failed. Try again.";
    createRoot(dispose => {
      // Shown beside the account the server reports, which stays signed in.
      createEffect(() => state.connection.kind === "connected" && state.accountEpoch === state.epoch, known => {
        if (!known) return;
        queueMicrotask(dispose);
        setState(draft => { draft.account = { ...draft.account, error: message }; });
      });
    });
  });
});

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

// Read-only handle for the e2e harness; the page can already read its own state.
(window as unknown as { __zuse: unknown }).__zuse = { state, view };

installComputerBridge();
render(() => <MultiComputerShell><App /></MultiComputerShell>, document.getElementById("root")!);
startAnalytics();
void start();
