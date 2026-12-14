/** The view is at the end, not merely near it, within this distance. */
export const AT_BOTTOM_PX = 2;
/**
 * A move down that ends this close to the end follows the stream again, so the keys can catch a stream that
 * keeps growing. Keep it under half of one arrow key step (about 40 px): one step short must stay unpinned.
 */
export const REPIN_PX = 20;

export interface ScrollStep {
  /** Distance from the end and `scrollTop` now, and at the previous scroll event. */
  distance: number;
  top: number;
  prevDistance: number;
  prevTop: number;
  /** The scroll follows the user's own input closely. */
  intent: boolean;
}

/** Layout rounding is not a move away from the end. */
const SLACK_PX = 0.5;

/**
 * Whether the list follows the end after a scroll event. A move up that takes the view farther from the end is
 * the user leaving it, however short it is. Layout, such as a clamp after a row shrinks, keeps the distance
 * the same and never unpins. Only a move down that ends within `REPIN_PX` of the end pins again; stopping one key step short does not.
 */
export function nextPinned(pinned: boolean, step: ScrollStep): boolean {
  // Past the end (a rubber band on Safari) the distance is negative. Coming back to the end is not a move away from it.
  const before = Math.max(0, step.prevDistance);
  if (step.top < step.prevTop && step.distance > before + SLACK_PX) return false;
  if (step.distance <= REPIN_PX) return step.top > step.prevTop ? true : pinned;
  return step.intent ? false : pinned;
}
