// The hosted app over the stand-in controller. `window.hosted` moves the account between states for captures.
import { setHostedBrowser } from "@/core/auth";
import { rpc } from "@/core/connection";
import { setState } from "@/core/store";
import { setView } from "@/core/view";
import { PromptLinkScreen } from "@/features/prompt-links/PromptLinkScreen";
import { App } from "@/shell/App";
import "@/shell/shell.css";
import "@/shell/theme";
import "@/ui/primitives.css";
import "@/ui/tokens.css";
import { render } from "@solidjs/web";
import { flush } from "solid-js";
import { fresh, newPerson, publishAccount, reply, requests, world, type Scenario } from "./hosted-controller";

// Replies are fresh objects, as they are off the wire: a store must never share the stand-in's own data.
const wire = (value: unknown) => (value === undefined ? undefined : JSON.parse(JSON.stringify(value)) as unknown);
const call = async (method: string, params: unknown) => wire(await reply(method, wire(params)));
Object.assign(rpc, { call, subscribe: () => ({ cancel: () => {} }) });
const opened: string[] = [];
window.open = ((url?: string) => {
  opened.push(url ?? "");
  return { closed: false, opener: null, close() {}, location: { set href(next: string) { opened.push(next); } } };
}) as unknown as typeof window.open;
setHostedBrowser(true);
setState(draft => { draft.connection = { kind: "connected" }; draft.workspaceSynced = true; draft.account = { user: null }; });

Object.assign(window, { hosted: {
  world, requests, opened,
  /** Replaces the account. The app sees it as the account status stream reporting a change. */
  account: (change: Partial<Scenario>) => { Object.assign(world, fresh(), change); setState(draft => { draft.account = { user: null }; }); flush(); localStorage.clear(); sessionStorage.clear(); newPerson(); publishAccount(); },
  change: (change: Partial<Scenario>) => { Object.assign(world, change); },
  publish: publishAccount,
  route: (route: Parameters<typeof setView>[0] extends (draft: infer V) => unknown ? V extends { route: infer R } ? R : never : never) => { setView(draft => { draft.route = route; draft.selectedChatId = null; }); flush(); },
} });
render(() => <><App /><PromptLinkScreen /></>, document.getElementById("root")!);
