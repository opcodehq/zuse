import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { findReferences, referenceCatalog, type ReferenceSources } from "./references";

const sources: ReferenceSources = {
  issues: [{ id: "i12", number: 12, title: "Inline references", status: "needsYou" }, { id: "i3", number: 3, title: "Old work", status: "done" }],
  pullRequests: [
    { url: "https://github.com/opcodehq/zuse/pull/378", title: "Pricing" },
    { url: "https://github.com/opcodehq/zuse/pull/378/", title: "", state: "merged" },
    { url: "https://github.com/opcodehq/zuse/pull/12", title: "Draft", state: "open", draft: true },
    { url: "javascript:alert(1)", title: "Unsafe", state: "open" },
  ],
  threads: [{ id: "chat-7f3a", title: "Fix billing" }, { id: "chat-untitled" }],
  agents: [{ ref: "chat-7f3a--sub--verify", title: "Verify", status: "running" }],
};
const catalog = referenceCatalog(sources);
const labels = (text: string, from = catalog) => findReferences(text, from).map(match => text.slice(match.start, match.end));

describe("referenceCatalog", () => {
  test("unknown codes and unsafe URLs stay plain", () => {
    assert.deepEqual(labels("ZAP-999, zuse#1, other/zuse#378, Subagent 1, chat-unknown"), []);
    assert.equal([...catalog.index.values()].some(ref => ref.target.startsWith("javascript:")), false);
  });
});
