// Settings: section navigation on the window surface and the section in a rounded pane (crates/ui/src/shell.rs
// render_settings_page). Sections owned by other areas are mounted from their exports.
import { navigate, view } from "@/core/view";
import { experimentScope, setZappersEnabled, zappersEnabled } from "@/core/experiments";
import { DevicesSettings } from "@/features/connection";
import { hostedBrowser } from "@/core/auth";
import { CloudArchives, Plugins } from "@/features/plugins-cloud";
import { ProjectArchive } from "@/features/projects";
import { Icon } from "@/ui/Icon";
import { type JSX } from "@solidjs/web";
import { createMemo, createSignal, For, lazy, Match, onSettled, Show, Switch } from "solid-js";
import { t } from "./i18n";
import { General } from "./pages/General";
import { Card, Group, Row, SectionTitle, Segmented, Switch as Toggle } from "./widgets";

const Providers = lazy(() => import("./pages/Providers").then((m) => ({ default: m.Providers })));
const Defaults = lazy(() => import("./pages/Defaults").then((m) => ({ default: m.Defaults })));
const Appearance = lazy(() => import("./pages/Appearance").then((m) => ({ default: m.Appearance })));
const Notifications = lazy(() => import("./pages/Notifications").then((m) => ({ default: m.Notifications })));
const WorkspaceSettings = lazy(() => import("@/features/team/WorkspaceSettings").then((m) => ({ default: m.WorkspaceSettings })));
const SlackSettings = lazy(() => import("@/features/team/Slack").then((m) => ({ default: m.SlackSettings })));
const BillingPage = lazy(() => import("@/features/plugins-cloud/cloud/BillingPage").then((m) => ({ default: m.BillingPage })));
const MachineSettings = lazy(() => import("@/features/plugins-cloud/cloud/MachineSettings").then((m) => ({ default: m.MachineSettings })));
const AgentAccounts = lazy(() => import("@/features/plugins-cloud/cloud/AgentAccounts").then((m) => ({ default: m.AgentAccounts })));
const Environments = lazy(() => import("@/features/plugins-cloud/cloud/Environments").then((m) => ({ default: m.Environments })));
const Shortcuts = lazy(() => import("./pages/Shortcuts").then((m) => ({ default: m.Shortcuts })));

export type SectionId = "general" | "providers" | "defaults" | "plugins" | "devices" | "cloud" | "appearance" | "notifications" | "shortcuts" | "experimental" | "archived"
  // Workspace and cloud pages of the hosted app, which has no computer of its own to set up.
  | "workspace" | "billing" | "slack" | "machine" | "subscriptions" | "environments";

interface Section {
  id: SectionId;
  icon: string;
  label: () => string;
  /** Starts a titled group in the hosted app's navigation. */
  group?: string;
}

const SECTIONS: Section[] = [
  { id: "general", icon: "settings", label: () => t("settings-settings_page_general", "General") },
  { id: "providers", icon: "terminal", label: () => t("settings-settings_page_providers", "Providers") },
  { id: "defaults", icon: "tuning", label: () => t("settings-settings_page_default_models", "Default models") },
  { id: "plugins", icon: "settings-plugins", label: () => t("plugins-plugins_title", "Plugins") },
  { id: "devices", icon: "monitor", label: () => t("settings-settings_page_remote_access", "Remote access") },
  { id: "cloud", icon: "cloud", label: () => t("native-cloud_workspaces", "Cloud workspaces") },
  { id: "appearance", icon: "pen", label: () => t("settings-settings_page_appearance", "Appearance") },
  { id: "notifications", icon: "bell", label: () => t("settings-settings_page_notifications", "Notifications") },
  { id: "shortcuts", icon: "keyboard", label: () => t("settings-settings_page_keyboard_shortcuts", "Keyboard shortcuts") },
  { id: "experimental", icon: "flag", label: () => t("settings-experimental", "Experimental") },
  { id: "archived", icon: "archive-minimalistic", label: () => t("projects-projects_sidebar_archived_chats", "Archived chats") },
];

const HOSTED: Section[] = [
  { id: "general", icon: "settings", label: () => t("settings-settings_page_general", "General") },
  { id: "appearance", icon: "pen", label: () => t("settings-settings_page_appearance", "Appearance") },
  { id: "notifications", icon: "bell", label: () => t("settings-settings_page_notifications", "Notifications") },
  { id: "shortcuts", icon: "keyboard", label: () => t("settings-settings_page_keyboard_shortcuts", "Keyboard shortcuts") },
  { id: "workspace", icon: "home", label: () => "Workspace", group: "Workspace" },
  { id: "billing", icon: "tag", label: () => "Billing" },
  { id: "plugins", icon: "settings-plugins", label: () => t("plugins-plugins_title", "Plugins") },
  { id: "slack", icon: "slack-mark", label: () => "Slack" },
  { id: "cloud", icon: "cloud", label: () => "Cloud chats", group: "Cloud" },
  { id: "machine", icon: "monitor", label: () => "Base computer" },
  { id: "subscriptions", icon: "bot", label: () => "AI subscriptions" },
  { id: "environments", icon: "key-minimalistic", label: () => "Environments" },
  { id: "defaults", icon: "tuning", label: () => t("settings-settings_page_default_models", "Default models") },
  { id: "devices", icon: "laptop", label: () => "Your computers", group: "More" },
  { id: "archived", icon: "archive-minimalistic", label: () => t("projects-projects_sidebar_archived_chats", "Archived chats") },
  { id: "experimental", icon: "flag", label: () => t("settings-experimental", "Experimental") },
];
const sections = () => (hostedBrowser() ? HOSTED : SECTIONS);

/** Route slugs, including desktop's former page names. */
const ALIASES: Record<string, SectionId> = {
  general: "general",
  conversations: "general",
  providers: "providers",
  harnesses: "providers",
  agents: "providers",
  accounts: "providers",
  defaults: "defaults",
  "default-models": "defaults",
  plugins: "plugins",
  devices: "devices",
  remote: "devices",
  cloud: "cloud",
  appearance: "appearance",
  notifications: "notifications",
  shortcuts: "shortcuts",
  experimental: "experimental",
  archived: "archived",
};
const HOSTED_ALIASES: Record<string, SectionId> = {
  workspace: "workspace", members: "workspace", team: "workspace", billing: "billing", usage: "billing", slack: "slack",
  machine: "machine", "base-computer": "machine", subscriptions: "subscriptions", providers: "subscriptions", harnesses: "subscriptions", agents: "subscriptions", accounts: "subscriptions",
  environments: "environments", secrets: "environments",
};

export const currentSection = (): SectionId => {
  const slug = view.route.kind === "settings" ? view.route.section : undefined;
  return (slug && ((hostedBrowser() && HOSTED_ALIASES[slug]) || ALIASES[slug])) || "general";
};

export const openSection = (id: SectionId) => navigate({ kind: "settings", section: id });

export function closeSettings() {
  navigate({ kind: "chat" });
}

/** Something layered above the page (a menu, select or dialog) owns Escape first. */
const layerOpen = () => !!document.querySelector('[role="dialog"]:not(.st-page), [role="listbox"], [role="menu"]');

export function Settings() {
  let page: HTMLDivElement | undefined;
  const section = createMemo(currentSection);
  onSettled(() => { void (page?.focus({ preventScroll: true })); });

  return (
    <div
      ref={page}
      class="st-page"
      role="group"
      aria-label={t("common-settings", "Settings")}
      tabindex={-1}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || event.defaultPrevented || layerOpen()) return;
        event.preventDefault();
        closeSettings();
      }}
    >
      <div class="st-top">
        <button type="button" class="st-back" onClick={closeSettings}>
          <Icon name="alt-arrow-left" size={14} />
          {t("settings-settings_page_back_to_app", "Back to app")}
        </button>
      </div>
      <div class="st-body">
        <Nav section={section()} />
        <div class="st-pane" role="tabpanel" id="settings-panel" aria-labelledby={`settings-tab-${section()}`}>
          <Switch>
            <Match when={section() === "general"}><Scroll><General /></Scroll></Match>
            <Match when={section() === "providers"}><Scroll><Providers /></Scroll></Match>
            <Match when={section() === "defaults"}><Scroll><Defaults /></Scroll></Match>
            <Match when={section() === "appearance"}><Scroll><Appearance /></Scroll></Match>
            <Match when={section() === "notifications"}><Scroll><Notifications /></Scroll></Match>
            <Match when={section() === "shortcuts"}><Scroll><Shortcuts /></Scroll></Match>
            <Match when={section() === "experimental"}><Scroll><Experimental /></Scroll></Match>
            <Match when={section() === "devices"}><Scroll><DevicesSettings /></Scroll></Match>
            <Match when={section() === "plugins" || section() === "cloud"}><Plugins /></Match>
            <Match when={section() === "workspace"}><Scroll><WorkspaceSettings /></Scroll></Match>
            <Match when={section() === "billing"}><Scroll><BillingPage /></Scroll></Match>
            <Match when={section() === "slack"}><Scroll><SlackSettings /></Scroll></Match>
            <Match when={section() === "machine"}><Scroll><MachineSettings /></Scroll></Match>
            <Match when={section() === "subscriptions"}><Scroll><AgentAccounts /></Scroll></Match>
            <Match when={section() === "environments"}><Scroll><Environments /></Scroll></Match>
            <Match when={section() === "archived"}><Archived /></Match>
          </Switch>
        </div>
      </div>
    </div>
  );
}

function Experimental() {
  return <>
    <SectionTitle title={t("settings-experimental", "Experimental")} description="Try features that are still in development. Your choices apply in this browser." />
    <div class="st-stack">
      <Group title="Agents">
        <Card>
          <Row title="Zappers" description="Coordinate work across multiple threads. Turning this off hides Zappers without deleting data or stopping running tasks.">
            <Toggle checked={zappersEnabled()} disabled={!experimentScope()} label="Zappers" onChange={setZappersEnabled} />
          </Row>
        </Card>
      </Group>
    </div>
  </>;
}

/** Saved chats on the connected computers, and Cloud archives from the account. */
function Archived() {
  const [tab, setTab] = createSignal<"local" | "cloud">(hostedBrowser() ? "cloud" : "local");
  return (
    <div class="st-archived">
      <Show when={!hostedBrowser()}><div class="st-archived-tabs">
        <Segmented
          label="Archive"
          size="sm"
          value={tab()}
          options={[
            { value: "local", label: "Saved chats" },
            { value: "cloud", label: "Cloud archives" },
          ]}
          onChange={setTab}
        />
      </div></Show>
      <Show when={tab() === "local"} fallback={<Scroll><CloudArchives /></Scroll>}>
        <ProjectArchive />
      </Show>
    </div>
  );
}

function Scroll(props: { children: JSX.Element }) {
  return (
    <div class="st-scroll">
      <div class="st-column">{props.children}</div>
    </div>
  );
}

function Nav(props: { section: SectionId }) {
  const buttons: HTMLButtonElement[] = [];
  const move = (event: KeyboardEvent, index: number) => {
    const last = sections().length - 1;
    const next =
      event.key === "ArrowDown" || event.key === "ArrowRight"
        ? (index + 1) % sections().length
        : event.key === "ArrowUp" || event.key === "ArrowLeft"
          ? (index + last) % sections().length
          : event.key === "Home"
            ? 0
            : event.key === "End"
              ? last
              : -1;
    if (next < 0) return;
    event.preventDefault();
    openSection(sections()[next]!.id);
    buttons[next]?.focus();
  };
  return (
    <nav class="st-nav" role="tablist" aria-orientation="vertical" aria-label={t("native-settings_sections", "Settings sections")}>
      <For each={sections()}>
        {(item, index) => (
          <><Show when={item.group}><div class="st-nav-group" role="presentation">{item.group}</div></Show><button
            ref={(el) => (buttons[index()] = el)}
            type="button"
            role="tab"
            id={`settings-tab-${item.id}`}
            class="st-tab"
            aria-selected={(props.section === item.id) ? "true" : "false"}
            aria-controls="settings-panel"
            aria-label={item.label()}
            title={item.label()}
            tabindex={props.section === item.id ? 0 : -1}
            onClick={() => openSection(item.id)}
            onKeyDown={(event) => move(event, index())}
          >
            <Icon name={item.icon} size={14} />
            <span class="st-tab-label">{item.label()}</span>
          </button></>
        )}
      </For>
    </nav>
  );
}
