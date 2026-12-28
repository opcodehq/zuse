// The cloud page (crates/ui/src/settings/cloud_billing.rs). Chats is web-only: desktop starts cloud chats from its
// composer and lists them in the sidebar. The hosted app has separate pages for billing, the base computer and
// environments, so there this page keeps repositories, chats and published outputs.
import { hostedBrowser } from "@/core/auth";
import { managedOff } from "@/core/managed-policy";
import { ManagedLock } from "@/features/settings/ManagedLock";
import { LivePreviews, Publications } from "@/features/workspace/CloudOutputs";
import { createEffect, createSignal, For, Match, Show, Switch } from "solid-js";
import { accountError, accountSession, login, owner, ownerKey, signedIn, signIn } from "../account";
import { PageTitle, Segmented } from "../ui";
import { Archives } from "./Archives";
import { Hosting, Usage } from "./Billing";
import { Chats } from "./Chats";
import { Computers } from "./Computers";
import { History } from "./History";
import { ImageStorage, Setup } from "./Setup";
import { CloudSetupOverview } from "./SetupOverview";
import { EnvironmentSections } from "./Environments";
import { BaseComputer } from "./MachineSettings";
import { cloudTab, selectCloudTab, type CloudTab } from "./pages";
import { cloud, loadBilling, loadWorkspaces } from "./state";

export { selectCloudTab, type CloudTab } from "./pages";
// The tab resets when the account changes, not each time the page mounts.
let shownFor = "";

export function CloudSettings() {
  const [previewWorkspace, setPreviewWorkspace] = createSignal("");
  createEffect(() => ownerKey(owner()), (key) => {
    if (!key) return;
    if (shownFor && shownFor !== key) selectCloudTab("setup");
    if (shownFor !== key) setPreviewWorkspace("");
    shownFor = key;
    if (!cloud.billing.loaded) void loadBilling();
  });
  const choose = (value: CloudTab) => {
    selectCloudTab(value);
    if (value === "usage") void loadBilling();
    if (value === "outputs") void loadWorkspaces();
  };
  // A tab that moved to its own page in the hosted app falls back to the first one.
  const tabs = (): { value: CloudTab; label: string }[] => hostedBrowser()
    ? [{ value: "setup", label: "Repositories" }, { value: "chats", label: "Chats" }, { value: "outputs", label: "Published outputs" }]
    : [{ value: "setup", label: "Setup" }, { value: "machine", label: "Base computer" }, { value: "environments", label: "Environments" }, { value: "usage", label: "Usage" }, { value: "chats", label: "Chats" }, { value: "outputs", label: "Published outputs" }];
  const tab = () => (tabs().some(item => item.value === cloudTab()) ? cloudTab() : "setup");
  // Repositories can be set up before paying in the hosted app, as onboarding does.
  const shown = () => hostedBrowser() || cloud.billing.subscribed === true || tab() === "outputs";
  return (
    <Show when={!cloud.history.workspaceId} fallback={<History />}>
      <div class="pc-page">
        <PageTitle title={hostedBrowser() ? "Cloud chats" : "Cloud workspaces (Beta)"} subtitle={hostedBrowser() ? "Set up a repository and its cloud chats start with its tools and dependencies installed." : "Connect GitHub and your coding agents, then keep work running when this app is closed."} />
        <ManagedLock when={managedOff("cloudComputers")} />
        <Show when={signedIn()} fallback={<AccountGate />}>
          <CloudSetupOverview />
          <Show when={!hostedBrowser()}>
            <Hosting />
            <Show when={cloud.billing.subscribed !== true && tab() !== "outputs"}>
              <button type="button" class="pc-action" onClick={() => choose("outputs")}>Manage published outputs</button>
            </Show>
          </Show>
          <Show when={shown()}>
            <Segmented class="cs-cloud-tabs" label={hostedBrowser() ? "Cloud chats" : "Cloud workspace settings"} value={tab()} onChange={choose} items={tabs()} />
            <Switch>
              <Match when={tab() === "outputs"}>
                <label class="pc-field"><span>Live previews on a cloud computer</span>
                  <select class="field pc-select" aria-label="Cloud computer for live previews" value={previewWorkspace()} onChange={event => setPreviewWorkspace(event.currentTarget.value)}>
                    <option value="">Choose a cloud computer</option>
                    <For each={cloud.workspaces.rows}>{row => <option value={row.workspaceId}>{row.title || row.workspaceId}</option>}</For>
                  </select>
                </label>
                <Show when={previewWorkspace()}>{id => <LivePreviews workspaceId={id()} />}</Show>
                <Publications />
              </Match>
              <Match when={tab() === "chats"}><Chats /></Match>
              <Match when={tab() === "setup"}>
                <Setup />
                <Computers />
              </Match>
              <Match when={tab() === "machine"}><BaseComputer /></Match>
              <Match when={tab() === "environments"}><EnvironmentSections /></Match>
              <Match when={tab() === "usage"}>
                <ImageStorage />
                <Usage />
              </Match>
            </Switch>
          </Show>
          <Show when={!hostedBrowser() || tab() === "chats"}><Archives /></Show>
        </Show>
      </div>
    </Show>
  );
}

function AccountGate() {
  const label = () => (accountSession.busy ? "Signing in…" : login() ? "Continue sign-in" : "Sign in");
  return (
    <div class="pc-gate">
      <div class="pc-gate-copy">
        <strong>Sign in to set up cloud workspaces</strong>
        <span>Choose a plan, connect repositories, and authorize your coding agents from one account.</span>
        <small>Local chats stay on this computer and remain available without an account.</small>
        <Show when={accountError()}>
          {(error) => (
            <span class="pc-error-text" role="alert">
              {error()}
            </span>
          )}
        </Show>
        <Show when={login()?.userCode}>{(code) => <span>Confirm the code {code()} in your browser.</span>}</Show>
      </div>
      <button type="button" class="pc-action" data-primary="true" disabled={accountSession.busy} onClick={() => void signIn()}>
        <span class="pc-action-label">{label()}</span>
      </button>
    </div>
  );
}
