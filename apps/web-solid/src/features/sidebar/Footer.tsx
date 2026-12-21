// The footer (crates/viewport sidebar_controls.rs plus crates/ui's settings trigger): General-account
// plan, provider usage limits, the running-agent count, Git and Settings.
import { hostedBrowser } from "@/core/auth";
import { formatKeys } from "@/core/keys";
import { navigate, view } from "@/core/view";
import { WorkspaceSwitcher } from "@/features/switcher/WorkspaceSwitcher";
import { Icon } from "@/ui/Icon";
import { Tooltip } from "@/ui/primitives";
import { For, Match, Show, Switch } from "solid-js";
import { account, accountAction, accountDisabled, type AgentAccount, available, loadUsage, percentLeft, planLabel, providerAccounts, PROVIDERS, resetLabel, signedIn } from "./account";
import { toggleRightPanel, toggleSettings } from "./actions";
import { EntriesMenu, type Entry } from "./menus";
import { workingThreads } from "./model";
import { now } from "./util";

function AccountButton() {
  const label = () => planLabel();
  const upgrade = () => label() === "Free";
  const tip = () => account.accountError ?? account.planError ?? (upgrade() ? "Free plan · Upgrade to Cloud" : label());
  return (
    <Tooltip content={tip()}>
      <button
        type="button"
        class="sb-fbtn"
        data-kind={upgrade() ? "upgrade" : "account"}
        disabled={accountDisabled()}
        aria-label={label()}
        aria-description={tip() !== label() ? tip() : undefined}
        onClick={accountAction}
      >
        <Show when={!signedIn() && label() === "Sign in"}>
          <Icon name="global" size={14} />
        </Show>
        <Show when={label() === "Cloud"}>
          <Icon name="cloud" size={14} />
        </Show>
        <span>{label()}</span>
      </button>
    </Tooltip>
  );
}

function ProviderDetail(props: { name: string; icon: string; account: AgentAccount | undefined }) {
  return (
    <>
      <div class="sb-detail-head">
        <Icon name={props.icon} size={16} />
        <div>
          <div class="sb-detail-name">{props.name}</div>
          <div class="sb-detail-plan">{props.account?.planLabel || "Usage limits"}</div>
        </div>
      </div>
      <Show when={props.account?.usageError}>{(error) => <div class="sb-usage-note" style={{ padding: "0 0 8px" }}>{error()}</div>}</Show>
      <Switch>
        <Match when={props.account?.usageWindows.length}>
          <For each={props.account!.usageWindows}>
            {(window) => {
              const left = () => percentLeft(window);
              return (
                <div class="sb-window">
                  <div class="sb-window-top">
                    <span>{window.label}</span>
                    <span>{left()}% left</span>
                  </div>
                  <div class="sb-meter" data-warning={window.usedFraction >= 0.8 ? "true" : undefined} role="meter" aria-valuemin={0} aria-valuemax={100} aria-valuenow={left()} aria-label={`${window.label}: ${left()}% left`}>
                    <div style={{ width: `${left()}%` }} />
                  </div>
                  <span class="sb-window-reset">{resetLabel(window.resetsAt, now())}</span>
                </div>
              );
            }}
          </For>
        </Match>
        <Match when={!props.account?.usageError}>
          <div class="sb-detail-empty">
            {account.pending.usage
              ? "Loading usage…"
              : "Usage limits are unavailable for this account."}
          </div>
        </Match>
      </Switch>
    </>
  );
}

function accountShortLabel(acct: AgentAccount): string {
  const name = acct.displayName?.trim();
  if (name) return name;
  const prefix = acct.email?.split("@")[0]?.trim();
  if (prefix) return prefix;
  return acct.email || acct.id;
}

function usageEntries(): Entry[] {
  const entries: Entry[] = [{ kind: "heading", label: "Usage limits" }];
  for (const provider of PROVIDERS) {
    const accounts = providerAccounts(provider.harness);
    const multi = accounts.length > 1;
    const shortLabels = accounts.map(accountShortLabel);
    const uniqueShort = shortLabels.every((tag, idx) => !!tag && shortLabels.indexOf(tag) === idx);
    for (let i = 0; i < accounts.length; i++) {
      const acct = accounts[i]!;
      const label = multi
        ? `${provider.name} · ${uniqueShort ? shortLabels[i] : (acct.email || shortLabels[i])}`
        : provider.name;
      entries.push({
        kind: "custom",
        label,
        icon: provider.icon,
        get meta() {
          const first = acct.usageWindows[0];
          return first ? `${percentLeft(first)}% left` : undefined;
        },
        content: () => <ProviderDetail name={label} icon={provider.icon} account={acct} />,
      });
    }
  }
  entries.push(
    { kind: "separator" },
    { kind: "item", label: "Refresh usage", icon: "refresh", keepOpen: true, get disabled() { return account.pending.usage; }, onSelect: () => loadUsage(true) },
    { kind: "item", label: "Full usage", icon: "dashboard-speed", onSelect: () => navigate({ kind: "usage" }) },
  );
  return entries;
}

export function Footer(props: { onSettings?: () => void; settingsOpen?: boolean; onGit?: () => void; gitEnabled?: boolean; gitOpen?: boolean; working?: number }) {
  const working = () => props.working ?? workingThreads(now());
  const settingsOpen = () => props.settingsOpen ?? view.route.kind === "settings";
  const gitEnabled = () => props.gitEnabled ?? !!view.selectedChatId;
  const workingAvailable = () => props.working !== undefined || available();
  const gitOpen = () => props.gitOpen ?? ((view.route.kind === "chat" || view.route.kind === "interns") && view.rightPanel === "git");
  return (
    <div class="sb-foot">
      <Show
        when={hostedBrowser()}
        fallback={<Show when={!(signedIn() && account.subscribed === null && !account.planError)}><AccountButton /></Show>}
      >
        <div class="sb-workspace" data-tour="workspace"><WorkspaceSwitcher /></div>
      </Show>
      <div class="sb-foot-spacer" />
      {/* Usage, running agents and Git describe this computer's chats. The hosted app has none; cloud chats have their own. */}
      <Show when={!hostedBrowser()}>
        <Show when={account.usageError}>
          {(error) => (
            <span class="sb-usage-meta" role="status" title={error()} style={{ "margin-left": 0 }}>
              <Icon name="danger-triangle" size={12} />
            </span>
          )}
        </Show>
        <EntriesMenu
          label="Usage limits"
          placement="top-end"
          class="sb-usage"
          entries={usageEntries}
          onOpenChange={(open) => open && loadUsage(false)}
          trigger={(p) => (
            <button type="button" {...p} class="sb-fbtn" title="Usage limits" disabled={!available()} onPointerEnter={() => loadUsage(false)}>
              <Icon name="analytics" size={16} />
            </button>
          )}
        />
        <span class="sb-agents" role="status" aria-label={`${workingAvailable() ? working() : "Unknown"} agents working`} title="Agents working">
          <Icon name="bot" size={14} />
          {workingAvailable() ? working() : "—"}
        </span>
        <Tooltip content={gitEnabled() ? (gitOpen() ? "Close Git" : "Git") : "Open a chat to see its Git status"}>
          <button
            type="button"
            class="sb-fbtn"
            aria-label="Git"
            aria-pressed={(gitOpen()) ? "true" : "false"}
            disabled={!gitEnabled()}
            onClick={() => props.onGit ? props.onGit() : toggleRightPanel("git")}
          >
            <Icon name="git-branch" size={14} />
          </button>
        </Tooltip>
      </Show>
      <Tooltip content={`${settingsOpen() ? "Close settings" : "Settings"} · ${formatKeys("mod+,")}`}>
        <button type="button" class="sb-fbtn" data-tour="settings" aria-label={settingsOpen() ? "Close settings" : "Settings"} aria-pressed={(settingsOpen()) ? "true" : "false"} onClick={() => props.onSettings ? props.onSettings() : toggleSettings()}>
          <Icon name="settings" size={14} />
        </button>
      </Tooltip>
    </div>
  );
}
