import { frameId } from "@/features/connection/multi/model";
// Local view state: what is open, not what exists. Persisted preferences live here too.
import { createEffect, createRoot, createSignal, createStore } from "solid-js";
import { hiddenInternChat, internForChat } from "./interns";
import { experimentScope, internsEnabled } from "./experiments";

export type Route =
  | { kind: "chat" }
  | { kind: "cloudTask"; workspaceId: string }
  | { kind: "interns"; internId: string }
  | { kind: "newIntern"; internId?: string }
  | { kind: "newProject" }
  | { kind: "settings"; section?: string; device?: string; focus?: string }
  | { kind: "plugins" }
  | { kind: "usage" }
  | { kind: "pullRequests" }
  | { kind: "archive"; projectKey?: string };

export type RightPanel = "files" | "changes" | "terminal" | "browser" | "git" | "history" | "pullRequest" | "agents" | null;

export interface Preferences {
  theme: "system" | "dark" | "light";
  sidebarView: "projects" | "threads";
  sidebarWidth: number;
  sidebarOpen: boolean;
  collapsedProjects: string[];
  rightPanelWidth: number;
  /** Set once the user drags the panel seam, so opening the panel restores that width instead of re-splitting. */
  rightPanelSized?: boolean;
  language: string;
  /** New-chat defaults (Settings → Default models). Null model follows the composer's own choice. */
  defaultPermissionMode: "approval-required" | "auto" | "full-access";
  defaultModel: { provider: string; model: string; label: string; connection?: string } | null;
  [key: string]: unknown;
}

const PREFERENCES = "zuse.web.preferences.v1";
const defaults: Preferences = {
  theme: "system",
  sidebarView: "projects",
  sidebarWidth: 232,
  sidebarOpen: true,
  collapsedProjects: [],
  rightPanelWidth: 420,
  language: "system",
  defaultPermissionMode: "approval-required",
  defaultModel: null,
};

function load(): Preferences {
  try {
    const raw = localStorage.getItem(PREFERENCES);
    return raw ? { ...defaults, ...(JSON.parse(raw) as Partial<Preferences>) } : defaults;
  } catch {
    return defaults;
  }
}

export interface ViewState {
  route: Route;
  selectedChatId: string | null;
  /** The project a new chat will start in, when none is selected. */
  draftProjectPath: string | null;
  rightPanel: RightPanel;
  preferences: Preferences;
  /** The sidebar drawer in the narrow layout; never persisted, so a phone always opens on the chat. */
  drawerOpen: boolean;
}

// What this tab had open survives a reload, as desktop reopens the last chat. Per tab, so two tabs can differ.
const TAB = "zuse.web.tab.v1" + (frameId() ? `:computer:${frameId()}` : "");
type TabState = Pick<ViewState, "selectedChatId" | "draftProjectPath" | "rightPanel"> & { cloudTask?: string };
function loadTab(): TabState {
  const empty: TabState = { selectedChatId: null, draftProjectPath: null, rightPanel: null };
  try {
    const raw = sessionStorage.getItem(TAB);
    if (!raw) return empty;
    const value = JSON.parse(raw) as Partial<TabState>;
    return {
      selectedChatId: typeof value.selectedChatId === "string" ? value.selectedChatId : null,
      draftProjectPath: typeof value.draftProjectPath === "string" ? value.draftProjectPath : null,
      rightPanel: typeof value.rightPanel === "string" ? value.rightPanel : null,
      cloudTask: typeof value.cloudTask === "string" ? value.cloudTask : undefined,
    };
  } catch {
    return empty;
  }
}
const { cloudTask, ...tab } = loadTab();
/** The chat restored from the last session of this tab, until the first chat list confirms it still exists. */
export const restoredChatId = tab.selectedChatId;

export const [view, setView] = createStore<ViewState>({
  route: cloudTask && !location.hash.startsWith("#cloud=") ? { kind: "cloudTask", workspaceId: cloudTask } : { kind: "chat" },
  ...tab,
  preferences: load(),
  drawerOpen: false,
});

/** Phones and narrow windows (the old client switched at the same width): the sidebar becomes a drawer. */
const NARROW = "(max-width: 800px)";
export const narrowLayout = createRoot(() => {
  if (typeof matchMedia !== "function") return () => false;
  const query = matchMedia(NARROW);
  const [narrow, setNarrow] = createSignal(query.matches);
  query.addEventListener("change", (event) => setNarrow(event.matches));
  return narrow;
});

/** Whether the sidebar shows: the persisted preference on wide screens, the drawer on narrow ones. */
export const sidebarVisible = () => (narrowLayout() ? view.drawerOpen : view.preferences.sidebarOpen);
export function setSidebarVisible(open: boolean) {
  if (narrowLayout()) setView(draft => { draft["drawerOpen"] = open; });
  else setView(draft => { draft["preferences"]!["sidebarOpen"] = open; });
}

createRoot(() => {
  createEffect(() => {
    if (!experimentScope() || internsEnabled()) return false;
    return hiddenInternChat(view.selectedChatId) || view.route.kind === "interns" || view.route.kind === "newIntern";
  }, blocked => {
    if (blocked) setView(draft => {
      draft.selectedChatId = null;
      draft.rightPanel = null;
      if (draft.route.kind === "interns" || draft.route.kind === "newIntern") draft.route = { kind: "chat" };
    });
  });
  createEffect(() => view.route.kind === "chat" ? internForChat(view.selectedChatId)?.id : undefined, id => {
    if (id) setView(draft => { draft.route = { kind: "interns", internId: id }; });
  });
  // Picking a chat, a project or another screen from the drawer closes it.
  createEffect(() => [view.selectedChatId, view.draftProjectPath, view.route] as const, () => setView(draft => { draft["drawerOpen"] = false; }), { defer: true });
  createEffect(narrowLayout, () => setView(draft => { draft["drawerOpen"] = false; }), { defer: true });
  createEffect(() => JSON.stringify(view.preferences), (text) => {
    try {
      localStorage.setItem(PREFERENCES, text);
    } catch {
      // Storage can be unavailable in private windows; preferences then last for the tab.
    }
  });
  createEffect(() => JSON.stringify({ selectedChatId: view.selectedChatId, draftProjectPath: view.draftProjectPath, rightPanel: view.rightPanel, ...(view.route.kind === "cloudTask" ? { cloudTask: view.route.workspaceId } : {}) }), (text) => {
    try {
      sessionStorage.setItem(TAB, text);
    } catch {
      // As above.
    }
  });
});

/** A chat the user just created: the sidebar keeps its row centered until the user scrolls it or leaves the chat. */
export const [revealChatId, setRevealChatId] = createSignal<string | null>(null);

let previousRoute: Route | null = null;

export function openChat(chatId: string | null) {
  if (hiddenInternChat(chatId)) return;
  const owner = internForChat(chatId);
  const next: Route = owner ? { kind: "interns", internId: owner.id } : { kind: "chat" };
  if (view.route.kind !== next.kind) previousRoute = { ...view.route };
  setView(draft => { draft.selectedChatId = chatId; draft.route = next; });
}
export function navigate(route: Route) {
  if ((route.kind === "interns" || route.kind === "newIntern") && !internsEnabled()) return;
  if (route.kind === "chat") {
    const owner = internForChat(view.selectedChatId);
    if (owner) route = { kind: "interns", internId: owner.id };
  }
  if (view.route.kind !== route.kind) previousRoute = { ...view.route };
  setView(draft => { draft["route"] = route; });
}
export function goBack() {
  const target = previousRoute && previousRoute.kind !== view.route.kind ? previousRoute : { kind: "chat" as const };
  previousRoute = null;
  navigate(target);
}
