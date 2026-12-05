// Sidebar view options, persisted with the rest of view.preferences.
import { setView, view } from "@/core/view";
import type { Shelf, SidebarLayout } from "@/core/activity-model";

export interface SidebarOptions {
  sort: "updated" | "created";
  compact: boolean;
  showBranch: boolean;
  showHarness: boolean;
  showProjectIcon: boolean;
  showLocation: boolean;
  showProjectFilter: boolean;
  showWorking: boolean;
  activityPinnedOrder: string[];
  activityProjectFilter: string | null;
  byDevice: boolean;
  pinnedOpen: boolean;
  spaceFilter: string | null;
  /** Standard (projects, devices or a flat list) or the unified Activity list. Device-local. */
  layout: SidebarLayout;
  /** Activity shelves the user collapsed. */
  collapsedShelves: Shelf[];
}

// Desktop's defaults (crates/ui settings), minus the pull request line this client does not watch.
const defaults: SidebarOptions = {
  sort: "updated",
  compact: true,
  showBranch: true,
  showHarness: true,
  showProjectIcon: true,
  showLocation: true,
  showProjectFilter: true,
  showWorking: true,
  activityPinnedOrder: [],
  activityProjectFilter: null,
  byDevice: false,
  pinnedOpen: true,
  spaceFilter: null,
  layout: "standard",
  // Every lower shelf starts collapsed; its count still shows.
  collapsedShelves: ["working", "snoozed", "settled"],
};

const keyFor = (key: keyof SidebarOptions) => `sidebar.${key}`;

export function option<K extends keyof SidebarOptions>(key: K): SidebarOptions[K] {
  const value = key === "spaceFilter" && view.preferences[keyFor("showProjectFilter")] === false
    ? null : view.preferences[keyFor(key)];
  return (value === undefined ? defaults[key] : value) as SidebarOptions[K];
}

export function setOption<K extends keyof SidebarOptions>(key: K, value: SidebarOptions[K]) {
  setView(draft => {
    draft.preferences[keyFor(key)] = value;
    if (key === "showProjectFilter" && value === false)
      draft.preferences[keyFor("spaceFilter")] = null;
  });
}

export type Organization = "projects" | "threads" | "devices";

export const organization = (): Organization =>
  option("byDevice") ? "devices" : view.preferences.sidebarView === "threads" ? "threads" : "projects";

export function setOrganization(next: Organization) {
  if (next === "devices") setOption("byDevice", true);
  else {
    setOption("byDevice", false);
    setView(draft => { draft["preferences"]!["sidebarView"] = next; });
  }
}

export function isCollapsed(key: string) {
  return view.preferences.collapsedProjects.includes(key);
}

export function toggleCollapsed(key: string) {
  const list = view.preferences.collapsedProjects;
  setView(draft => { draft["preferences"]!["collapsedProjects"] = list.includes(key) ? list.filter((k) => k !== key) : [...list, key]; });
}

/** Which sidebar the user chose; anything unknown reads as Standard. */
export const sidebarLayout = (): SidebarLayout => (option("layout") === "activity" ? "activity" : "standard");
/** Switching layouts touches nothing else: organization, pins, sections and selection stay. */
export const setSidebarLayout = (layout: SidebarLayout) => setOption("layout", layout);

export const shelfCollapsed = (shelf: Shelf) => {
  const list = option("collapsedShelves");
  return Array.isArray(list) && list.includes(shelf);
};
export function toggleShelf(shelf: Shelf) {
  const list = Array.isArray(option("collapsedShelves")) ? option("collapsedShelves") : [];
  setOption("collapsedShelves", list.includes(shelf) ? list.filter((s) => s !== shelf) : [...list, shelf]);
}
