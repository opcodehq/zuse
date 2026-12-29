// Where review threads and an opened Zuse Review finding sit in a pull request's diff. The one place
// that turns GitHub's `diffSide` / `line` and a finding's side and range into "this diff line": both
// renderers (PatchDiff on @pierre/diffs and the plain DiffView) ask here.

/** Which version of the file a line number counts in: `old` is the base (left), `new` the head. */
export type Side = "old" | "new";

/** A GitHub review thread, as the protocol sends it. `diffSide` is `LEFT` (base) or `RIGHT` (head). */
export interface DiffThread {
  id: string;
  path: string;
  line?: number | null;
  diffSide?: string | null;
  isResolved: boolean;
  isOutdated: boolean;
  viewerCanReply?: boolean;
  viewerCanResolve?: boolean;
  viewerCanUnresolve?: boolean;
  comments: { id: string; author: { login: string }; body: string; createdAt: string; state?: string }[];
}

/** Scroll to and highlight lines `line`..`end` on `side` (default `new`); change `key` to jump again. */
export interface DiffFocus {
  path: string;
  line: number;
  end?: number;
  side?: Side;
  key: number;
}

/** A diff line's number in the base and the head file: a deletion has only `oldNo`, an addition only `newNo`. */
export interface LineNumbers {
  oldNo: number | null;
  newNo: number | null;
}

/** Something shown under the line numbered `line` on `side` of `path`; `key` says what. */
export interface LineCard {
  key: string;
  path: string;
  side: Side;
  line: number;
}

export const threadSide = (diffSide?: string | null): Side => (diffSide === "LEFT" ? "old" : "new");

export const lineOn = (line: LineNumbers, side: Side): number | null => (side === "old" ? line.oldNo : line.newNo);

/** @pierre/diffs names the base side `deletions` and the head side `additions`. */
export const pierreSide = (side: Side) => (side === "old" ? ("deletions" as const) : ("additions" as const));

/** A card for each thread with a current line to sit under; outdated, line-less and comment-less threads are left out. */
export function threadCards(threads: readonly DiffThread[] | null | undefined): LineCard[] {
  return (threads ?? []).flatMap((thread) =>
    thread.isOutdated || !thread.line || !thread.comments.length ? [] : [{ key: `thread:${thread.id || thread.comments[0]!.id}`, path: thread.path, side: threadSide(thread.diffSide), line: thread.line }],
  );
}

/** The thread a card stands for. */
export const threadOf = <T extends DiffThread>(threads: readonly T[] | null | undefined, key: string) => threads?.find((thread) => key === `thread:${thread.id || thread.comments[0]?.id}`);

/** Where a hunk's lines start on each side, and how many there are; as @pierre/diffs parses it. */
export interface HunkLines {
  additionStart: number;
  additionCount: number;
  deletionStart: number;
  deletionCount: number;
}

/** The lines from `from` to `to`, up to the end of the hunk `from` is in: GitHub takes no comment that reaches past it. */
export function withinHunk(hunks: readonly HunkLines[], side: Side, from: number, to: number): { startLine: number; line: number } {
  const spans = hunks.map((hunk) => (side === "new" ? [hunk.additionStart, hunk.additionStart + hunk.additionCount - 1] : [hunk.deletionStart, hunk.deletionStart + hunk.deletionCount - 1]) as [number, number]);
  const [first, last] = spans.find(([start, end]) => from >= start && from <= end) ?? [from, from];
  const end = Math.min(Math.max(to, first), last);
  return { startLine: Math.min(from, end), line: Math.max(from, end) };
}

/** Looks up the cards under one diff line of a file: a context line carries both sides' cards. */
export function cardIndex(cards: readonly LineCard[] | null | undefined): (path: string, line: LineNumbers) => LineCard[] {
  const map = new Map<string, { order: number; card: LineCard }[]>();
  (cards ?? []).forEach((card, order) => {
    const key = `${card.side}:${card.line}:${card.path}`;
    map.set(key, [...(map.get(key) ?? []), { order, card }]);
  });
  return (path, line) => {
    const at = (side: Side) => {
      const n = lineOn(line, side);
      return n == null ? [] : (map.get(`${side}:${n}:${path}`) ?? []);
    };
    return [...at("old"), ...at("new")].sort((a, b) => a.order - b.order).map((a) => a.card);
  };
}

/** The focused finding's side and first and last line. */
export function focusRange(focus: DiffFocus): { side: Side; start: number; end: number } {
  return { side: focus.side ?? "new", start: focus.line, end: Math.max(focus.end ?? focus.line, focus.line) };
}

/** Whether a diff line of `path` is a focused line: its number on the focus's side is in range. */
export function covers(focus: DiffFocus | null | undefined, path: string, line: LineNumbers): boolean {
  if (!focus || focus.path !== path) return false;
  const { side, start, end } = focusRange(focus);
  const n = lineOn(line, side);
  return n != null && n >= start && n <= end;
}

/** Whether a diff line is the one to scroll to: the focus's first line, on its side. */
export function startsAt(focus: DiffFocus, path: string, line: LineNumbers): boolean {
  const { side, start } = focusRange(focus);
  return focus.path === path && lineOn(line, side) === start;
}
