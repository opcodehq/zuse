import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import type { IssuePriority, IssueStatus, ZapperDecision, ZapperIssue } from "@/core/zapper-types";
import { overviewFiles, overviewIssues, overviewNeedsYou, overviewThreadShown, toggleSection } from "./issues-model";
import type { ThreadMark } from "./thread-model";

const issue = (number: number, status: IssueStatus, priority: IssuePriority = "normal"): ZapperIssue => ({
  id: `issue-${number}`, number, createdAt: 0, updatedAt: 0, threads: [], pullRequests: [], activity: [],
  details: { title: `Issue ${number}`, description: "", status, priority, assigned: false, dueDate: null, labels: [], relations: [] },
});

const zapper = (issues: ZapperIssue[], decisions: ZapperDecision[] = []) => ({ issues, decisions });
const decision = (id: string, answer: string | null = null): ZapperDecision => ({ id, workerChatId: null, question: `${id}?`, answer });

describe("Zapper overview sections", () => {
  test("Open issues leaves needs-you issues to their own section", () => {
    const open = overviewIssues([
      issue(1, "todo", "urgent"),
      issue(2, "inProgress"),
      issue(3, "done"),
      issue(4, "needsYou", "low"),
      issue(5, "canceled"),
      issue(6, "needsYou", "high"),
    ]);
    assert.deepEqual(open.map(i => i.id), ["issue-2", "issue-1"]);
  });

  test("Needs you lists waiting issues, most urgent first, then open decisions", () => {
    const rows = overviewNeedsYou(zapper(
      [issue(1, "todo"), issue(4, "needsYou", "low"), issue(6, "needsYou", "urgent")],
      [decision("ship"), decision("answered", "yes")],
    ));
    assert.deepEqual(rows.map(r => (r.kind === "issue" ? r.issue.id : `decision:${r.decision.id}`)), ["issue-6", "issue-4", "decision:ship"]);
  });

  test("Needs you is empty, so hidden, when nothing waits", () => {
    assert.deepEqual(overviewNeedsYou(zapper([issue(1, "inProgress")], [decision("answered", "yes")])), []);
  });

  test("Threads shows only working, needs-you, queued and failed threads", () => {
    const marks: ThreadMark[] = ["working", "needsYou", "queued", "failed", "done", "notStarted"];
    assert.deepEqual(marks.filter(overviewThreadShown), ["working", "needsYou", "queued", "failed"]);
  });

  test("sections fold one at a time", () => {
    let folded = toggleSection([], "Needs you");
    assert.deepEqual(folded, ["Needs you"]);
    folded = toggleSection(folded, "Threads");
    folded = toggleSection(folded, "Needs you");
    assert.deepEqual(folded, ["Threads"]);
  });

  test("Drive lists the latest non-empty files, skipping the untouched instructions", () => {
    const files = overviewFiles([
      { path: "INSTRUCTIONS.md", version: 1, content: "# Start" },
      { path: "NOTES.md", version: 1, content: "old" },
      { path: "NOTES.md", version: 2, content: "# Notes" },
      { path: "EMPTY.md", version: 1, content: "  " },
      { path: "GONE.md", version: 2, content: "x", deleted: true },
    ]);
    assert.deepEqual(files.map(f => [f.path, f.version]), [["NOTES.md", 2]]);
  });

  test("the Overview has no separate decision list above its sections", () => {
    const page = readFileSync(new URL("./Page.tsx", import.meta.url), "utf8");
    assert.ok(!page.includes("zp-decisions"));
    assert.ok(page.includes("<OverviewSections"));
    const sections = readFileSync(new URL("./OverviewSections.tsx", import.meta.url), "utf8");
    assert.ok(sections.includes("<ThreadMarkIcon"));
    assert.ok(sections.includes("workerLabel("));
  });
});

describe("issue status colours", () => {
  const STATUSES: IssueStatus[] = ["backlog", "todo", "inProgress", "needsYou", "blocked", "inReview", "done", "canceled"];
  const token = (status: string) => `--issue-${status.replace(/[A-Z]/g, c => `-${c.toLowerCase()}`)}`;
  const css = readFileSync(new URL("../../ui/tokens.css", import.meta.url), "utf8");
  const icon = readFileSync(new URL("../../ui/status-icon.css", import.meta.url), "utf8");
  const block = (selector: string) => {
    const start = css.indexOf(selector);
    return css.slice(start, css.indexOf("}", start));
  };

  test("every status glyph uses its own token", () => {
    for (const status of STATUSES) assert.ok(icon.includes(`[data-status="${status}"] { color: var(${token(status)}); }`), status);
  });

  for (const [theme, selector] of [["dark", ':root, [data-theme="dark"]'], ["light", '[data-theme="light"] {']] as const) {
    test(`the 8 colours are pairwise distinct in the ${theme} theme`, () => {
      const body = block(selector);
      const colours = STATUSES.map(status => {
        const match = body.match(new RegExp(`${token(status)}:\\s*(#[0-9a-f]{6});`, "i"));
        const colour = match?.[1];
        assert.ok(colour, `${theme} ${token(status)}`);
        return colour.toLowerCase();
      });
      assert.equal(new Set(colours).size, STATUSES.length, colours.join(" "));
    });
  }
});

describe("issue page threads", () => {
  test("the issue page has no floating Threads chip", () => {
    const source = (file: string) => readFileSync(new URL(file, import.meta.url), "utf8");
    assert.ok(!source("./Issues.tsx").includes("ThreadsControl"));
    assert.ok(!source("./Conversation.tsx").includes("zp-threads-button"));
    assert.ok(!source("./conversation.css").includes(".zp-threads-"));
    assert.ok(source("./Issues.tsx").includes("<ThreadMarkIcon"));
  });
});
