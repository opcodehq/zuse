import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import type { IssuePriority, IssueStatus, ZapperIssue } from "@/core/zapper-types";
import { overviewIssues, threadDot } from "./issues-model";
import type { ZapperWorker } from "@/core/zapper-types";

const issue = (number: number, status: IssueStatus, priority: IssuePriority = "normal"): ZapperIssue => ({
  id: `issue-${number}`, number, createdAt: 0, updatedAt: 0, threads: [], pullRequests: [], activity: [],
  details: { title: `Issue ${number}`, description: "", status, priority, assigned: false, dueDate: null, labels: [], relations: [] },
});

describe("Zapper overview issues", () => {
  test("lists needs-you issues first among open issues and counts them", () => {
    const open = overviewIssues([
      issue(1, "todo", "urgent"),
      issue(2, "inProgress"),
      issue(3, "done"),
      issue(4, "needsYou", "low"),
      issue(5, "canceled"),
      issue(6, "needsYou", "high"),
    ]);
    assert.deepEqual(open.map(i => i.id), ["issue-6", "issue-4", "issue-2", "issue-1"]);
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
  const worker = (queuePosition?: number): ZapperWorker => ({ chatId: "c", deviceId: "d", spaceId: "s", objective: "o", followups: 0, queuePosition });

  test("each linked thread's mark follows the queue, then its session", () => {
    assert.equal(threadDot(worker(1), "working"), "queued");
    assert.equal(threadDot(worker(), "working"), "working");
    assert.equal(threadDot(worker(), "awaitingInput"), "needsYou");
    assert.equal(threadDot(worker(), "errored"), "needsYou");
    assert.equal(threadDot(worker(), "idle"), "done");
    // A thread that left the Zapper has finished.
    assert.equal(threadDot(undefined, undefined), "done");
  });

  test("the issue page has no floating Threads chip", () => {
    const source = (file: string) => readFileSync(new URL(file, import.meta.url), "utf8");
    assert.ok(!source("./Issues.tsx").includes("ThreadsControl"));
    assert.ok(!source("./Conversation.tsx").includes("zp-threads-button"));
    assert.ok(!source("./conversation.css").includes(".zp-threads-"));
    assert.ok(source("./Issues.tsx").includes("<ThreadDotMark"));
  });
});
