import { cloudChatLink } from "./cloud-chat-link";
import { frameId } from "@/features/connection/multi/model";
// Local view state: what is open, not what exists. Persisted preferences live here too.
import { createEffect, createRoot, createSignal, createStore, untrack } from "solid-js";
import { state } from "./store";
import { hiddenInternChat, internForChat } from "./interns";
import { experimentScope, internsEnabled, leadEnabled } from "./experiments";

export type Route =
  | { kind: "chat" }
  | { kind: "cloudTask"; workspaceId: string }
  | { kind: "interns"; internId: string }
  /** The lead before it is started; afterwards it is its own chat. */
  | { kind: "lead" }
  | { kind: "newProject" }
  | { kind: "settings"; section?: string; device?: string; focus?: string }
  | { kind: "plugins" }
  | { kind: "usage" }
  | { kind: "pullRequests" }
  | { kind: "archive"; projectKey?: string };

export type RightPanel = "files" | "changes" | "terminal" | "browser" | "git" | "history" | "pullRequest" | "agents"
  /** Open with nothing in it yet: the panel lists what it can show. */
  | "launcher" | null;

export interface Preferences {
  theme: "system" | "dark" | "light";
  sidebarView: "projects" | "threads";
  sidebarWidth: number;
  sidebarOpen: boolean;
  collapsedProjects: string[];
  rightPanelWidth: number;
  /** Set once the user drags the panel seam, so opening the panel restores that width instead of re-splitting. */
  rightPanelSized?: boolean;
  /** The Intern panel beside its conversation. */
  internPanelWidth: number;
  language: string;
  /** New-chat defaults (Settings → Default models). Null model follows the composer's own choice. */
  defaultPermissionMode: "approval-required" | "auto" | "full-access";
  defaultModel: { provider: string; model: string; label: string; connection?: string } | null;
  [key: string]: unknown;
}

const PREFERENCES = "zuse.web.preferences.v1";
const defaults: Preferences = {
  theme: "system",
  sidebarView: "threads",
  sidebarWidth: 232,
  sidebarOpen: true,
  collapsedProjects: [],
  rightPanelWidth: 516,
  internPanelWidth: 408,
  language: "system",
  defaultPermissionMode: "approval-required",
  defaultModel: null,
};

function load(): Preferences {
  try {
    const raw = localStorage.getItem(PREFERENCES);
    if (!raw) return { ...defaults, desktopSidebar: true };
    const saved = JSON.parse(raw) as Partial<Preferences>;
    // Projects used to be the default and was saved without being chosen. Move to desktop's Threads once;
    // a view picked after that stays.
    if (!saved["desktopSidebar"]) return { ...defaults, ...saved, sidebarView: "threads", desktopSidebar: true };
    return { ...defaults, ...saved };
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
function takeCloudChatLink(): { workspaceId: string | null } | null {
  const link = typeof location === "undefined" ? null : cloudChatLink(location.href);
  if (!link) return null;
  history.replaceState(null, "", link.address);
  return link;
}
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
const { cloudTask: lastCloudTask, ...tab } = loadTab();
const linkedChat = takeCloudChatLink();
// A link that names no chat opens none, rather than whatever this tab had open.
const cloudTask = linkedChat ? linkedChat.workspaceId ?? undefined : lastCloudTask;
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

/** A page of an experiment that is off. */
const hiddenRoute = (route: Route) => (route.kind === "interns" && !internsEnabled()) || (route.kind === "lead" && !leadEnabled());

createRoot(() => {
  createEffect(() => {
    if (!experimentScope()) return false;
    return hiddenInternChat(view.selectedChatId) || hiddenRoute(view.route);
  }, blocked => {
    if (blocked) setView(draft => {
      draft.selectedChatId = null;
      draft.rightPanel = null;
      if (draft.route.kind === "interns" || draft.route.kind === "lead") draft.route = { kind: "chat" };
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

/** Shows an Intern's thread beside the conversation and names the chat that stays in front; null when it has its own page. */
type InternThreadOpener = (internId: string, chatId: string) => string | null;
let openInternThread: InternThreadOpener = () => null;
export const setInternThreadOpener = (open: InternThreadOpener) => { openInternThread = open; };
export function openChat(chatId: string | null) {
  if (hiddenInternChat(chatId)) return;
  const owner = internForChat(chatId);
  if (owner && chatId) chatId = openInternThread(owner.id, chatId) ?? chatId;
  const next: Route = owner ? { kind: "interns", internId: owner.id } : { kind: "chat" };
  if (view.route.kind !== next.kind) previousRoute = { ...view.route };
  setView(draft => { draft.selectedChatId = chatId; draft.route = next; });
}
export function navigate(route: Route) {
  if (hiddenRoute(route)) return;
  if (route.kind === "chat") {
    const owner = internForChat(view.selectedChatId);
    if (owner) route = { kind: "interns", internId: owner.id };
  }
  if (view.route.kind !== route.kind) previousRoute = { ...view.route };
  setView(draft => { draft["route"] = route; });
}
/** Where Back and Forward go, like desktop's title bar arrows. Chats deleted since are skipped. */
interface Place { route: Route; chatId: string | null }
const samePlace = (a: Place | undefined, b: Place) => !!a && JSON.stringify(a) === JSON.stringify(b);
const [trail, setTrail] = createSignal<{ places: Place[]; at: number }>({ places: [], at: -1 });
const reachable = (place: Place) => place.route.kind !== "chat" || !place.chatId || !!state.chats[place.chatId];
function step(direction: -1 | 1) {
  const { places, at } = trail();
  const here = places[at];
  for (let i = at + direction; i >= 0 && i < places.length; i += direction)
    if (reachable(places[i]!) && !samePlace(here, places[i]!)) return i;
  return null;
}
export const canStep = (direction: -1 | 1) => step(direction) !== null;
export function stepHistory(direction: -1 | 1) {
  const next = step(direction);
  if (next === null) return;
  const { places } = trail();
  const place = places[next]!;
  // Move the position first: the effect below then sees the place it already has and records nothing.
  setTrail({ places, at: next });
  setView(draft => { draft.selectedChatId = place.chatId; draft.route = { ...place.route }; });
}
createRoot(() => {
  createEffect(() => JSON.stringify({ route: view.route, chatId: view.selectedChatId } satisfies Place), (text) => {
    const { places, at } = untrack(trail);
    const place = JSON.parse(text) as Place;
    if (samePlace(places[at], place)) return;
    const kept = [...places.slice(0, at + 1), place].slice(-50);
    setTrail({ places: kept, at: kept.length - 1 });
  });
});

export function goBack() {
  const target = previousRoute && previousRoute.kind !== view.route.kind ? previousRoute : { kind: "chat" as const };
  previousRoute = null;
  navigate(target);
}
