# Things merged to the wrong base

A PR shows "Merged" on GitHub, but its change never reached `main`. This happens either because it merged into a stacked base branch that had already landed, or because the merge took a branch head that was missing the last fix.

## Symptom (what the user saw)

- The owner tested a release or staging build that should have had a fix, and the bug was still there. The PR for the fix showed "Merged" and its description described the fix.
- 2026-11-22: the first cloud message still sat at the bottom of a new chat in 0.27.3. #290 said it "anchors like any send", and its screenshot came from a commit that never reached `main`.
- 2026-12-16: a cloud Zapper coordinator still failed with `Path is outside the checkout` when asked to list files in its repository. #1024 ("Zapper coordinators read the repositories they work on") showed as merged, but `main` did not contain it.
- Stacks merged one PR at a time hit conflicts that the squashes had created, and someone had to fix them by hand (#614 to #618).

## Occurrences

Dates are UTC, taken from `gh pr view <n> --json mergedAt,baseRefName`. To list every PR merged into a non-`main` base, run `gh pr list --state merged --limit 400 --json number,baseRefName,mergedAt | jq '.[]|select(.baseRefName!="main")'`. On 2026-12-17 that query returned 8 PRs. All 8 were checked with `scripts/check_stacked_base.py landed <n>`, and only #1024 was lost.

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-11-20 | #290 (`dd7246250`), fix commit `bcda1f73` | #290 was squash-merged at 10:45Z while its helper was still pushing. The last commit (first-message anchor, no working line after a finished turn) arrived about 25 minutes later and was orphaned on the merged branch. 0.27.3 (#295) shipped without it. | #304 (2026-11-22) restored `bcda1f73` and fixed the remaining anchor bugs. Memory rule: merge only after the helper is done and the PR head matches its HEAD. |
| 2026-12-06 | #614, #615, #616, #617, #618 | The handoff stack was squash-merged one PR at a time, between 10:46Z and 10:48Z. Each squash rewrote history under the next PR, which caused conflicts that had to be resolved by hand. | Owner: "you could have just merged it as stack?" Memory rule: merge a stack as a stack. |
| 2026-12-07 | #639 into #636's branch, #641 into #639's branch | Both merged one second after their base PRs. | Not lost. They merged without squashing, so the commits are on `main` (`79401c65f`, `60681136e`). This is the safe pattern. |
| 2026-12-07 to 2026-12-11 | #646, #678, #684, #687, #759 | Merged into stacked bases. | Not lost. #646, #678, #684 and #687 merged into their base while the base PR was still open, so the base's squash carried them (#592, #675, #683, #667). #759's merge commit `4140a3874` is on `main`. |
| 2026-12-16 | #1024 (`7e7c99b89`, not on `main`) | Stacked on #1017 (base `swarajbachu/cloud-zapper-repo-and-access`). #1017 squash-merged into `main` at 18:56Z. #1024 was squash-merged into the dead base branch at 20:27Z, together with #1025 and #1026, which targeted `main`. The coordinator's repository access never shipped. | Re-landed as #1030 (`429481111`, created 21:20Z, merged 21:32Z) by cherry-picking `7e7c99b89` onto `main`, then verified on staging. Guard added: `stacked-base.yml` (below). |

## Root causes

1. **The base branch stays alive after its PR merges.** `delete_branch_on_merge` is `false` on the repository (checked with `gh api repos/{owner}/{repo}` on 2026-12-17). If GitHub deleted the merged branch, it would retarget stacked PRs to `main` automatically. Because the branch survives, a child PR keeps a valid-looking base, and its Merge button stays green.
2. **The child's checks are stale at merge time.** CI ran on the child while its parent was still open. When the parent merged, nothing re-evaluated the child, so the merge looked as safe as before.
3. **Squash merges capture one moment.** A squash takes the branch head at the instant of the merge. Later pushes (#290) and later merges into the parent's branch (#1024) are silently orphaned. GitHub still shows the later PR as "Merged".
4. **Batch merging without checking the base.** #1024 was merged within 25 seconds of #1025 and #1026 (20:26:55Z to 20:27:19Z), in one batch. Nobody read its base column.
5. **Nothing checks that the change reached `main`.** After the merge, no step confirms that the merge commit is contained in `main`. The gap was found only when the owner retested the behaviour.

## Fixes that worked / fixes that didn't

Worked:
- **Re-landing on `main` with a fresh PR** (#304 for #290, #1030 for #1024). A cherry-pick of the orphaned commit is clean and quick. The fix only works once someone notices.
- **Merging stacks without squashing, bottom-up and quickly** (#636, #639, #641). The commits themselves reach `main`, so the order of merges does not matter.
- **Folding a child into a parent that is still open** (#646 into #592, #684 into #683). This is safe as long as the parent merges afterwards. The child's own PR is then not visible in `main`'s log, so the parent's PR body should list it.

Didn't work:
- **Squashing each PR of a stack in turn** (#614 to #618). It creates conflicts that are not real and wastes time, and if any child is merged into its old base afterwards, that child is lost.
- **Relying on GitHub's "Merged" badge.** It reports a merge into any base, so it says nothing about whether the change reached `main`.
- **Relying on the `main` ruleset.** The "Restrict main updates to organization admins" ruleset (id 29345940) only guards `main`. A merge into a stacked branch is not touched by it, and as of 2026-12-17 its enforcement is `disabled`. The ruleset that is active, `dont-push-main`, also guards `main` only.

## Invariants

| ID | Invariant | Enforced by | Status |
|---|---|---|---|
| BASE-1 | An open PR's base is `main` or a branch whose own PR is still open. A PR whose base PR has merged or closed is flagged before anyone merges it. | `.github/workflows/stacked-base.yml`, job `base-is-live`, which runs `scripts/check_stacked_base.py pr <n>` on opened, reopened, edited and synchronize. It is a red check, not a required one, so it does not block the Merge button. | ADDED |
| BASE-2 | When a PR merges, open PRs stacked on its branch are moved to the base it merged into, with a comment telling the author to rebase. | `.github/workflows/stacked-base.yml`, job `after-merge`, step "Retarget PRs stacked on the merged branch" (`check_stacked_base.py retarget <n>`). This removes the stale-check window of root cause 2. | ADDED |
| BASE-3 | A merge into a non-`main` base whose commit is not on `main`, and whose base PR merged before it, fails loudly and comments on the PR. | `.github/workflows/stacked-base.yml`, job `after-merge`, step "The merge reached main" (`check_stacked_base.py landed <n>`). The decision logic is covered by `scripts/test_check_stacked_base.py` (`test_reports_a_merge_that_landed_on_a_dead_base`, `test_a_merge_folded_into_a_parent_that_merged_later_is_fine`, `test_a_merge_commit_already_on_main_is_fine`). These tests run in `ci.yml` job `checks`, step "Script tests". | ADDED |
| BASE-4 | Merged branches are deleted, so GitHub retargets their stacked PRs itself. | Missing: a repository setting, Settings → General → "Automatically delete head branches" (`delete_branch_on_merge`, currently `false`). This is the owner's decision. Assertion: `gh api repos/{owner}/{repo} --jq .delete_branch_on_merge` returns `true`. It would have caught #1024, because the base would have been deleted at 18:56Z and #1024 retargeted to `main`. | MISSING |
| BASE-5 | The merged head is the helper's final head. Nothing is pushed to a PR after it merges. | Missing. Process: merge with `gh pr merge <n> --squash --match-head-commit $(git -C <helper worktree> rev-parse HEAD)`. GitHub refuses the merge if the head moved. Detector spec: a workflow on `push` to non-`main` branches that looks up `gh pr list --head <branch> --state merged`. If a merged PR exists, it comments "pushed after merge: these commits are orphaned, open a new PR" and fails. It would have caught `bcda1f73` (#290). | MISSING |
| BASE-6 | A stack is merged as a stack. Either squash the top PR into `main` and close the lower PRs as included, or merge bottom-up without squashing. Never squash each PR in turn. | Process rule (memory `merge-stacks-as-stack`). BASE-2 limits the damage, because after each squash the next PR is retargeted with a rebase note instead of silently keeping a dead base. | MISSING |
| BASE-7 | Every PR in a batch merge is checked for its base before merging. | `scripts/check_stacked_base.py pr <n>`, run by hand or by an agent before each `gh pr merge`. It exits 1 on a dead base. Tried on 2026-12-17: `pr 1024` exits 1 and names #1017. | ADDED |

How to run the guard locally (read-only modes):

```sh
python3 scripts/check_stacked_base.py pr 1024       # WRONG BASE ... #1017 merged at 2026-12-16T18:56:17Z (exit 1)
python3 scripts/check_stacked_base.py landed 1024   # did NOT reach main (exit 1)
python3 scripts/check_stacked_base.py landed 684    # folded into #683, which merged afterwards (exit 0)
cd scripts && python3 -m unittest test_check_stacked_base
```

`retarget` edits PRs. Run it only from the workflow or on purpose.

## Before you touch merging, stacks or release tags, read this

- [ ] Read the base column before every merge: `gh pr view <n> --json baseRefName`. Anything other than `main` needs a reason.
- [ ] For a non-`main` base, run `python3 scripts/check_stacked_base.py pr <n>`. If it fails, retarget (`gh pr edit <n> --base main`), rebase onto `main`, let CI run, and only then merge.
- [ ] When merging a stack, pick one shape: squash the top PR into `main` and close the rest as included, or merge bottom-up without squashing. Never squash each PR in turn.
- [ ] Before merging a PR a helper worked on, confirm the helper has reported done. Merge with `--match-head-commit <helper HEAD>`. Any further fix goes in a new PR.
- [ ] After a batch merge, confirm each change is on `main`: `git merge-base --is-ancestor <merge sha> origin/main`, or `check_stacked_base.py landed <n>`.
- [ ] If the `stacked-base` workflow comments "did NOT reach main", re-land right away with a cherry-pick PR against `main`, as #1030 did. Do not tag a release until the re-land is merged.
- [ ] Merge only when the owner explicitly says so, and never with `--admin` (memory `main-admin-ruleset`, `release-only-when-asked`).
- [ ] A fix being on `main` still is not verification. Drive the flow in the real app (see verification-gaps.md).

## Related

- [verification-gaps.md](verification-gaps.md): a lost merge is found only by using the real app.
- [cloud-zapper-parity.md](cloud-zapper-parity.md): #1024 and #1030 were part of the cloud Zapper fixes.
- [version-skew.md](version-skew.md)
- [updates.md](updates.md)
- [startup-speed.md](startup-speed.md)
