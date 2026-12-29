import assert from "node:assert/strict";
import { test } from "node:test";
import type { AgentAccount } from "../data";
import { mergeAccounts, mergeOverviews, mergeSessions } from "./merge";
import { parsePrice, priceChoices } from "./custom-prices";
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

test("prices people set are kept together and show up as choices", () => {
  const model = (key: string, tokens: number, cost: number | null) => group(key, key, tokens, cost);
  const base = report(group("", "", 1, null), [], [], "2026-12-03T10:00:00Z");
  const laptop = { ...base, byModel: [model("small", 1, null), model("priced", 9, 2), model("big", 5, null), model("known", 3, 1)], customPrices: { priced: { kind: "rates", input: 1, output: 2 } as const } };
  const studio = { ...base, customPrices: { priced: { kind: "rates", input: 7, output: 7 } as const, gone: { kind: "sameAs", model: "known" } as const } };
  const both = mergeOverviews([{ id: "laptop", report: laptop }, { id: "studio", report: studio }, { id: "old", report: base }])!;
  assert.deepEqual(both.customPrices, { priced: laptop.customPrices.priced, gone: studio.customPrices.gone });
  const choices = priceChoices(both);
  assert.deepEqual(choices.models.map(({ model, price }) => [model, price?.kind]), [["big", undefined], ["small", undefined], ["gone", "sameAs"], ["priced", "rates"]]);
  assert.deepEqual(choices.known, ["priced", "known"]);
  assert.equal(mergeOverviews([{ id: "a", report: base }, { id: "b", report: base }])!.customPrices, null);
});

test("prices are read the way people type them", () => {
  for (const [text, price] of [["3", 3], [" $0.25 ", 0.25], ["1,5", 1.5], ["0", 0], [".5", 0.5]] as const) assert.equal(parsePrice(text), price, text);
  for (const text of ["", "-1", "free", "1e3", "NaN", "1,000.50", "$"]) assert.equal(parsePrice(text), null, text);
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
