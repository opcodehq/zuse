// Unified-diff parsing, ported from crates/ui/src/changes.rs (parse_patch, file_notices).

export type LineKind = "add" | "del" | "context" | "meta";

export interface DiffLine {
  kind: LineKind;
  oldNo: number | null;
  newNo: number | null;
  text: string;
  /** The line on the other side of a paired change; set by `parsePatch`. */
  pair?: DiffLine;
}

export interface Seg {
  text: string;
  changed: boolean;
}

export interface Hunk {
  header: string;
  lines: DiffLine[];
}

export interface FileDiff {
  path: string;
  oldPath: string | null;
  status: "modified" | "added" | "deleted" | "renamed";
  binary: boolean;
  hunks: Hunk[];
  additions: number;
  deletions: number;
  notices: string[];
}

function stripPrefix(path: string) {
  return path.startsWith("a/") || path.startsWith("b/") ? path.slice(2) : path;
}

function unquote(path: string) {
  if (!path.startsWith('"')) return path;
  try {
    return JSON.parse(path) as string;
  } catch {
    return path.slice(1, -1);
  }
}

function parseGitPaths(rest: string): [string, string] {
  const quoted = rest.match(/^("(?:[^"\\]|\\.)*") ("(?:[^"\\]|\\.)*")$/);
  if (quoted) return [stripPrefix(unquote(quoted[1]!)), stripPrefix(unquote(quoted[2]!))];
  // Unquoted paths: "a/x b/x" — split at the " b/" that makes both halves equal when possible.
  const half = rest.indexOf(" b/");
  if (half >= 0) return [stripPrefix(rest.slice(0, half)), stripPrefix(rest.slice(half + 1))];
  const parts = rest.split(" ");
  return [stripPrefix(parts[0] ?? rest), stripPrefix(parts[1] ?? rest)];
}

function parseHunkHeader(raw: string): [number, number] | null {
  const match = raw.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/);
  return match ? [Number(match[1]), Number(match[2])] : null;
}

export function parsePatch(patch: string): FileDiff[] {
  const files: FileDiff[] = [];
  let inHunk = false;
  let oldNo = 0;
  let newNo = 0;
  for (const raw of patch.split("\n")) {
    if (raw.startsWith("diff --git ")) {
      const [old, next] = parseGitPaths(raw.slice(11));
      files.push({ path: next, oldPath: old !== next ? old : null, status: old !== next ? "renamed" : "modified", binary: false, hunks: [], additions: 0, deletions: 0, notices: [] });
      inHunk = false;
      continue;
    }
    const file = files[files.length - 1];
    if (!file) continue;
    if (raw.startsWith("@@")) {
      const parsed = parseHunkHeader(raw);
      if (parsed) {
        [oldNo, newNo] = parsed;
        file.hunks.push({ header: raw, lines: [] });
        inHunk = true;
      }
      continue;
    }
    if (inHunk) {
      const hunk = file.hunks[file.hunks.length - 1]!;
      const marker = raw[0];
      const body = raw.slice(1);
      if (marker === "+") {
        file.additions++;
        hunk.lines.push({ kind: "add", oldNo: null, newNo: newNo++, text: body });
        continue;
      }
      if (marker === "-") {
        file.deletions++;
        hunk.lines.push({ kind: "del", oldNo: oldNo++, newNo: null, text: body });
        continue;
      }
      if (marker === " " || raw === "") {
        hunk.lines.push({ kind: "context", oldNo: oldNo++, newNo: newNo++, text: body });
        continue;
      }
      if (marker === "\\") {
        hunk.lines.push({ kind: "meta", oldNo: null, newNo: null, text: raw.replace(/^\\\s*/, "") });
        continue;
      }
      inHunk = false;
    }
    if (raw.startsWith("new file mode")) file.status = "added";
    else if (raw.startsWith("deleted file mode")) file.status = "deleted";
    else if (raw.startsWith("rename from ")) {
      file.status = "renamed";
      file.oldPath = raw.slice(12).trim();
    } else if (raw.startsWith("rename to ")) {
      file.status = "renamed";
      file.path = raw.slice(10).trim();
    } else if (raw.startsWith("Binary files") || raw.startsWith("GIT binary patch")) file.binary = true;
    else if (raw.startsWith("new mode ")) file.notices.push(`Mode changed to ${raw.slice(9).trim()}`);
    else if (raw.startsWith("+++ ")) {
      const next = raw.slice(4).trim();
      if (next === "/dev/null") file.status = "deleted";
      else if (!file.oldPath) file.path = stripPrefix(unquote(next));
    } else if (raw.startsWith("--- ") && raw.slice(4).trim() === "/dev/null") file.status = "added";
  }
  // A trailing newline in the patch leaves an empty context line at the end of the last hunk.
  for (const file of files) {
    const last = file.hunks[file.hunks.length - 1];
    const tail = last?.lines[last.lines.length - 1];
    if (tail && tail.kind === "context" && tail.text === "") last!.lines.pop();
  }
  for (const file of files) for (const hunk of file.hunks) pairChanges(hunk.lines);
  return files;
}

/** Link each run of removed lines to the run of added lines that follows it, when both runs have the same length. */
function pairChanges(lines: DiffLine[]) {
  let i = 0;
  while (i < lines.length) {
    if (lines[i]!.kind !== "del") {
      i++;
      continue;
    }
    let mid = i;
    while (mid < lines.length && lines[mid]!.kind === "del") mid++;
    // A "\ No newline at end of file" marker can sit between the two runs.
    let addStart = mid;
    while (addStart < lines.length && lines[addStart]!.kind === "meta") addStart++;
    let end = addStart;
    while (end < lines.length && lines[end]!.kind === "add") end++;
    if (mid - i === end - addStart) {
      for (let k = 0; k < mid - i; k++) {
        lines[i + k]!.pair = lines[addStart + k];
        lines[addStart + k]!.pair = lines[i + k];
      }
    }
    i = end > addStart ? end : mid;
  }
}

const MAX_INLINE_CHARS = 2000;
const MAX_INLINE_TOKENS = 600;
const MAX_CHANGED_RATIO = 0.6;
const TOKEN = /[\p{L}\p{N}_]+|\s+|[^\p{L}\p{N}_\s]/gu;
const segmentCache = new WeakMap<DiffLine, Seg[] | null>();

/** The parts of a changed line that differ from its paired line, or null when highlighting them adds nothing. */
export function lineSegments(line: DiffLine): Seg[] | null {
  if (!line.pair) return null;
  if (!segmentCache.has(line)) {
    const [del, add] = line.kind === "del" ? [line, line.pair] : [line.pair, line];
    const result = inlineSegments(del.text, add.text);
    segmentCache.set(del, result?.old ?? null);
    segmentCache.set(add, result?.new ?? null);
  }
  return segmentCache.get(line) ?? null;
}

/** Token-level diff of two lines. Returns null when the lines are too long, identical, or mostly different. */
export function inlineSegments(oldText: string, newText: string): { old: Seg[]; new: Seg[] } | null {
  if (oldText === newText || oldText.length > MAX_INLINE_CHARS || newText.length > MAX_INLINE_CHARS) return null;
  const a = oldText.match(TOKEN) ?? [];
  const b = newText.match(TOKEN) ?? [];
  let head = 0;
  while (head < a.length && head < b.length && a[head] === b[head]) head++;
  let tail = 0;
  while (tail < a.length - head && tail < b.length - head && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail++;
  const midA = a.slice(head, a.length - tail);
  const midB = b.slice(head, b.length - tail);
  if (midA.length > MAX_INLINE_TOKENS || midB.length > MAX_INLINE_TOKENS) return null;

  // LCS table over the differing middle; walk it forwards to mark the tokens outside the LCS.
  const width = midB.length + 1;
  const table = new Uint16Array((midA.length + 1) * width);
  for (let i = midA.length - 1; i >= 0; i--) {
    for (let j = midB.length - 1; j >= 0; j--) {
      table[i * width + j] = midA[i] === midB[j] ? table[(i + 1) * width + j + 1]! + 1 : Math.max(table[(i + 1) * width + j]!, table[i * width + j + 1]!);
    }
  }
  const oldChanged = new Array<boolean>(a.length).fill(false);
  const newChanged = new Array<boolean>(b.length).fill(false);
  let i = 0;
  let j = 0;
  while (i < midA.length && j < midB.length) {
    if (midA[i] === midB[j]) {
      i++;
      j++;
    } else if (table[(i + 1) * width + j]! >= table[i * width + j + 1]!) oldChanged[head + i++] = true;
    else newChanged[head + j++] = true;
  }
  while (i < midA.length) oldChanged[head + i++] = true;
  while (j < midB.length) newChanged[head + j++] = true;

  const old = mergeSegments(a, oldChanged);
  const next = mergeSegments(b, newChanged);
  const changed = (segs: Seg[]) => segs.reduce((n, s) => n + (s.changed ? s.text.length : 0), 0);
  const total = Math.max(oldText.length, newText.length);
  if (total === 0 || Math.max(changed(old), changed(next)) / total > MAX_CHANGED_RATIO) return null;
  return { old, new: next };
}

/** Cut segments at a character offset, for rendering the leading indent apart from the code. */
export function splitSegments(segs: Seg[], at: number): [Seg[], Seg[]] {
  const head: Seg[] = [];
  const tail: Seg[] = [];
  let pos = 0;
  for (const seg of segs) {
    const cut = Math.min(Math.max(at - pos, 0), seg.text.length);
    if (cut > 0) head.push({ text: seg.text.slice(0, cut), changed: seg.changed });
    if (cut < seg.text.length) tail.push({ text: seg.text.slice(cut), changed: seg.changed });
    pos += seg.text.length;
  }
  return [head, tail];
}

/** Join tokens into segments. A whitespace-only gap between two changed runs joins them. */
function mergeSegments(tokens: string[], changed: boolean[]): Seg[] {
  const segs: Seg[] = [];
  tokens.forEach((text, index) => {
    const flag = changed[index]!;
    const last = segs[segs.length - 1];
    if (last && last.changed === flag) last.text += text;
    else segs.push({ text, changed: flag });
  });
  for (let k = segs.length - 2; k > 0; k--) {
    const seg = segs[k]!;
    if (!seg.changed && /^\s+$/.test(seg.text) && segs[k - 1]!.changed && segs[k + 1]!.changed) {
      segs[k - 1]!.text += seg.text + segs[k + 1]!.text;
      segs.splice(k, 2);
    }
  }
  return segs;
}

export function fileNotices(file: FileDiff) {
  const notices: string[] = [];
  if (file.status === "added") notices.push("New file");
  else if (file.status === "deleted") notices.push("Deleted file");
  else if (file.status === "renamed") notices.push(`Renamed from ${file.oldPath ?? "?"}`);
  if (file.binary) notices.push("Binary file — contents not shown");
  return [...notices, ...file.notices];
}

/** One row of a side-by-side diff. A context line has both halves; a change with no counterpart has one. */
export interface LinePair {
  left: DiffLine | null;
  right: DiffLine | null;
}

/** Pair a hunk's lines for the split view: a run of removals sits beside the additions that replace it. */
export function splitPairs(lines: DiffLine[]): (LinePair | DiffLine)[] {
  const out: (LinePair | DiffLine)[] = [];
  let dels: DiffLine[] = [];
  let adds: DiffLine[] = [];
  let notes: DiffLine[] = [];
  const settle = () => {
    for (let i = 0; i < Math.max(dels.length, adds.length); i++) out.push({ left: dels[i] ?? null, right: adds[i] ?? null });
    out.push(...notes);
    dels = [];
    adds = [];
    notes = [];
  };
  for (const line of lines) {
    if (line.kind === "add") adds.push(line);
    else if (line.kind === "meta") {
      // "No newline at end of file" can sit between the two runs of one change.
      if (dels.length || adds.length) notes.push(line);
      else out.push(line);
    } else {
      if (line.kind === "context" || adds.length) settle();
      if (line.kind === "del") dels.push(line);
      else out.push({ left: line, right: line });
    }
  }
  settle();
  return out;
}

/** "@@ -1,9 +1,14 @@ impl Cache {" as its line range and the scope Git names after it. */
export function hunkParts(header: string): [string, string] {
  const end = header.indexOf("@@", 2);
  return end < 0 ? [header, ""] : [header.slice(0, end + 2), header.slice(end + 2).trim()];
}

/** Identifies a file's changes, so a "Viewed" mark falls away when they change. */
export function fileFingerprint(file: FileDiff): string {
  let hash = 5381;
  const add = (text: string) => {
    for (let i = 0; i < text.length; i++) hash = ((hash * 33) ^ text.charCodeAt(i)) >>> 0;
  };
  for (const hunk of file.hunks) {
    add(hunk.header);
    for (const line of hunk.lines) add(`${line.kind[0]}${line.text}\n`);
  }
  for (const notice of fileNotices(file)) add(notice);
  return `${file.path}\0${hash.toString(36)}`;
}

/** A coloured piece of a line: `[start, end, colour, font style]`. */
export type Token = [number, number, string | undefined, number];

export interface TextRun {
  text: string;
  changed: boolean;
  color?: string;
  style: number;
}

/** Cut a line wherever its colour or its changed words start or end. */
export function textRuns(text: string, segs: Seg[] | null, tokens: Token[] | null): TextRun[] {
  if (!text) return [];
  const cuts = new Set([0, text.length]);
  let at = 0;
  const marks = (segs ?? []).map((seg) => {
    const from = at;
    at += seg.text.length;
    cuts.add(from);
    return { from, to: at, changed: seg.changed };
  });
  for (const [from, to] of tokens ?? []) {
    cuts.add(Math.min(from, text.length));
    cuts.add(Math.min(to, text.length));
  }
  const order = [...cuts].sort((a, b) => a - b);
  const runs: TextRun[] = [];
  for (let i = 0; i + 1 < order.length; i++) {
    const from = order[i]!;
    const token = tokens?.find((t) => t[0] <= from && from < t[1]);
    runs.push({
      text: text.slice(from, order[i + 1]!),
      changed: marks.some((mark) => mark.changed && mark.from <= from && from < mark.to),
      color: token?.[2],
      style: token?.[3] ?? 0,
    });
  }
  return runs;
}

export type DiffRow =
  | { kind: "file"; file: number }
  | { kind: "notice"; file: number; text: string }
  | { kind: "hunk"; file: number; text: string }
  | { kind: "line"; file: number; line: DiffLine }
  | { kind: "pair"; file: number; pair: LinePair }
  | { kind: "end"; file: number };

/** Flatten files into virtual rows, skipping the bodies of collapsed files. */
export function diffRows(files: FileDiff[], collapsed: (path: string) => boolean, split = false): DiffRow[] {
  const rows: DiffRow[] = [];
  files.forEach((file, index) => {
    rows.push({ kind: "file", file: index });
    if (collapsed(file.path)) return;
    for (const text of fileNotices(file)) rows.push({ kind: "notice", file: index, text });
    for (const hunk of file.hunks) {
      rows.push({ kind: "hunk", file: index, text: hunk.header });
      if (!split) for (const line of hunk.lines) rows.push({ kind: "line", file: index, line });
      else for (const row of splitPairs(hunk.lines)) rows.push("kind" in row ? { kind: "line", file: index, line: row } : { kind: "pair", file: index, pair: row });
    }
    rows.push({ kind: "end", file: index });
  });
  return rows;
}
