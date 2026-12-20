# Lost in-flight work: a session restart stops every agent mid-task

A single coordinating session runs many helper agents, background builds and
waiters on one shared sandbox. When that session ends, they all stop at once.
Work that was never committed and pushed exists only on one sandbox disk,
waiters and builds are gone, and nobody remembers what each agent was doing.

## Symptom (what the user saw)

- The owner came back and found nothing finished. Several fixes they had been
  told were "in progress" were not on any branch or PR.
- Background chains that were meant to run on their own (merge, then deploy,
  then release) had stopped partway, with no report saying so.
- Agents that were restarted redid work, or did it in a different way, because
  their earlier findings were only in a conversation that no longer existed.

## Occurrences

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-11-22 | #290, re-landed in #304 | A helper was still pushing when the PR was squash-merged. Its last commit landed 25 minutes later on a merged branch and never shipped. A different trigger, but the same failure: work that existed only in one helper's hands. | Memory rule `merge-only-finished-prs`: check the PR head equals the helper's HEAD before merging. |
| 2026-12-10 | sandbox disk hit 0 MB | Concurrent Rust builds filled the shared disk, and builds and agents failed together. | Memory rule `sandbox-disk-discipline`: at most 2 Rust builders, `df` check first. |
| 2026-12-17, about 04:00Z | session restart | The coordinating session ended. Every helper and background build stopped at once, including this ledger's build waiter (killed with exit 137). Four helpers had finished code but nothing committed at about 03:45Z: the waiting-for-input fix (`swarajbachu/waiting-is-not-working`), the cloud Intern kickoff (`swarajbachu/intern-kickoff-on-start`), deleted-Intern cleanup (`swarajbachu/deleted-intern-closes-everywhere`) and the Slack sender fix (`swarajbachu/slack-sender-org-access`). The ledger itself had 11 uncommitted files. | The worktrees under `/run/vercel/share` survived, so the resumed session committed them. Nothing was pushed until then, so a lost sandbox would have lost all of it. New rules: commit early, and wrap every cargo call in `/run/vercel/share/cargo-slot.sh`. |

## Root causes

1. **Uncommitted work is a single point of failure.** Helpers were told not to
   commit until the end. That keeps history tidy, but until the commit the only
   copy is one working tree on one disk, with its meaning held in one
   conversation.
2. **Background work is tied to the session.** Waiters, builds and helper
   agents are child processes of the coordinating session. They do not survive
   it, and nothing records what was running.
3. **The shared machine is oversubscribed.** Several sessions each ran their
   own builders. Memory and disk ran out, which makes kills and restarts more
   likely and slower to recover from. Before 2026-12-17 the two-builder limit was
   a convention, not a lock.
4. **State lives in chat, not in the repository.** Findings, plans and "what is
   left" were in agent reports rather than in committed files. A restart loses
   the reports even when the code survives.

## Fixes that worked / fixes that didn't

Worked:

- **Worktrees on the persistent share** (`/run/vercel/share/<name>`) instead of
  `/tmp`. They survived the restart.
- **A machine-wide build lock.** `/run/vercel/share/cargo-slot.sh` holds one of
  two `flock` slots, so no more than two Rust builds run at once, whoever starts them.
- **Committing and pushing a work-in-progress branch first, then continuing.**
  This was the first action of the resumed ledger session.

Didn't:

- **"At most two builders" as a written convention.** Six or seven cargo
  processes ran at once on 2026-12-17 regardless.
- **"Commit at the end" helper briefs.** They are correct for history but wrong
  for durability. A squash merge makes intermediate commits free, so there is
  nothing to lose by committing often.

## Invariants

| ID | Invariant | Enforced by | Status |
|---|---|---|---|
| WORK-1 | Every Rust build on the shared sandbox goes through the two-slot lock. | `/run/vercel/share/cargo-slot.sh` (machine-level; not in the repository) | MISSING (convention plus lock script; no check that callers use it) |
| WORK-2 | A helper commits and pushes its branch as soon as it has a coherent change, and again at least every 30 minutes of work. It never holds a finished change uncommitted. | MISSING (process). Spec: `scripts/unsaved_work.sh` (added here) lists every worktree of the repository with uncommitted changes or commits not on its upstream. A coordinator runs it before ending a session and after a restart; a non-empty list is work at risk. | ADDED (detection only) |
| WORK-3 | A coordinator's plan and each helper's findings are written to a committed file (or a PR body), not only to chat. | MISSING (process). Review rule: a PR that ends a multi-agent task links its brief or ledger entry. | MISSING |
| WORK-4 | Background chains (merge, deploy, release) record each finished step where a resumed session can read it, and resume from the last finished step. | MISSING (process). See memory `unattended-release-chain`. | MISSING |

## Before you start long or parallel work on the shared sandbox, read this

1. Create worktrees under `/run/vercel/share`, never `/tmp`.
2. Wrap every cargo command: `/run/vercel/share/cargo-slot.sh cargo …`. Run
   `df -h /run/vercel/share` first.
3. Commit and push as soon as the change compiles or the document has its
   shape. Squash merge removes the noise later.
4. Tell helpers to commit and push early, in the brief.
5. Before ending a session, and right after a restart, run
   `scripts/unsaved_work.sh`. Commit and push anything it lists, or write down
   why not.
6. Keep findings in files: ledger entries, PR bodies, `internal-docs`.

## Related

- [wrong-merge-base.md](wrong-merge-base.md): #290, work lost to a merge that happened too early.
- [verification-gaps.md](verification-gaps.md): restarts make "verified" claims from a previous session unverifiable.
