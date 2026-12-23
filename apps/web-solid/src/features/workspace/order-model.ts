import type { ReviewRank } from "./types";

export type DiffOrder = "importance" | "path";
/** The engine's rank for each path. */
export type Ranks = ReadonlyMap<string, ReviewRank>;

/** `files` in the chosen order. A file the engine did not rank keeps its place after the ones it did. */
export function arrangeFiles<T>(files: T[], pathOf: (file: T) => string, ranks: Ranks | undefined, order: DiffOrder): T[] {
  if (order === "path" || !ranks?.size) return files;
  const place = (file: T) => ranks.get(pathOf(file))?.position ?? Number.MAX_SAFE_INTEGER;
  return [...files].sort((a, b) => place(a) - place(b));
}
