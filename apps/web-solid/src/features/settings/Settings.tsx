// Settings: section navigation on the window surface and the section in a rounded pane (crates/ui/src/shell.rs
// render_settings_page). Sections owned by other areas are mounted from their exports.
import { navigate, view } from "@/core/view";
import { experimentScope, setInternsEnabled, internsEnabled, leadEnabled } from "@/core/experiments";
import { hostedInterns } from "@/features/interns/cloud";
import { leadOffered, switchLead } from "@/features/lead/state";
import { DevicesSettings } from "@/features/connection";
import { hostedBrowser } from "@/core/auth";
import { CloudArchives, Plugins } from "@/features/plugins-cloud";
import { ProjectArchive } from "@/features/projects";
import { Icon } from "@/ui/Icon";
import { type JSX } from "@solidjs/web";
import { errorText } from "@/core/util";
import { createEffect, createMemo, createSignal, For, lazy, Match, onCleanup, onSettled, Show, Switch } from "solid-js";
import { t } from "./i18n";
import { General } from "./pages/General";
import { GitPullRequests } from "./pages/GitPullRequests";
import { searchSettings, type SettingSearchGroup, type SettingSearchHit } from "./search";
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
const Voice = lazy(() => import("./pages/Voice").then((m) => ({ default: m.Voice })));
const Shortcuts = lazy(() => import("./pages/Shortcuts").then((m) => ({ default: m.Shortcuts })));

export type SectionId = "general" | "pull-requests" | "providers" | "defaults" | "plugins" | "devices" | "cloud" | "appearance" | "notifications" | "voice" | "shortcuts" | "experimental" | "archived"
  // Workspace and cloud pages of the hosted app, which has no computer of its own to set up.
  | "workspace" | "billing" | "slack" | "machine" | "subscriptions" | "environments";

interface Section {
  id: SectionId;
  icon: string;
  label: () => string;
  /** Starts a titled group in the navigation. */
  group?: string;
}

// Desktop's order and headings (crates/ui shell.rs SettingsSection::ALL), without the pages only a computer can offer.
const SECTIONS: Section[] = [
  { id: "general", icon: "settings", label: () => t("settings-settings_page_general", "General"), group: "App" },
  { id: "appearance", icon: "pen", label: () => t("settings-settings_page_appearance", "Appearance") },
  { id: "notifications", icon: "bell", label: () => t("settings-settings_page_notifications", "Notifications") },
  { id: "voice", icon: "microphone", label: () => t("native-voice", "Voice") },
  { id: "pull-requests", icon: "git-branch", label: () => "Pull requests" },
  { id: "shortcuts", icon: "keyboard", label: () => t("settings-settings_page_keyboard_shortcuts", "Keyboard shortcuts") },
  { id: "experimental", icon: "flag", label: () => t("settings-experimental", "Experimental") },
  { id: "archived", icon: "archive-minimalistic", label: () => t("projects-projects_sidebar_archived_chats", "Archived chats") },
  { id: "plugins", icon: "settings-plugins", label: () => t("plugins-plugins_title", "Plugins"), group: "Workspace" },
  { id: "cloud", icon: "cloud", label: () => t("native-cloud_workspaces", "Cloud workspaces") },
  { id: "providers", icon: "terminal", label: () => "Local agents", group: "This computer" },
  { id: "defaults", icon: "tuning", label: () => t("settings-settings_page_default_models", "Default models") },
  { id: "devices", icon: "monitor", label: () => t("settings-settings_page_remote_access", "Remote access") },
];

const HOSTED: Section[] = [
  { id: "general", icon: "settings", label: () => t("settings-settings_page_general", "General"), group: "App" },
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
  { id: "pull-requests", icon: "pull-request", label: () => "Pull requests" },
  { id: "devices", icon: "laptop", label: () => "Your computers", group: "More" },
  { id: "archived", icon: "archive-minimalistic", label: () => t("projects-projects_sidebar_archived_chats", "Archived chats") },
  { id: "experimental", icon: "flag", label: () => t("settings-experimental", "Experimental") },
];
const sections = () => (hostedBrowser() ? HOSTED : SECTIONS);

/** Route slugs, including desktop's former page names. */
const ALIASES: Record<string, SectionId> = {
  general: "general",
  conversations: "general",
  "pull-requests": "pull-requests",
  "git-pull-requests": "pull-requests",
  git: "pull-requests",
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
  voice: "voice",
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

function matchesAnyTerm(text: string, terms: string[]): boolean {
  const lower = text.trim().toLowerCase();
  if (!lower) return false;
  return terms.some((term) => term.length > 0 && (lower === term || lower.includes(term) || term.includes(lower)));
}

function applySearchHighlight(panel: HTMLElement | undefined, groupTerms: string[], rowTerms: string[]) {
  if (!panel) return;
  for (const el of panel.querySelectorAll("[data-search-match]")) {
    el.removeAttribute("data-search-match");
  }
  if (groupTerms.length === 0 && rowTerms.length === 0) return;

  let firstMatch: Element | null = null;
  for (const group of panel.querySelectorAll(".st-group")) {
    const heading = group.querySelector(".st-group-text h2");
    if (heading && matchesAnyTerm(heading.textContent ?? "", groupTerms)) {
      group.setAttribute("data-search-match", "true");
      if (!firstMatch) firstMatch = group;
    }
  }
  for (const row of panel.querySelectorAll(".st-row")) {
    const title = row.querySelector(".st-row-title");
    if (title && matchesAnyTerm(title.textContent ?? "", rowTerms)) {
      row.setAttribute("data-search-match", "true");
      const parentGroup = row.closest(".st-group");
      if (parentGroup) parentGroup.setAttribute("data-search-match", "true");
      if (!firstMatch) firstMatch = parentGroup ?? row;
    }
  }
  if (firstMatch instanceof HTMLElement) {
    firstMatch.scrollIntoView({ behavior: "smooth", block: "nearest" });
  }
}

export function Settings() {
  let page: HTMLDivElement | undefined;
  let panel: HTMLDivElement | undefined;
  let searchInput: HTMLInputElement | undefined;
  const section = createMemo(currentSection);
  const [query, setQuery] = createSignal("");
  const [activeIndex, setActiveIndex] = createSignal(0);

  const visibleSections = createMemo(() => new Map(sections().map((item) => [item.id, item.label()])));
  const trimmedQuery = createMemo(() => query().trim());
  const searchGroups = createMemo(() => searchSettings(trimmedQuery(), visibleSections()));
  const flatHits = createMemo(() => searchGroups().flatMap((group) => group.hits));
  const activeHit = createMemo<SettingSearchHit | undefined>(() => {
    const hits = flatHits();
    if (hits.length === 0) return undefined;
    return hits[Math.min(activeIndex(), hits.length - 1)];
  });

  const clearSearch = () => {
    setQuery("");
    setActiveIndex(0);
  };

  const selectHit = (hit: SettingSearchHit, index: number) => {
    setActiveIndex(index);
    openSection(hit.entry.section);
  };

  // When typing a query, keep the main pane on a section that actually matches
  // so the matching subheading is immediately visible and highlighted.
  createEffect(
    () => ({ q: trimmedQuery(), groups: searchGroups(), current: section() }),
    ({ q, groups, current }) => {
      if (!q || groups.length === 0) return;
      if (!groups.some((group) => group.section === current)) {
        openSection(groups[0]!.section);
      }
    },
  );

  // Highlight matching subheadings and rows inside the live settings page,
  // including after lazy-loaded section pages finish mounting.
  createEffect(
    () => ({
      q: trimmedQuery().toLowerCase(),
      current: section(),
      groups: searchGroups(),
      active: activeHit(),
    }),
    ({ q, current, groups, active }) => {
      if (!q) {
        applySearchHighlight(panel, [], []);
        return;
      }
      const sectionHits = groups.find((group) => group.section === current)?.hits ?? [];
      const groupTerms = new Set<string>([q]);
      const rowTerms = new Set<string>([q]);
      for (const token of q.split(/\s+/).filter((t) => t.length >= 2)) {
        groupTerms.add(token);
        rowTerms.add(token);
      }
      if (active && active.entry.section === current) {
        groupTerms.add(active.entry.group.toLowerCase());
        rowTerms.add(active.entry.title.toLowerCase());
      }
      for (const hit of sectionHits) {
        groupTerms.add(hit.entry.group.toLowerCase());
        rowTerms.add(hit.entry.title.toLowerCase());
      }
      const gList = [...groupTerms];
      const rList = [...rowTerms];
      const run = () => applySearchHighlight(panel, gList, rList);
      const frame = requestAnimationFrame(run);
      let observer: MutationObserver | undefined;
      if (panel) {
        observer = new MutationObserver(() => {
          observer?.disconnect();
          run();
        });
        observer.observe(panel, { childList: true, subtree: true });
      }
      onCleanup(() => {
        cancelAnimationFrame(frame);
        observer?.disconnect();
      });
    },
  );

  onSettled(() => { void (page?.focus({ preventScroll: true })); });

  return (
    <div
      ref={page}
      class="st-page"
      role="group"
      aria-label={t("common-settings", "Settings")}
      tabindex={-1}
      onKeyDown={(event) => {
        if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "f" && !event.altKey) {
          event.preventDefault();
          searchInput?.focus();
          searchInput?.select();
          return;
        }
        if (
          event.key === "/"
          && !event.metaKey
          && !event.ctrlKey
          && !event.altKey
          && !(event.target instanceof HTMLInputElement || event.target instanceof HTMLTextAreaElement || (event.target instanceof HTMLElement && event.target.isContentEditable))
        ) {
          event.preventDefault();
          searchInput?.focus();
          return;
        }
        // The fields of the page beside the results have keys of their own.
        if (trimmedQuery() && !panel?.contains(event.target as Node)) {
          const hits = flatHits();
          if (event.key === "ArrowDown" && hits.length > 0) {
            event.preventDefault();
            const next = (activeIndex() + 1) % hits.length;
            selectHit(hits[next]!, next);
            return;
          }
          if (event.key === "ArrowUp" && hits.length > 0) {
            event.preventDefault();
            const prev = (activeIndex() + hits.length - 1) % hits.length;
            selectHit(hits[prev]!, prev);
            return;
          }
          if (event.key === "Enter" && hits.length > 0) {
            const target = hits[Math.min(activeIndex(), hits.length - 1)];
            if (target) {
              event.preventDefault();
              openSection(target.entry.section);
              return;
            }
          }
        }
        if (event.key !== "Escape" || event.defaultPrevented || layerOpen()) return;
        event.preventDefault();
        if (trimmedQuery()) {
          clearSearch();
          return;
        }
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
        <div class="st-sidebar">
          <div class="st-nav-search">
            <div class="st-search">
              <Icon name="magnifer" size={13} class="st-search-icon" />
              <input
                ref={searchInput}
                type="text"
                class="st-search-input"
                placeholder={t("settings-search_placeholder", "Search settings…")}
                aria-label={t("settings-search_label", "Search settings")}
                value={query()}
                onInput={(event) => {
                  setQuery(event.currentTarget.value);
                  setActiveIndex(0);
                }}
              />
              <Show when={query().length > 0}>
                <button
                  type="button"
                  class="st-search-clear"
                  aria-label={t("common-clear", "Clear search")}
                  onClick={() => {
                    clearSearch();
                    searchInput?.focus();
                  }}
                >
                  <Icon name="close" size={12} />
                </button>
              </Show>
            </div>
          </div>
          <Nav
            section={section()}
            query={trimmedQuery()}
            searchGroups={searchGroups()}
            activeIndex={Math.min(activeIndex(), Math.max(0, flatHits().length - 1))}
            onSelectSection={(id) => openSection(id)}
            onSelectHit={selectHit}
          />
        </div>
        <div ref={panel} class="st-pane" role="tabpanel" id="settings-panel" aria-labelledby={`settings-tab-${section()}`}>
          <Switch>
            <Match when={section() === "general"}><Scroll><General /></Scroll></Match>
            <Match when={section() === "pull-requests"}><Scroll><GitPullRequests /></Scroll></Match>
            <Match when={section() === "providers"}><Scroll><Providers /></Scroll></Match>
            <Match when={section() === "defaults"}><Scroll><Defaults /></Scroll></Match>
            <Match when={section() === "appearance"}><Scroll><Appearance /></Scroll></Match>
            <Match when={section() === "notifications"}><Scroll><Notifications /></Scroll></Match>
            <Match when={section() === "voice"}><Scroll><Voice /></Scroll></Match>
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
  const [problem, setProblem] = createSignal("");
  const change = async (work: () => Promise<void>) => {
    setProblem("");
    try { await work(); } catch (error) { setProblem(`Lead couldn't be changed: ${errorText(error)}`); }
  };
  const setInterns = (on: boolean) => change(async () => {
    if (!on) await switchLead(false);
    setInternsEnabled(on);
  });
  return <>
    <SectionTitle title={t("settings-experimental", "Experimental")} description="Try features that are still in development. Your choices apply in this browser." />
    <div class="st-stack">
      <Group title="Agents">
        <Card>
          <Row title="Interns" description="Coordinate work across multiple threads. Turning this off hides Interns without deleting data or stopping running tasks.">
            <Toggle checked={internsEnabled()} disabled={!experimentScope()} label="Interns" onChange={on => void setInterns(on)} />
          </Row>
          <Show when={!hostedInterns() && leadOffered()}>
            <Row top title="Lead" description="One chat that answers your other chats when they stop. It runs on your own model and turns on Interns too. Turning this off stops it.">
              <Toggle checked={leadEnabled()} disabled={!experimentScope()} label="Lead" onChange={on => void change(() => switchLead(on))} />
            </Row>
          </Show>
        </Card>
        <Show when={problem()}><p class="st-desc" role="alert">{problem()}</p></Show>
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

function Nav(props: {
  section: SectionId;
  query: string;
  searchGroups: SettingSearchGroup[];
  activeIndex: number;
  onSelectSection: (id: SectionId) => void;
  onSelectHit: (hit: SettingSearchHit, index: number) => void;
}) {
  const buttons: HTMLButtonElement[] = [];
  const sectionMeta = createMemo(() => new Map(sections().map((item) => [item.id, item])));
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
    props.onSelectSection(sections()[next]!.id);
    buttons[next]?.focus();
  };
  const groupStart = (groupIndex: number) => {
    let offset = 0;
    for (let i = 0; i < groupIndex; i += 1) {
      offset += props.searchGroups[i]!.hits.length;
    }
    return offset;
  };
  return (
    <nav class="st-nav" role="tablist" aria-orientation="vertical" aria-label={t("native-settings_sections", "Settings sections")}>
      <Show
        when={!props.query}
        fallback={
          <Show
            when={props.searchGroups.length > 0}
            fallback={<div class="st-nav-empty">No matching settings</div>}
          >
            <For each={props.searchGroups}>
              {(group, groupIndex) => {
                const meta = () => sectionMeta().get(group.section);
                return (
                  <div class="st-nav-match-group">
                    <button
                      type="button"
                      role="tab"
                      id={`settings-tab-${group.section}`}
                      class="st-tab"
                      aria-selected={props.section === group.section ? "true" : "false"}
                      aria-controls="settings-panel"
                      onClick={() => props.onSelectHit(group.hits[0]!, groupStart(groupIndex()))}
                    >
                      <Show when={meta()}>{(m) => <Icon name={m().icon} size={14} />}</Show>
                      <span class="st-tab-label">{group.label}</span>
                    </button>
                    <div class="st-nav-subs">
                      <For each={group.hits}>
                        {(hit, hitIndex) => {
                          const flatIndex = () => groupStart(groupIndex()) + hitIndex();
                          return (
                            <button
                              type="button"
                              class="st-nav-sub"
                              data-active={props.activeIndex === flatIndex() ? "true" : undefined}
                              onClick={() => props.onSelectHit(hit, flatIndex())}
                            >
                              <span class="st-nav-sub-title">{hit.entry.title}</span>
                            </button>
                          );
                        }}
                      </For>
                    </div>
                  </div>
                );
              }}
            </For>
          </Show>
        }
      >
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
              onClick={() => props.onSelectSection(item.id)}
              onKeyDown={(event) => move(event, index())}
            >
              <Icon name={item.icon} size={14} />
              <span class="st-tab-label">{item.label()}</span>
            </button></>
          )}
        </For>
      </Show>
    </nav>
  );
}
