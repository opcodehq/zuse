import { FilterMenu } from "./ProjectFilter";
import { Tooltip } from "@/ui/primitives";
import { SidebarNav, SidebarTitle } from "./SidebarChrome";
// The left column (crates/ui shell.rs render_chat_sidebar): the title strip, global actions, the list
// heading, the project filter, search, the session list and the footer.
import { InternSidebar } from "@/features/interns/Sidebar";
import { internsEnabled } from "@/core/experiments";
import { state } from "@/core/store";
import { Icon } from "@/ui/Icon";
import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import { SetupChecklist } from "@/features/checklist/Checklist";
import { newChat, newProject } from "./actions";
import { Dialogs } from "./Dialogs";
import { Footer } from "./Footer";
import { List } from "./List";
import { EntriesMenu, viewEntries } from "./menus";
import { projectList, projectOffline, projectRemotes, representative, spaceName } from "./model";
import { query, searchOpen, setQuery, setSearchOpen } from "./overlay";
import { option, organization, setOption, sidebarLayout } from "./prefs";
import { ProjectAvatar } from "./Row";
import "./sidebar.css";
import { now } from "./util";

function HeadButton(props: { label: string; icon: string; active?: boolean; onClick: () => void }) {
  return (
    <Tooltip content={props.label}>
      <button
        type="button"
        class="sb-hbtn"
        aria-label={props.label}
        aria-pressed={(props.active === undefined ? undefined : props.active) == null ? undefined : (props.active === undefined ? undefined : props.active) ? "true" : "false"}
        data-active={props.active ? "true" : undefined}
        onClick={() => props.onClick()}
      >
        <Icon name={props.icon} size={14} />
      </button>
    </Tooltip>
  );
}

function Heading() {
  const org = () => organization();
  const activity = () => sidebarLayout() === "activity";
  const label = () => (activity() ? "Activity" : org() === "projects" ? "Projects" : org() === "threads" ? "Threads" : "Devices");
  const toggleSearch = () => {
    const next = !searchOpen();
    setSearchOpen(next);
    if (!next) setQuery("");
  };
  return (
    <div class="sb-heading" data-tour="chats">
      <span class="sb-heading-label" id="sb-heading-label">{label()}</span>
      <HeadButton label="Search threads" icon="magnifer" active={searchOpen()} onClick={toggleSearch} />
      <Show when={(activity() || org() === "threads") && option("showProjectFilter")}>
        <FilterMenu
          placement="bottom-end"
          trigger={(p) => (
            <button type="button" {...p} class="sb-hbtn" aria-label="Filter by project" title="Filter by project" data-active={option("spaceFilter") ? "true" : undefined}>
              <Icon name="folder" size={14} />
            </button>
          )}
        />
      </Show>
      <EntriesMenu
        label="View options"
        entries={viewEntries}
        trigger={(p) => (
          <button type="button" {...p} class="sb-hbtn" title="View options">
            <Icon name="more-horizontal" size={14} />
          </button>
        )}
      />
      <Show when={!activity() && org() === "projects"}>
        <HeadButton label="New project" icon="folder-with-files" onClick={newProject} />
      </Show>
      <HeadButton label="New chat" icon="plus" onClick={() => newChat()} />
    </div>
  );
}

function FilterChip() {
  const label = () => projectList().find(project => project.spaceId === option("spaceFilter"))?.name ?? "All projects";
  const space = () => {
    const id = option("spaceFilter");
    return id ? state.spaces[id] : undefined;
  };
  const offline = () => {
    const s = space();
    return !!s && projectOffline(s, now());
  };
  return (
    <Show when={option("showProjectFilter") && option("spaceFilter")}>
      <div class="sb-chiprow">
        <div class="sb-chip">
          <FilterMenu
            placement="bottom-start"
            trigger={(p) => (
              <button type="button" {...p} class="sb-chip-open" aria-label={`Project filter: ${space() ? spaceName(representative(space()!)) : label()}`}>
                <Show when={space()} fallback={<Icon name="folder" size={14} />}>
                  {(s) => <ProjectAvatar name={spaceName(representative(s()))} remotes={projectRemotes(s())} />}
                </Show>
                <span style={{ "min-width": 0, overflow: "hidden", "white-space": "nowrap", "text-overflow": "ellipsis" }}>
                  {space() ? spaceName(representative(space()!)) : label()}
                </span>
                <Show when={offline()}>
                  <span style={{ color: "color-mix(in srgb, var(--warning) 80%, transparent)", display: "inline-flex" }} title="No host is reachable">
                    <Icon name="wifi-off" size={12} />
                  </span>
                </Show>
              </button>
            )}
          />
          <button type="button" class="sb-chip-x" aria-label="Clear project filter" title="Clear filter" onClick={() => setOption("spaceFilter", null)}>
            <Icon name="close" size={12} />
          </button>
        </div>
      </div>
    </Show>
  );
}

function Search() {
  return (
    <Show when={searchOpen()}>
      <div class="sb-search" role="search">
        <Icon name="magnifer" size={14} style={{ color: "var(--text-faint)" }} />
        <input
          ref={(el) => queueMicrotask(() => el.focus())}
          type="search"
          placeholder="Search title, project, branch"
          aria-label="Search threads"
          value={query()}
          onInput={(e) => setQuery(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              setQuery("");
              setSearchOpen(false);
            } else if (e.key === "ArrowDown") {
              e.preventDefault();
              document.querySelector<HTMLElement>(".sb-scroll .sb-focus")?.focus();
            }
          }}
        />
        <button
          type="button"
          class="sb-chip-x"
          aria-label="Close search"
          onClick={() => {
            setQuery("");
            setSearchOpen(false);
          }}
        >
          <Icon name="close" size={12} />
        </button>
      </div>
    </Show>
  );
}

export function Sidebar() {
  const [slab, setSlab] = createSignal<HTMLDivElement>();
  const [head, setHead] = createSignal<HTMLDivElement>();
  const [atTop, setAtTop] = createSignal(true);
  // The list is the tail of the slab: it needs the height of everything above it and the slab height.
  const [margin, setMargin] = createSignal(0);
  const [height, setHeight] = createSignal(0);
  const measure = () => {
    setMargin(head()?.offsetHeight ?? 0);
    setHeight(slab()?.clientHeight ?? 0);
  };
  if (typeof ResizeObserver !== "undefined") {
    const observer = new ResizeObserver(measure);
    createEffect(() => [slab(), head()] as const, ([s, h]) => {
      observer.disconnect();
      if (s) observer.observe(s);
      if (h) observer.observe(h);
      measure();
    });
    onCleanup(() => observer.disconnect());
  }
  return (
    <div class="sb">
      <SidebarTitle />
      <div ref={setSlab} class="sb-scroll sb-slab" data-top={atTop() ? "true" : undefined} onScroll={() => setAtTop((slab()?.scrollTop ?? 0) <= 0)}>
        <div ref={setHead} class="sb-slab-head">
          <SidebarNav />
          <Show when={internsEnabled()}><InternSidebar /></Show>
          <Heading />
          <FilterChip />
          <Search />
        </div>
        <List scroller={slab} margin={margin()} height={height()} />
      </div>
      <SetupChecklist />
      <Footer />
      <Dialogs />
    </div>
  );
}
