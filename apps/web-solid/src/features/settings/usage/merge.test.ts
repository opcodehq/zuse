import assert from "node:assert/strict";
import { test } from "node:test";
import type { AgentAccount } from "../data";
import { mergeAccounts, mergeOverviews, mergeSessions } from "./merge";
import type { Overview, UsageGroup } from "./state";

const group = (key: string, label: string, tokens: number, costUsd: number | null): UsageGroup => ({
  key, label, startedAt: null, endedAt: null, sourceIds: ["codex"],
  inputTokens: tokens, outputTokens: 0, cacheReadTokens: 0, cacheCreationTokens: 0, reasoningTokens: 0,
  costUsd, costStatus: costUsd === null ? "unknown" : "known", recordCount: 1, possibleDuplicateCount: 0,
});
const report = (summary: UsageGroup, groups: UsageGroup[], byProject: UsageGroup[], generatedAt: string): Overview => ({
  bucket: "daily", generatedAt, summary, sessionCount: 2, previousSummary: null, previousSessionCount: null, groups,
  bySource: [], byModel: [], byProject, previousBySource: [], previousByModel: [], previousByProject: [], sources: [],
});

test("computers add up by day and project", () => {
  const laptop = report(group("", "", 12, 3), [group("2026-12-02", "", 5, 1), group("2026-12-03", "", 7, 2)],
    [group("/home/a/zuse", "zuse", 6, 1), group("/home/a/web", "web", 3, null), group("/home/a/old/web", "web", 3, null)], "2026-12-03T10:00:00Z");
  const studio = report(group("", "", 11, null), [group("2026-12-01", "", 1, null), group("2026-12-03", "", 10, 4)],
    [group("/Users/a/zuse", "zuse", 8, 3), group("/Users/a/web", "web", 3, null)], "2026-12-03T09:00:00Z");
  const all = mergeOverviews([{ id: "laptop", report: laptop }, { id: "studio", report: studio }])!;
  assert.deepEqual(all.groups.map((day) => [day.key, day.inputTokens]), [["2026-12-01", 1], ["2026-12-02", 5], ["2026-12-03", 17]]);
  assert.deepEqual([all.summary.inputTokens, all.summary.costUsd, all.summary.costStatus], [23, 3, "partial"]);
  assert.equal(all.generatedAt, "2026-12-03T09:00:00Z");
  assert.equal(all.previousSummary, null);
  // One "zuse"; "web" names two folders on the laptop, so none are joined.
  assert.deepEqual(all.byProject.filter((p) => p.label === "zuse").map((p) => p.inputTokens), [14]);
  assert.equal(all.byProject.filter((p) => p.label === "web").length, 3);
  assert.equal(mergeOverviews([{ id: "laptop", report: laptop }]), laptop);
  assert.equal(mergeOverviews([]), null);
});

test("sessions of several computers are one sorted list", () => {
  const rows = (counts: number[]) => ({ rows: counts.map((n) => group(`s${n}`, `s${n}`, n, null)), total: counts.length, next: null });
  const both = [{ label: "Laptop", sessions: rows([90, 70, 50, 30, 10, 8, 6]) }, { label: "Studio", sessions: rows([80, 60, 40, 20, 9]) }];
  const first = mergeSessions(both, "tokens", 0);
  assert.deepEqual([first.total, first.nextOffset], [12, 10]);
  assert.deepEqual(first.rows.slice(0, 2).map((row) => row.label), ["Laptop · s90", "Studio · s80"]);
  const last = mergeSessions(both, "tokens", 10);
  assert.deepEqual([last.rows.length, last.nextOffset], [2, null]);
  assert.equal(mergeSessions(both, "last-active", 0).rows[0]!.key, "s10");
  assert.equal(mergeSessions(both.slice(0, 1), "tokens", 0).rows[0]!.label, "s90");
});

test("an account on two computers is listed once with its newest limits", () => {
  const account = (id: string, email: string, active: boolean, usageFetchedAt: number): AgentAccount => ({ id, harness: "codex", email, active, usageFetchedAt, usageWindows: [{ label: "Weekly", usedFraction: 0.5 } as never] });
  const merged = mergeAccounts([
    { accounts: [account("a", "me@example.com", true, 1)], warnings: [] },
    { accounts: [account("b", "Me@example.com", false, 2), account("c", "work@example.com", true, 2)], warnings: [] },
  ]);
  assert.deepEqual(merged.accounts.map((a) => [a.id, a.active]), [["b", true], ["c", true]]);
  assert.deepEqual(mergeAccounts([{ accounts: [account("d", "x@example.com", false, 1)], warnings: [] }]).accounts, []);
});
