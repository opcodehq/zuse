import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { linkedPrRows, sumPrCounts } from "./linked-prs";
import type { OwnedPullRequest } from "./types";

const pr = (number: number, chat = "one", workspaceId?: string): OwnedPullRequest => ({
  chatKey: `chat:${chat}`, repository: "org/repo", number,
  url: `https://github.com/org/repo/pull/${number}`, title: `PR ${number}`,
  state: "open", claimedBy: "created", claimedAt: number, workspaceId,
});

describe("linked PRs", () => {
  test("keeps multiple PRs and excludes other chats and cloud workspaces", () => {
    assert.deepEqual(linkedPrRows([pr(1), pr(2), pr(3, "two"), pr(4, "one", "cloud")], null, "one").map(pr => pr.number), [1, 2]);
  });
  test("cloud workspaces have their own PR list across session tabs", () => {
    assert.deepEqual(linkedPrRows([pr(1), pr(2, "one", "cloud"), pr(3, "two", "cloud"), pr(4, "one", "other")], null, "one", "cloud").map(pr => pr.number), [2, 3]);
  });
  test("branch discovery does not duplicate a linked PR", () => {
    const branch = { provider: "github", ...pr(1), baseRef: "main", headRef: "feature" };
    assert.equal(linkedPrRows([pr(1), pr(1)], branch, "one").length, 1);
    assert.equal(linkedPrRows([], branch, "one").length, 1);
  });
  test("counts the PR's 900 lines regardless of checkout changes", () => {
    assert.deepEqual(sumPrCounts([pr(1)], { [pr(1).url]: { additions: 800, deletions: 100 } }), { additions: 800, deletions: 100 });
  });
  test("sums every PR and waits for missing metadata", () => {
    const metadata = { [pr(1).url]: { additions: 800, deletions: 100 }, [pr(2).url]: { additions: 50, deletions: 20 } };
    assert.deepEqual(sumPrCounts([pr(1), pr(2)], metadata), { additions: 850, deletions: 120 });
    assert.deepEqual(sumPrCounts([pr(1), pr(3)], metadata), null);
    assert.deepEqual(sumPrCounts([], metadata), null);
  });
});
