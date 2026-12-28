// Wrapped, the browser's half (crates/protocol/src/wrapped.rs): which year is told, the story as the engine tells it
// and turning its cards.
import type { InternAvatar } from "@/core/intern-types";

export interface Face {
  name: string;
  avatar: InternAvatar;
  image?: string;
}
export type Chart =
  | { type: "columns"; values: number[]; marked: number; from: string; to: string }
  | { type: "ranking"; rows: { label: string; value: string; share: number }[] }
  | { type: "interns"; rows: (Face & { value: string })[] };
export interface Card {
  kind: string;
  lead: string;
  figure: string;
  unit: string;
  detail: string;
  chart?: Chart;
}
export interface Story {
  title: string;
  /** Empty when there is too little to tell. */
  cards: Card[];
  notes: string[];
  /** A base64 PNG. */
  picture: string | null;
  pictureAlt: string;
}

/** `ENOUGH_TURNS` in the engine. */
export const ENOUGH_TURNS = 20;

/** `Edition::on`: this year from 20 December, pointed out until 15 January. */
export function edition(today: Date) {
  const month = today.getMonth() + 1;
  const ending = month === 12 && today.getDate() >= 20;
  return {
    year: today.getFullYear() - (ending ? 0 : 1),
    announced: ending || (month === 1 && today.getDate() <= 15),
  };
}

/** Where a key takes the story, or null when it means nothing to it. */
export function keyTarget(key: string, at: number, pages: number): number | null {
  const last = Math.max(0, pages - 1);
  if (["ArrowRight", "ArrowDown", "PageDown", " ", "Enter"].includes(key)) return Math.min(at + 1, last);
  if (["ArrowLeft", "ArrowUp", "PageUp"].includes(key)) return Math.max(at - 1, 0);
  if (key === "Home") return 0;
  if (key === "End") return last;
  return null;
}

/** 1 for the next card, -1 for the one before, 0 for a tap or a scroll. */
export function swipe(dx: number, dy: number): -1 | 0 | 1 {
  if (Math.abs(dx) < 48 || Math.abs(dx) < Math.abs(dy) * 1.5) return 0;
  return dx < 0 ? 1 : -1;
}
