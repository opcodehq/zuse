import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { diffRows, fileFingerprint, hunkParts, inlineSegments, lineSegments, parsePatch, splitPairs, splitSegments, textRuns } from "./diff";

const join = (segs: { text: string; changed: boolean }[]) => segs.map((s) => (s.changed ? `[${s.text}]` : s.text)).join("");

describe("inlineSegments", () => {
  test("marks a single changed word", () => {
    const r = inlineSegments("const value = compute(a);", "const value = compute(b);")!;
    assert.equal(join(r.old), "const value = compute([a]);");
    assert.equal(join(r.new), "const value = compute([b]);");
  });

  test("marks an insertion on the new side only", () => {
    const r = inlineSegments("call(x)", "call(x, y)")!;
    assert.equal(join(r.old), "call(x)");
    assert.equal(join(r.new), "call(x[, y])");
  });

  test("returns null for identical, mostly different or very long lines", () => {
    assert.equal(inlineSegments("same", "same"), null);
    assert.equal(inlineSegments("alpha beta gamma", "one two three four"), null);
    assert.equal(inlineSegments("a".repeat(2001), "b".repeat(2001)), null);
  });

  test("joins changed words across a whitespace gap", () => {
    const r = inlineSegments("keep one two keep keep keep", "keep 1 2 keep keep keep")!;
    assert.equal(join(r.old), "keep [one two] keep keep keep");
  });
});

describe("parsePatch pairing", () => {
  const patch = (body: string) => `diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,4 +1,4 @@\n${body}\n`;

  test("pairs equal-length removed and added runs line by line", () => {
    const [file] = parsePatch(patch(" keep\n-let a = 1;\n-let b = 2;\n+let a = 3;\n+let b = 4;\n keep"));
    const lines = file!.hunks[0]!.lines;
    assert.equal(lines[1]!.pair, lines[3]);
    assert.equal(lines[4]!.pair, lines[2]);
    assert.equal(join(lineSegments(lines[3]!)!), "let a = [3];");
  });

  test("pairs across a no-newline marker between the runs", () => {
    const [file] = parsePatch(patch("-compute(a)\n\\ No newline at end of file\n+compute(b)\n\\ No newline at end of file"));
    const lines = file!.hunks[0]!.lines;
    assert.deepEqual(lines.map((l) => l.kind), ["del", "meta", "add", "meta"]);
    assert.equal(lines[0]!.pair, lines[2]);
    assert.equal(join(lineSegments(lines[2]!)!), "compute([b])");
    assert.equal(lines[1]!.pair, undefined);
  });

  test("does not pair across a context line", () => {
    const [file] = parsePatch(patch("-let a = 1;\n keep\n+let a = 2;"));
    assert.ok(file!.hunks[0]!.lines.every((l) => !l.pair));
  });

  test("leaves uneven runs and untracked-style hunks unpaired", () => {
    const [uneven] = parsePatch(patch("-one\n-two\n+three"));
    assert.equal(uneven!.hunks[0]!.lines.every((l) => !l.pair), true);
    const [added] = parsePatch(patch("+one\n+two"));
    assert.equal(added!.hunks[0]!.lines.every((l) => lineSegments(l) === null), true);
  });
});

describe("splitSegments", () => {
  test("cuts a segment that spans the offset", () => {
    const [head, tail] = splitSegments([{ text: "  ab", changed: true }, { text: "cd", changed: false }], 2);
    assert.equal(join(head), "[  ]");
    assert.equal(join(tail), "[ab]cd");
  });

  test("returns an empty head for offset 0", () => {
    const [head, tail] = splitSegments([{ text: "ab", changed: false }], 0);
    assert.equal(head.length, 0);
    assert.equal(join(tail), "ab");
  });
});

describe("split view", () => {
  const patch = (body: string) => parsePatch(`diff --git a/x.ts b/x.ts\n--- a/x.ts\n+++ b/x.ts\n@@ -1,4 +1,4 @@ fn a()\n${body}`)[0]!;
  const shape = (body: string) => splitPairs(patch(body).hunks[0]!.lines).map((row) => ("kind" in row ? row.kind : [row.left?.text ?? null, row.right?.text ?? null]));

  test("sits a change beside what it replaces and leaves a gap for the rest", () => {
    assert.deepEqual(shape(" a\n-b\n-c\n+d\n e"), [["a", "a"], ["b", "d"], ["c", null], ["e", "e"]]);
  });
  test("starts a new pair when removals follow additions", () => {
    assert.deepEqual(shape("-a\n+b\n-c\n+d"), [["a", "b"], ["c", "d"]]);
  });
  test("keeps a no-newline note out of the pairing", () => {
    assert.deepEqual(shape("-a\n\\ No newline at end of file\n+b"), [["a", "b"], "meta"]);
  });
  test("rows follow the layout and skip collapsed files", () => {
    const files = [patch("-a\n+b")];
    assert.deepEqual(diffRows(files, () => true).map((r) => r.kind), ["file"]);
    assert.deepEqual(diffRows(files, () => false).map((r) => r.kind), ["file", "hunk", "line", "line", "end"]);
    assert.deepEqual(diffRows(files, () => false, true).map((r) => r.kind), ["file", "hunk", "pair", "end"]);
  });
  test("a viewed mark changes with the file's contents", () => {
    assert.equal(fileFingerprint(patch("-a\n+b")), fileFingerprint(patch("-a\n+b")));
    assert.notEqual(fileFingerprint(patch("-a\n+b")), fileFingerprint(patch("-a\n+c")));
  });
  test("reads the scope after a hunk's range", () => {
    assert.deepEqual(hunkParts("@@ -1,4 +1,4 @@ fn a()"), ["@@ -1,4 +1,4 @@", "fn a()"]);
    assert.deepEqual(hunkParts("@@ -1 +1 @@"), ["@@ -1 +1 @@", ""]);
  });
  test("cuts a line at colours and changed words", () => {
    assert.deepEqual(
      textRuns("let a", [{ text: "let ", changed: false }, { text: "a", changed: true }], [[0, 3, "red", 0]]),
      [{ text: "let", changed: false, color: "red", style: 0 }, { text: " ", changed: false, color: undefined, style: 0 }, { text: "a", changed: true, color: undefined, style: 0 }],
    );
  });
});
