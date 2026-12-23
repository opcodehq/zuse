import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { checksSummary, checksTone, checkTone, sortChecks } from "./feedback";
import type { ChangeRequestCheck } from "./types";

const check = (name: string, conclusion: string) => ({ name, status: "COMPLETED", conclusion }) as ChangeRequestCheck;

describe("checks", () => {
  test("a job that is allowed to fail neither passed nor failed", () => {
    const lint = check("lint", "NEUTRAL");
    const checks = [lint, check("docs", "SKIPPED"), check("build", "SUCCESS")];
    assert.equal(checkTone(lint), "neutral");
    assert.equal(checksSummary(checks), "1 passed, 1 neutral, 1 skipped");
    assert.deepEqual(sortChecks(checks).map((c) => c.name), ["build", "lint", "docs"]);
    assert.equal(checksTone(checks), "passed");
    assert.equal(checksTone([lint]), "neutral");
  });
});
