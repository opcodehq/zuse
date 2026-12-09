// Cloud workspaces page (crates/ui/src/settings/cloud_billing.rs): account gate, hosting, then Setup / Usage as on
// desktop. Chats is web-only: desktop starts cloud chats from its composer and lists them in the sidebar.
import { LivePreviews } from "@/features/workspace/LivePreviews";
import { Publications } from "@/features/workspace/Publications";
import { createEffect, createSignal, For, Match, Show, Switch } from "solid-js";
import { accountError, accountSession, login, owner, ownerKey, signedIn, signIn } from "../account";
import { PageTitle, Segmented } from "../ui";
import { Archives } from "./Archives";
import { Hosting, Usage } from "./Billing";
import { Chats } from "./Chats";
import { Computers } from "./Computers";
import { History } from "./History";
import { ImageStorage, Setup } from "./Setup";
import { cloud, loadBilling, loadWorkspaces } from "./state";

export type CloudTab = "setup" | "usage" | "chats" | "outputs";
const [tab, setTab] = createSignal<CloudTab>("setup");
export const selectCloudTab = (value: CloudTab) => setTab(value);
// The tab resets when the account changes, not each time the page mounts.
let shownFor = "";

export function CloudSettings() {
  const [previewWorkspace, setPreviewWorkspace] = createSignal("");
  createEffect(() => ownerKey(owner()), (key) => {
    if (!key) return;
    if (shownFor && shownFor !== key) setTab("setup");
    if (shownFor !== key) setPreviewWorkspace("");
    shownFor = key;
    if (!cloud.billing.loaded) void loadBilling();
  });
  const choose = (value: CloudTab) => {
    setTab(value);
    if (value === "usage") void loadBilling();
    if (value === "outputs") void loadWorkspaces();
  };
  return (
    <Show when={!cloud.history.workspaceId} fallback={<History />}>
      <div class="pc-page">
        <PageTitle title="Cloud workspaces (Beta)" subtitle="Connect GitHub and your coding agents, then keep work running when this app is closed." />
        <Show when={signedIn()} fallback={<AccountGate />}>
          <Hosting />
          <Show when={cloud.billing.subscribed !== true && tab() !== "outputs"}>
            <button type="button" class="pc-action" onClick={() => choose("outputs")}>Manage published outputs</button>
          </Show>
          <Show when={cloud.billing.subscribed === true || tab() === "outputs"}>
            <Segmented
              class="pc-cloud-tabs"
              label="Cloud workspace settings"
              value={tab()}
              onChange={choose}
              items={[
                { value: "setup", label: "Setup" },
                { value: "usage", label: "Usage" },
                { value: "chats", label: "Chats" },
                { value: "outputs", label: "Published outputs" },
              ]}
            />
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
              <Match when={tab() === "chats"}>
                <Chats />
              </Match>
              <Match when={tab() === "setup"}>
                <Setup />
                <Computers />
              </Match>
              <Match when={tab() === "usage"}>
                <ImageStorage />
                <Usage />
              </Match>
            </Switch>
          </Show>
          <Show when={!owner()?.organizationId}>
            <Archives />
          </Show>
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
