// @ts-expect-error The project has no types for bun:test; `bun test` provides the module.
import { expect, test } from "bun:test";
import { tokenColor, tokenPieces } from "./token-color";

const CONSTANT = "var(--shiki-token-constant)";
const KEYWORD = "var(--shiki-token-keyword)";
const PLAIN = "var(--shiki-foreground)";
const PUNCTUATION = "var(--shiki-token-punctuation)";

test("a declared name is plain text; numbers and literals keep their colour", () => {
  expect(tokenColor(" retry", CONSTANT)).toBeUndefined();
  for (const text of ["3", "0xff", "true", "None", "null"]) expect(tokenColor(text, CONSTANT)).toBe(CONSTANT);
});

test("brackets and operators are punctuation; words, strings and comments are not", () => {
  expect(tokenColor(" {};", PLAIN)).toBe(PUNCTUATION);
  expect(tokenColor(" =", KEYWORD)).toBe(PUNCTUATION);
  expect(tokenColor("const", KEYWORD)).toBe(KEYWORD);
  expect(tokenColor("a + b", PLAIN)).toBe(PLAIN);
  expect(tokenColor("//", "var(--shiki-token-comment)")).toBe("var(--shiki-token-comment)");
});

test("punctuation joined to a plain name is split out", () => {
  expect(tokenPieces(" { attempts", PLAIN)).toEqual([[1, PLAIN], [1, PUNCTUATION], [9, PLAIN]]);
  expect(tokenPieces("a.b", CONSTANT)).toEqual([[3, CONSTANT]]);
});
