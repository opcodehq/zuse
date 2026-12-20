// Dragging rows between Pinned, custom sections and the regular list (crates/ui shell/spaces.rs
// finish_sidebar_session_transfer). Only pin and section membership change; regular rows keep
// their activity order. In the Activity layout a drop says what the user wants: Pinned pins (and
// wakes a quiet thread), Active unpins and wakes, Settled settles. Working is automatic and Snoozed
// needs a time, so neither takes drops (the row menu snoozes).
import { createSignal } from "solid-js";
import type { Zone } from "./model";
import { dragging, draggingGroup, setDragging, setDraggingGroup } from "./overlay";
import { changePins, changeSection, changeThreadGroup, pinnedIds, placePin, sections, threadGroupFor } from "./pins";
import { pinDropReopens, type Shelf } from "@/core/activity-model";
import { changeAttention, policyFor } from "./attention";
import { stateOf } from "@/core/attention-model";
import { chatAttentionState, reopenChat, setChatAttention } from "./attention";
import { pinThreadGroup, settleThreadGroup, wakeThreadGroup } from "./thread-group-actions";

const MIME = "application/x-zuse-chat";
const GROUP_MIME = "application/x-zuse-thread-group";

export type DropTarget =
  | { kind: "row"; chatId: string; zone: Zone }
  | { kind: "pinned" }
  | { kind: "section"; id: string }
  | { kind: "regular" }
  | { kind: "shelf"; shelf: Shelf }
  | { kind: "threadGroup"; shelf: Shelf; groupId: string };

/** Shelves a row can be dropped on. */
export const shelfTakesDrops = (shelf: Shelf) => shelf === "pinned" || shelf === "active" || shelf === "settled";

/** "zone" marks every item of the unsectioned list at once, because a drop there has no place in an order. */
type Position = "before" | "after" | "into" | "zone";
const [indicator, setIndicator] = createSignal<{ key: string; position: Position } | null>(null);

/** The unsectioned list keeps its activity order, so a drop on any of its items is a drop on the list. */
const inRegular = (target: DropTarget) => target.kind === "regular" || (target.kind === "row" && target.zone.kind === "regular");

const keyOf = (target: DropTarget) =>
  inRegular(target) ? "regular"
    : target.kind === "row" ? `row:${target.chatId}`
      : target.kind === "section" ? `section:${target.id}`
        : target.kind === "threadGroup" ? `threadGroup:${target.shelf}:${target.groupId}`
          : target.kind === "shelf" ? `shelf:${target.shelf}`
            : target.kind;

export function startDrag(event: DragEvent, chatId: string) {
  if (!event.dataTransfer) return;
  event.dataTransfer.setData(MIME, chatId);
  event.dataTransfer.setData("text/plain", chatId);
  event.dataTransfer.effectAllowed = "move";
  // Chromium cancels a drag whose dragstart changes the DOM, so drop zones appear a frame later.
  pending = requestAnimationFrame(() => {
    pending = 0;
    setDragging(chatId);
  });
}

export function startGroupDrag(event: DragEvent, shelf: Shelf, groupId: string) {
  if (!event.dataTransfer) return;
  event.dataTransfer.setData(GROUP_MIME, `${shelf}:${groupId}`);
  event.dataTransfer.setData("text/plain", groupId);
  event.dataTransfer.effectAllowed = "move";
  pending = requestAnimationFrame(() => {
    pending = 0;
    setDraggingGroup({ shelf, groupId });
  });
}

let pending = 0;

/**
 * Where the last drop landed, for the list to keep that spot still. `lineY` is the screen position of the
 * edge the indicator showed, or null when the drop has no place in an order. `key` is the list item under the pointer.
 */
export type DropPoint = { chatId: string; lineY: number | null; edge: "top" | "bottom" | null; key: string | null };
let dropPoint: DropPoint | null = null;
export function takeDropPoint() {
  const point = dropPoint;
  dropPoint = null;
  return point;
}

function pointOf(chatId: string, event: DragEvent, where: Position): DropPoint {
  const element = event.currentTarget as HTMLElement;
  const item = element.closest<HTMLElement>(".sb-item");
  const rect = item?.getBoundingClientRect();
  // A row drop sits on the edge the line showed. A header takes the chat just below it, and a note is replaced by it.
  const edge = !rect ? null : where === "before" ? "top" : where === "after" ? "bottom"
    : where === "into" && !element.matches(".sb-item") ? (element.classList.contains("sb-note") ? "top" : "bottom") : null;
  const lineY = rect && edge ? (edge === "top" ? rect.top : rect.bottom) : null;
  return { chatId, lineY, edge, key: item?.dataset.itemKey ?? null };
}

export function endDrag() {
  owner = null;
  if (pending) cancelAnimationFrame(pending);
  pending = 0;
  setDragging(null);
  setDraggingGroup(null);
  setIndicator(null);
}

function position(event: DragEvent, target: DropTarget): Position {
  if (inRegular(target)) return "zone";
  if (target.kind === "threadGroup") return "into";
  if (target.kind !== "row" || (target.zone.kind === "shelf" && !target.zone.groupId)) return "into";
  // The list item includes the gap above its row as padding. The centerline belongs to the row alone.
  const el = event.currentTarget as HTMLElement;
  const rect = el.getBoundingClientRect();
  const gap = parseFloat(getComputedStyle(el).paddingTop) || 0;
  return event.clientY < rect.top + gap + (rect.height - gap) / 2 ? "before" : "after";
}

function accepts(target: DropTarget) {
  const grp = draggingGroup();
  if (grp) {
    const shelf = target.kind === "pinned" ? "pinned"
      : target.kind === "shelf" ? target.shelf
        : target.kind === "row" && target.zone.kind === "shelf" ? target.zone.shelf
          : target.kind === "row" && target.zone.kind === "pinned" ? "pinned" : null;
    return !!shelf && shelfTakesDrops(shelf) && shelf !== grp.shelf;
  }
  const id = dragging();
  if (!id) return false;
  const shelf = target.kind === "shelf" ? target.shelf
    : target.kind === "threadGroup" ? target.shelf
      : target.kind === "row" && target.zone.kind === "shelf" ? target.zone.shelf : null;
  if (shelf && !shelfTakesDrops(shelf)) return false;
  return !(target.kind === "row" && target.chatId === id && target.zone.kind !== "regular" && (target.zone.kind !== "shelf" || !!target.zone.groupId));
}

// The element the pointer is over. Browsers send dragenter for the next element before dragleave for the
// last one. Items of the unsectioned list share one indicator, so a late dragleave must not clear it.
let owner: EventTarget | null = null;

/**
 * Spread onto any element that takes drops. The indicator class follows the pointer. Solid ignores
 * `classList` in a spread, so the class comes from here and the element sets no `class` of its own.
 */
export function dropHandlers(target: () => DropTarget | null, base = "") {
  return {
    get class() {
      const current = indicator();
      const t = target();
      const mine = !!t && !!current && current.key === keyOf(t);
      return [base, { "sb-drop-before": mine && current!.position === "before", "sb-drop-after": mine && current!.position === "after", "sb-drop-into": mine && current!.position === "into", "sb-drop-zone": mine && current!.position === "zone" }];
    },
    onDragEnter: (event: DragEvent) => {
      const t = target();
      if (t && accepts(t)) owner = event.currentTarget;
    },
    onDragOver: (event: DragEvent) => {
      const t = target();
      if (!t || !accepts(t)) return;
      event.preventDefault();
      owner = event.currentTarget;
      if (event.dataTransfer) event.dataTransfer.dropEffect = "move";
      const next = { key: keyOf(t), position: position(event, t) };
      const current = indicator();
      if (current?.key !== next.key || current.position !== next.position) setIndicator(next);
    },
    onDragLeave: (event: DragEvent) => {
      if (owner !== event.currentTarget) return;
      const related = event.relatedTarget as Node | null;
      if (related && (event.currentTarget as HTMLElement).contains(related)) return;
      const t = target();
      if (t && indicator()?.key === keyOf(t)) setIndicator(null);
      owner = null;
    },
    onDrop: (event: DragEvent) => {
      const t = target();
      const grp = draggingGroup();
      const id = dragging();
      if ((!id && !grp) || !t || !accepts(t)) return;
      event.preventDefault();
      const where = position(event, t);
      if (id) dropPoint = pointOf(id, event, where);
      endDrag();
      if (grp) {
        const shelf: Shelf | null = t.kind === "pinned" ? "pinned"
          : t.kind === "shelf" ? t.shelf
            : t.kind === "row" && t.zone.kind === "shelf" ? t.zone.shelf
              : t.kind === "row" && t.zone.kind === "pinned" ? "pinned" : null;
        if (shelf) dropGroupOnShelf(grp, shelf);
        return;
      }
      if (id) drop(id, t, where);
    },
  };
}

function dropGroupOnShelf(grp: { shelf: Shelf; groupId: string }, shelf: Shelf) {
  if (shelf === "pinned" && grp.shelf !== "pinned") pinThreadGroup(grp.shelf, grp.groupId);
  else if (shelf === "active") {
    if (grp.shelf === "pinned") pinThreadGroup("pinned", grp.groupId);
    else if (grp.shelf === "settled") settleThreadGroup("settled", grp.groupId);
    else if (grp.shelf === "snoozed") wakeThreadGroup(grp.groupId);
  } else if (shelf === "settled" && grp.shelf !== "settled") {
    settleThreadGroup(grp.shelf, grp.groupId);
  }
}

/** Activity drops: intent, not placement. Section membership is left alone for Standard. */
function dropOnShelf(chatId: string, shelf: Shelf, targetGroupId?: string, after?: string | null, before?: string | null) {
  if (targetGroupId) {
    changeThreadGroup({ action: "assign", sessionId: chatId, groupId: targetGroupId, after: after ?? null, before: before ?? null });
  } else if (threadGroupFor(chatId)) {
    changeThreadGroup({ action: "assign", sessionId: chatId, groupId: null });
  }
  const cloudTarget = chatId.startsWith("cloud:") ? { kind: "cloudWorkspace" as const, workspaceId: chatId.slice(6) } : null;
  const quiet = cloudTarget ? stateOf(policyFor(cloudTarget), Date.now()).mode !== "active" : chatAttentionState(chatId).mode !== "active";
  if (shelf === "settled") return cloudTarget ? changeAttention(cloudTarget, { mode: "settled" }) : setChatAttention(chatId, { mode: "settled" });
  if (shelf === "active" && pinnedIds().includes(chatId)) changePins({ action: "unpin", sessionId: chatId });
  if (shelf === "pinned" && !pinnedIds().includes(chatId)) placePin(chatId, null, pinnedIds()[0] ?? null);
  if (quiet) { if (cloudTarget) void changeAttention(cloudTarget, { mode: "active" }); else reopenChat(chatId); }
}

function drop(chatId: string, target: DropTarget, where: Position) {
  const pins = pinnedIds();
  if (target.kind === "threadGroup") {
    return dropOnShelf(chatId, target.shelf, target.groupId);
  }
  const rowGroupId = target.kind === "row" && (target.zone.kind === "shelf" || target.zone.kind === "pinned") ? target.zone.groupId : undefined;
  const shelf = target.kind === "shelf" ? target.shelf
    : target.kind === "row" && target.zone.kind === "shelf" ? target.zone.shelf
      : target.kind === "row" && target.zone.kind === "pinned" && rowGroupId ? "pinned" : null;
  if (shelf) {
    const anchor = target.kind === "row" ? target.chatId : null;
    return dropOnShelf(chatId, shelf, rowGroupId, where === "after" ? anchor : null, where === "before" ? anchor : null);
  }
  // Pinning from a quiet Activity shelf also wakes the thread; reordering an existing pin doesn't.
  const intoPinned = target.kind === "pinned" || (target.kind === "row" && target.zone.kind === "pinned");
  if (intoPinned) {
    if (chatId.startsWith("cloud:")) { const target = { kind: "cloudWorkspace" as const, workspaceId: chatId.slice(6) }; if (stateOf(policyFor(target), Date.now()).mode !== "active") void changeAttention(target, { mode: "active" }); }
    else if (pinDropReopens(pins, chatId, chatAttentionState(chatId).mode !== "active")) reopenChat(chatId);
  }
  const section = sections().find((s) => s.sessionIds.includes(chatId));
  if (target.kind === "pinned") return placePin(chatId, null, pins.find((id) => id !== chatId) ?? null);
  if (target.kind === "section") {
    const first = sections().find((s) => s.id === target.id)?.sessionIds.find((id) => id !== chatId) ?? null;
    return changeSection({ action: "assign", sessionId: chatId, sectionId: target.id, before: first });
  }
  const zone = target.kind === "row" ? target.zone : ({ kind: "regular" } as Zone);
  const anchor = target.kind === "row" ? target.chatId : null;
  if (zone.kind === "pinned") {
    return placePin(chatId, where === "after" ? anchor : null, where === "before" ? anchor : null);
  }
  if (zone.kind === "section") {
    return changeSection({
      action: "assign",
      sessionId: chatId,
      sectionId: zone.id,
      after: where === "after" ? anchor : null,
      before: where === "before" ? anchor : null,
    });
  }
  if (pins.includes(chatId)) changePins({ action: "unpin", sessionId: chatId });
  if (section) changeSection({ action: "assign", sessionId: chatId, sectionId: null });
}
