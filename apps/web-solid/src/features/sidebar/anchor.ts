// A drag adds drop zones to the list, for example an empty Pinned section. Items above the dragged
// row push it down. The list scrolls by the height that the zones add above the row, so the row
// stays under the pointer. Browser scroll anchoring cannot do this: Safari lacks it, and it skips
// items that script positions.
import type { Item } from "./model";

type Sized = Pick<Item, "size">;

/** The height of all items before the one that `match` finds, or null when there is none. */
export function offsetOf<T extends Sized>(items: readonly T[], match: (item: T) => boolean): number | null {
  let offset = 0;
  for (const item of items) {
    if (match(item)) return offset;
    offset += item.size;
  }
  return null;
}

/** How far the item that `match` finds moved down from `before` to `after`, or 0 when it is not in both. */
export function anchorShift<T extends Sized>(before: readonly T[], after: readonly T[], match: (item: T) => boolean): number {
  const from = offsetOf(before, match);
  const to = offsetOf(after, match);
  return from === null || to === null ? 0 : to - from;
}

/** Matches the list item of a chat or cloud thread. */
export const isChatItem = (id: string) => (item: Item) =>
  (item.kind === "row" && item.chatId === id) || (item.kind === "cloud" && item.entry.id === id);
