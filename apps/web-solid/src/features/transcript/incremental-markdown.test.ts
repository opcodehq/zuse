import { describe, test } from "node:test";
import assert from "node:assert/strict";
import type { Tokens } from "marked";
import { IncrementalMarkdown } from "./incremental-markdown";

/** The inline token types of each paragraph. */
const inline = (doc: IncrementalMarkdown, text: string) => doc.update(text).map((block) => (block.token as Tokens.Paragraph).tokens.map((token) => token.type));

describe("IncrementalMarkdown line breaks", () => {
  test("a single line break stays a space by default", () => {
    assert.deepEqual(inline(new IncrementalMarkdown(), "one\ntwo"), [["text"]]);
  });

  test("a single line break becomes a break for typed text", () => {
    assert.deepEqual(inline(new IncrementalMarkdown(true), "one\ntwo"), [["text", "br", "text"]]);
  });

  test("a blank line still starts a new paragraph", () => {
    assert.deepEqual(inline(new IncrementalMarkdown(true), "one\n\ntwo"), [["text"], ["text"]]);
  });
});
