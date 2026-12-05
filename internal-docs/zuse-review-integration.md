# Zuse Review integration

## Product flow

Review lives in the pull request pane, under Checks (web
`apps/web-solid/src/features/reviews/PullRequestReview.tsx`, desktop
`crates/ui/src/code_reviews.rs`; keep them in step). There is no separate route.

1. The section shows one status line ("Not reviewed yet", "Reviewing the latest
   changes", "2 issues found · posted to GitHub", "New commits since the last review").
2. **Review** runs on the device that owns the PR pane. The chevron opens a menu to pick
   the subscription account (Codex or Claude), open the posted review, or cancel.
3. While running, a small log shows the reviewer's latest steps ("Reading src/x.rs",
   "Double-checking: …").
4. When it finishes, the reviewer posts a **GitHub pull request review** (summary plus
   one inline comment per Medium-or-worse finding) and a **`Zuse Review` commit status**.
   The pane reloads the PR, so the comments appear in Feedback (with Add to chat) and the
   status in Checks.
5. The section then shows the summary's headline, "N open" and one row per finding
   (severity, title, file and lines). Clicking a row opens the Code/Files tab at that
   line with the flagged lines highlighted; the PR's review comments show inline under
   their lines (web and desktop). On web the Files tab renders the patch with
   `@pierre/diffs` (`apps/web-solid/src/features/workspace/PatchDiff.tsx`): unified,
   wrapped, syntax highlighted, threads as line annotations, and the finding's range
   selected in the warning colour. The library loads on first use and falls back to the
   plain `DiffView` if it fails to load.

Findings come from the run's local report (GetCodeReview). Whether one is resolved comes
from the PR's GitHub review threads, matched by the `<!-- zuse-finding:<id> -->` marker
in each inline comment. Triage happens on GitHub (resolve or reply).

## Process and account boundary

The AGPL Zuse application does not link the proprietary review crates. The engine runs
the separately installed `zuse-review` binary (0.3.0+): `ZUSE_REVIEW_EXECUTABLE`, then
`$HOME/.cargo/bin/zuse-review`, then PATH. The setup probe disables the button when it is
missing.

The engine runs `zuse-review pr <url> --post --format json --account-home <profile>`.
Saved accounts resolve through Zuse's account authority into the same isolated provider
homes chats use; requests carry account IDs, never paths or credentials. Only
subscription backends are accepted. The reviewer publishes with the device's `gh` login
(the person's GitHub identity). Model-runtime children never receive GitHub tokens.

Progress contract on the reviewer's stderr, one event per line:

- `review-stage: fetching|reviewing|verifying|posting`
- `review-step: <short text>` (single line, at most 200 chars, never source code)
- `review-posted: https://github.com/...` (only github.com URLs are accepted)
- `error: <message>` (shown when the run fails)

A review is complete when every candidate finding was either verified or dropped.
Findings the verifier couldn't back with quotes from the source are dropped, not fatal;
near-miss quotes (indentation, a few lines off) are re-anchored to the exact source.
Files left out (too large, binary) are listed in the posted summary and don't block it.

Exit 0: complete and posted. Exit 2: incomplete, nothing posted. Other exits with a
complete report mean the review finished but posting failed; the run is Complete with
an error explaining why.

Device RPC: GetCodeReviewSetup, StartCodeReview, ListCodeReviews, GetCodeReview,
CancelCodeReview. Start takes a client UUID, so a retried start never runs twice. One
run executes at a time (up to eight queued); the 60 newest runs are kept and older
finished ones are pruned. Run metadata and the report JSON live under the engine's
`code-reviews` directory, owner-only.

## Not yet

Automatic reviews on push through the existing Zuse GitHub App (webhook, hosted
runner, App-authored comments), per-repo on/off settings, and reconciling comments
across review rounds. Until then reviews post as the person who clicked Review.

## Verification

- `cargo test -p zuse-engine code_reviews`: progress parsing, posting, publish failure,
  idempotent start, cancellation and restart recovery.
- `cargo test -p zuse-ui --lib code_reviews`: status line, finding rows, resolved marker.
- `cargo test -p zuse-ui --lib review_threads_sit_under`: inline threads in the PR diff.
- Desktop screenshots: `crates/ui/examples/zuse-review-fixture.rs` (real engine seeded with a
  finished run, real PR through `gh`).
- `bun test src/features/reviews`, `bun run typecheck`.
- `bun e2e/reviews.mjs` (`ZUSE_SHOTS=/path` for screenshots): real PR pane with fixture
  RPC; run, live log, account pick, posted review appearing in Feedback and Checks,
  reconnect, stale head, PR isolation, cancel and missing runner, then the finding opening
  the Files tab with its thread inline, lines 2-3 selected and long lines wrapped.
