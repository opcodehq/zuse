// Unsaved edits over a saved, revisioned value. Reads and conflicts never replace what the person typed.
export const same = (a: unknown, b: unknown) => a === b || JSON.stringify(a) === JSON.stringify(b);

export interface Draft<T> {
  /** The saved value the edits were made over, and its revision: what a save says it expects. */
  base: T;
  revision: number;
  edits: Partial<T>;
  /** Fields both sides changed. A save waits until the person chooses. */
  conflicts: (keyof T)[];
}
export const changed = <T extends object>(saved: T, edits: Partial<T>) => (Object.keys(edits) as (keyof T)[]).filter(key => edits[key] !== undefined && !same(edits[key], saved[key]));
const pick = <T extends object>(edits: Partial<T>, keys: (keyof T)[]) => Object.fromEntries(keys.map(key => [key, edits[key]])) as Partial<T>;

/** Records one edit; null once nothing differs from the saved value. */
export function edit<T extends object>(draft: Draft<T> | null, saved: T, revision: number, change: Partial<T>): Draft<T> | null {
  const from = draft ?? { base: saved, revision, edits: {}, conflicts: [] };
  return receive({ ...from, edits: { ...from.edits, ...change } }, saved, revision);
}
/**
 * Moves edits onto the newest saved value. Fields only one side changed merge silently; a field both sides changed
 * keeps the old base and is reported.
 */
export function receive<T extends object>(draft: Draft<T> | null, saved: T, revision: number): Draft<T> | null {
  if (!draft) return null;
  const keep = changed(saved, draft.edits);
  if (!keep.length) return null;
  const conflicts = keep.filter(key => !same(draft.base[key], saved[key]));
  return conflicts.length ? { ...draft, edits: pick(draft.edits, keep), conflicts } : { base: saved, revision, edits: pick(draft.edits, keep), conflicts };
}
/** After a save: anything typed while it ran stays an edit of what was just saved. */
export const settle = <T extends object>(draft: Draft<T> | null, saved: T, revision: number) => draft && receive({ ...draft, base: saved, revision }, saved, revision);
/** Keeps the person's version of every field, or takes the saved one where both changed. */
export function resolve<T extends object>(draft: Draft<T> | null, saved: T, revision: number, mine: boolean): Draft<T> | null {
  if (!draft) return null;
  const edits = mine ? draft.edits : pick(draft.edits, (Object.keys(draft.edits) as (keyof T)[]).filter(key => !draft.conflicts.includes(key)));
  return settle({ ...draft, edits }, saved, revision);
}
export const merged = <T extends object>(draft: Draft<T> | null, saved: T): T => (draft ? { ...saved, ...draft.edits } : saved);
