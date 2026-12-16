// Pure state, copy, persistence and layout rules for the guided tour (crates/ui/src/tour.rs).

export type TourAnchor = "setup-chat" | "chats" | "new-chat" | "agent" | "workspace" | "settings";

export const TOUR_ANCHORS: readonly TourAnchor[] = [
  "setup-chat",
  "chats",
  "new-chat",
  "agent",
  "workspace",
  "settings",
];

export interface TourStep {
  readonly anchor: TourAnchor;
  readonly title: string;
  readonly body: string;
}

export interface TourState {
  readonly steps: readonly TourStep[];
  readonly index: number;
}

export interface TourProgress {
  readonly index: number;
  readonly count: number;
  readonly hasBack: boolean;
  readonly isLast: boolean;
}

export interface Rect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface Viewport {
  readonly width: number;
  readonly height: number;
}

export interface CardSize {
  readonly width: number;
  readonly height: number;
}

export interface CardPlacement {
  readonly x: number;
  readonly y: number;
  readonly width: number;
}

export interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export type AnchorPresence = ReadonlySet<TourAnchor> | ((anchor: TourAnchor) => boolean);

// Desktop metrics from crates/ui/src/tour.rs.
export const CARD_WIDTH = 320;
export const CARD_HEIGHT_ESTIMATE = 176;
export const HOLE_PAD = 6;
export const CARD_GAP = 14;
export const VIEWPORT_MARGIN = 12;

export const TOUR_STORAGE_PREFIX = "zuse.web.tour.v1:";
const COMPLETED_VALUE = "done";

const SETUP_CHAT_STEP: TourStep = {
  anchor: "setup-chat",
  title: "Your setup chat",
  body: "The setup agent reads your repositories and tells you what it wants to install, like Rust or Node. Send the message to start; nothing changes until you press Rebuild.",
};

function baseSteps(hosted: boolean): readonly TourStep[] {
  return [
    {
      anchor: "chats",
      title: "Chats and projects",
      body: hosted
        ? "Every chat lives here, grouped by project."
        : "Every chat lives here, grouped by project, whether it runs on this computer or in the cloud.",
    },
    {
      anchor: "new-chat",
      title: "Start a new chat",
      body: "Give an agent a task in any project. You can run several side by side.",
    },
    {
      anchor: "agent",
      title: "Pick the agent",
      body: hosted
        ? "Choose the agent and model for each chat."
        : "Choose the agent and model for each chat, and where it runs: here or on a cloud computer.",
    },
    {
      anchor: "workspace",
      title: "Your workspace",
      body: "Switch workspaces and see usage here. Teammates share a workspace's repositories, agents and plan.",
    },
    {
      anchor: "settings",
      title: "Settings",
      body: "Your base computer, plan, agents and plugins live in Settings. Replay this tour from Settings → General.",
    },
  ];
}

/** The canonical tour steps: the setup chat first when onboarding opened one. */
export function steps(setupChat: boolean, hosted = true): readonly TourStep[] {
  const rest = baseSteps(hosted);
  return setupChat ? [SETUP_CHAT_STEP, ...rest] : rest;
}

function present(presence: AnchorPresence, anchor: TourAnchor): boolean {
  return typeof presence === "function" ? presence(anchor) : presence.has(anchor);
}

function findNextVisible(list: readonly TourStep[], from: number, presence: AnchorPresence): number {
  for (let i = Math.max(0, from); i < list.length; i++) {
    if (present(presence, list[i]!.anchor)) return i;
  }
  return -1;
}

function findPrevVisible(list: readonly TourStep[], from: number, presence: AnchorPresence): number {
  for (let i = Math.min(from, list.length - 1); i >= 0; i--) {
    if (present(presence, list[i]!.anchor)) return i;
  }
  return -1;
}

/** Starts a tour on the first step whose target is on screen, or null when none are. */
export function createTour(
  setupChat: boolean,
  presence: AnchorPresence,
  options: { hosted?: boolean; startIndex?: number } = {},
): TourState | null {
  const list = steps(setupChat, options.hosted ?? true);
  if (list.length === 0) return null;
  const start = options.startIndex !== undefined
    ? Math.min(Math.max(0, Math.trunc(options.startIndex)), list.length - 1)
    : 0;
  let index = findNextVisible(list, start, presence);
  if (index === -1 && start > 0) index = findPrevVisible(list, start - 1, presence);
  if (index === -1) return null;
  return { steps: list, index };
}

export function currentStep(tour: TourState): TourStep {
  return tour.steps[Math.min(tour.index, tour.steps.length - 1)]!;
}

/** Advances to the next step whose target is on screen; returns null once the last visible step is done. */
export function nextStep(tour: TourState, presence: AnchorPresence): TourState | null {
  const index = findNextVisible(tour.steps, tour.index + 1, presence);
  return index === -1 ? null : { steps: tour.steps, index };
}

/** Moves back to the previous step whose target is on screen, staying put at the first visible step. */
export function prevStep(tour: TourState, presence: AnchorPresence): TourState {
  const index = findPrevVisible(tour.steps, tour.index - 1, presence);
  return index === -1 ? tour : { steps: tour.steps, index };
}

/** Keeps the tour on a visible step when layout changes hide the current target. */
export function syncVisibleStep(tour: TourState, presence: AnchorPresence): TourState | null {
  if (present(presence, currentStep(tour).anchor)) return tour;
  const forward = findNextVisible(tour.steps, tour.index + 1, presence);
  if (forward !== -1) return { steps: tour.steps, index: forward };
  const backward = findPrevVisible(tour.steps, tour.index - 1, presence);
  if (backward !== -1) return { steps: tour.steps, index: backward };
  return null;
}

/** Step counter and button visibility over only the steps currently on screen. */
export function tourProgress(tour: TourState, presence: AnchorPresence): TourProgress {
  const visible: number[] = [];
  for (let i = 0; i < tour.steps.length; i++) {
    if (present(presence, tour.steps[i]!.anchor)) visible.push(i);
  }
  const pos = visible.indexOf(tour.index);
  if (pos === -1) {
    const count = Math.max(1, visible.length);
    return { index: 0, count, hasBack: false, isLast: count <= 1 };
  }
  return {
    index: pos,
    count: visible.length,
    hasBack: pos > 0,
    isLast: pos + 1 >= visible.length,
  };
}

/** Whether onboarding finishing should start the tour: once per account. */
export function startsAfterOnboarding(completed: boolean): boolean {
  return !completed;
}

/** Account-scoped storage key for remembering that the tour was finished or skipped. */
export function storageKey(accountId: string | null | undefined): string | null {
  const id = accountId?.trim();
  return id ? `${TOUR_STORAGE_PREFIX}${id}` : null;
}

export function readTourCompleted(accountId: string | null | undefined, storage: StorageLike | null | undefined): boolean {
  const key = storageKey(accountId);
  if (!key || !storage) return false;
  try {
    return storage.getItem(key) === COMPLETED_VALUE;
  } catch {
    return false;
  }
}

export function writeTourCompleted(accountId: string | null | undefined, storage: StorageLike | null | undefined): boolean {
  const key = storageKey(accountId);
  if (!key || !storage) return false;
  try {
    storage.setItem(key, COMPLETED_VALUE);
    return true;
  } catch {
    return false;
  }
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

/** Whether a measured element rect has non-zero visible area inside the viewport. */
export function isRectOnScreen(rect: Rect | null | undefined, viewport: Viewport): boolean {
  if (!rect) return false;
  if (!Number.isFinite(rect.x) || !Number.isFinite(rect.y) || !Number.isFinite(rect.width) || !Number.isFinite(rect.height)) {
    return false;
  }
  if (rect.width < 1 || rect.height < 1 || viewport.width < 1 || viewport.height < 1) return false;
  const left = Math.max(0, rect.x);
  const top = Math.max(0, rect.y);
  const right = Math.min(viewport.width, rect.x + rect.width);
  const bottom = Math.min(viewport.height, rect.y + rect.height);
  return right - left >= 1 && bottom - top >= 1;
}

/** Expands a target rect by HOLE_PAD and clamps it to the viewport. */
export function computeHole(rect: Rect, viewport: Viewport): Rect {
  const x = Math.max(0, rect.x - HOLE_PAD);
  const y = Math.max(0, rect.y - HOLE_PAD);
  const right = Math.min(viewport.width, rect.x + rect.width + HOLE_PAD);
  const bottom = Math.min(viewport.height, rect.y + rect.height + HOLE_PAD);
  return {
    x,
    y,
    width: Math.max(0, right - x),
    height: Math.max(0, bottom - y),
  };
}

/** Places the step card beside the target when there is room, else below or above, staying inside narrow viewports. */
export function placeCard(hole: Rect | null, viewport: Viewport, cardSize: Partial<CardSize> = {}): CardPlacement {
  const vw = Math.max(0, viewport.width);
  const vh = Math.max(0, viewport.height);
  const maxWidth = Math.max(0, vw - VIEWPORT_MARGIN * 2);
  const width = Math.min(cardSize.width ?? CARD_WIDTH, maxWidth);
  const height = cardSize.height ?? CARD_HEIGHT_ESTIMATE;
  const maxX = Math.max(VIEWPORT_MARGIN, vw - width - VIEWPORT_MARGIN);
  const maxY = Math.max(VIEWPORT_MARGIN, vh - height - VIEWPORT_MARGIN);

  if (!hole) {
    return {
      x: Math.round(clamp((vw - width) / 2, VIEWPORT_MARGIN, maxX)),
      y: Math.round(clamp((vh - height) / 2, VIEWPORT_MARGIN, maxY)),
      width: Math.round(width),
    };
  }

  let x: number;
  if (hole.x + hole.width + CARD_GAP + width <= vw - VIEWPORT_MARGIN) {
    x = hole.x + hole.width + CARD_GAP;
  } else if (hole.x - CARD_GAP - width >= VIEWPORT_MARGIN) {
    x = hole.x - CARD_GAP - width;
  } else {
    x = clamp(hole.x + hole.width / 2 - width / 2, VIEWPORT_MARGIN, maxX);
  }

  const beside = x >= hole.x + hole.width || x + width <= hole.x;
  let y: number;
  if (beside) {
    y = clamp(hole.y, VIEWPORT_MARGIN, maxY);
  } else if (hole.y + hole.height + CARD_GAP + height <= vh - VIEWPORT_MARGIN) {
    y = hole.y + hole.height + CARD_GAP;
  } else if (hole.y - CARD_GAP - height >= VIEWPORT_MARGIN) {
    y = hole.y - CARD_GAP - height;
  } else {
    // Neither side fits cleanly without overlapping a tall target: pick the roomier vertical side and clamp.
    const spaceBelow = vh - (hole.y + hole.height);
    const spaceAbove = hole.y;
    const preferred = spaceBelow >= spaceAbove ? hole.y + hole.height + CARD_GAP : hole.y - CARD_GAP - height;
    y = clamp(preferred, VIEWPORT_MARGIN, maxY);
  }

  return {
    x: Math.round(x),
    y: Math.round(y),
    width: Math.round(width),
  };
}
