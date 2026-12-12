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
  comments: { id: string; author: { login: string }; body: string; createdAt: string }[];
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

/** Where a thread sits: under the line numbered `line` on `side` of `path`. */
export interface ThreadAnchor<T extends DiffThread = DiffThread> {
  path: string;
  side: Side;
  line: number;
  thread: T;
}

export const threadSide = (diffSide?: string | null): Side => (diffSide === "LEFT" ? "old" : "new");

export const lineOn = (line: LineNumbers, side: Side): number | null => (side === "old" ? line.oldNo : line.newNo);

/** @pierre/diffs names the base side `deletions` and the head side `additions`. */
export const pierreSide = (side: Side) => (side === "old" ? ("deletions" as const) : ("additions" as const));

/** Threads with a current line to sit under; outdated, line-less and comment-less threads are left out. */
export function threadAnchors<T extends DiffThread>(threads: readonly T[] | null | undefined): ThreadAnchor<T>[] {
  const anchors: ThreadAnchor<T>[] = [];
  for (const thread of threads ?? []) {
    if (thread.isOutdated || !thread.line || !thread.comments.length) continue;
    anchors.push({ path: thread.path, side: threadSide(thread.diffSide), line: thread.line, thread });
  }
  return anchors;
}

/** Looks up the threads under one diff line of a file: a context line carries both sides' threads. */
export function threadIndex<T extends DiffThread>(threads: readonly T[] | null | undefined): (path: string, line: LineNumbers) => T[] {
  const map = new Map<string, { order: number; thread: T }[]>();
  threadAnchors(threads).forEach((anchor, order) => {
    const key = `${anchor.side}:${anchor.line}:${anchor.path}`;
    map.set(key, [...(map.get(key) ?? []), { order, thread: anchor.thread }]);
  });
  return (path, line) => {
    const at = (side: Side) => {
      const n = lineOn(line, side);
      return n == null ? [] : (map.get(`${side}:${n}:${path}`) ?? []);
    };
    return [...at("old"), ...at("new")].sort((a, b) => a.order - b.order).map((a) => a.thread);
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
