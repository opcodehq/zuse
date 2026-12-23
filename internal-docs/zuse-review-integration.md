# Zuse Review integration

## Product flow

Review lives in the pull request pane, under Checks (web
`apps/web-solid/src/features/reviews/PullRequestReview.tsx`, desktop
`crates/ui/src/code_reviews.rs`). There is no separate route. Both clients only render: the
engine decides what a finding is (see "Findings" below).

1. The section shows one status line ("Not reviewed yet", "Reviewing the latest
   changes", "2 issues found · posted to GitHub", "New commits since the last review").
2. **Review** runs on the device that owns the PR pane. The chevron opens a menu to pick
   the subscription account (Codex or Claude), open the posted review, or cancel.
3. While running, a small log shows the reviewer's latest steps ("Reading src/x.rs",
   "Double-checking: …").
4. When it finishes, the **Zuse GitHub App** posts a **pull request review** (summary plus
   one inline comment per Medium-or-worse finding) and a **`Zuse Review` check run** on the
   reviewed commit. The pane reloads the PR, so the comments appear in Feedback (with Add
   to chat) and the check in Checks.
5. The section then shows the summary's headline, "N open" and one row per finding
   (severity, title, file and lines). Low findings are listed as "not posted": they have
   no GitHub thread, so they aren't counted in "N open" and never hold back "All
   resolved". Clicking a row opens the Code/Files tab at that
   line with the flagged lines highlighted; the PR's review comments show inline under
   their lines (web and desktop). On web the Files tab renders the patch with
   `@pierre/diffs` (`apps/web-solid/src/features/workspace/PatchDiff.tsx`): unified,
   wrapped, syntax highlighted, threads as line annotations, and the finding's range
   selected in the warning colour. The library loads on first use and falls back to the
   plain `DiffView` if it fails to load.

## Automatic review

`crates/engine/src/pr_watch/auto_review.rs` decides on the pull request watch's own
observations (`review_step`, once per watch poll), so it adds no polling. Everything is off
until turned on in Settings → Pull requests.

- **Which pull requests:** the ones a watch follows. One a chat opens is reviewed as it is;
  any other (already open when the setting was turned on, or linked by hand) from its next
  push. The first head seen for those is recorded as already dealt with.
- **When:** the head isn't the one last reviewed or started, the pull request is open and not
  a draft, and the chat isn't in a turn (a turn often pushes more than once). A review
  someone started by hand counts for its commit.
- **Bounds:** one automatic review per head commit, one active review per pull request (this
  also holds for reviews started by hand), three automatic reviews active on the device, six
  starts per repository an hour. Over a bound, the pull request waits and says so.
- **Skipped, with a reason:** the reviewer isn't installed, or the chosen account isn't signed
  in to a plan. API-key accounts never run reviews. Checked again as the watch polls (a result
  is trusted for a minute), so installing or signing in is enough to continue.
- **Failures:** a review that fails or is cancelled is not retried for that commit; the next
  push, or Review, starts one.

With **Fix what the review finds** on, a finished review's open findings (posted, thread not
resolved) go to the chat that opened the pull request, as the same kind of follow-up failing
checks get, with the same rules (normal push only, untrusted data quoted). Only that chat, and
only while its auto-fix switch is on for the pull request; reviewing someone else's pull request
never starts a turn. The chat must also be idle, writable, and its checkout on the reviewed
commit. These are checked before the report or GitHub is read. Each review is handed over once. The next push is reviewed again; after
three rounds with findings still open it stops for a person. A clear review, or one started by
hand, starts the count again. If the chat finishes without pushing, that is shown and nothing
more happens until a push.

Comments posted by a review this computer ran never reach a chat as ordinary feedback, through
the watch or cloud events, whether this is on or off. So off means off, and the round limit
holds. They are recognized by the run's record (`reviewKey`, `postedFindings`); a review run on
another computer is feedback like any reviewer's.

Something that can't proceed (`Waiting` or `Skipped`, or a failed read) is looked at again after
a minute, doubling to five. A push, a finished turn or review, or a changed setting ends that
wait. On a pull request linked in the cloud, a failed read never shows as an error on the watch
or turns it off, since its checks arrive by webhook.

State is in the `pr_reviews` table of `pr-watches.sqlite`, saved before anything starts, so a
restart never repeats a review or a hand-over.

**Settings** (`ReviewSettings`, `crates/protocol/src/pull_request_settings.rs`) live with that
state in the engine, so web and desktop show the same ones: both switches, the account and
model, and per repository `autoReview` / `fixReviewFindings` that are on, off, or absent to
follow the default.

**In the pane** the status line gets a suffix: "started automatically", "fixing, round 1 of 3",
"the chat pushed no fix", "stopped after 3 rounds of fixes". A clear review after fixes reads
"All findings fixed in 1 round". Once newer commits arrive only that is said. Why something
waits or was skipped shows in the note under the button.

Device RPC: GetAutoReview (`{url}` → `AutoReviewStatus`), GetReviewSettings, SetReviewSettings
(a partial change; answers with the new settings).

## Findings

The engine module `crates/engine/src/code_reviews.rs` is the one place that reads
`report.json`. `GetCodeReview` returns `ReviewDetail {run, headline, findings}`
(`crates/protocol/src/code_review.rs`); the raw report never leaves the device. Each
`ReviewFinding` has `id, title, severity, path, side, startLine, endLine, posted`:

- `side` is the file version the lines are in: `old` for the base (`revision: "base"`, the
  diff's left side), `new` for the head.
- `posted` comes from the review the engine handed to GitHub: the IDs in the plan's
  `zuse-finding:` markers, recorded on the run (`postedFindings`) before the plan file is
  deleted. Without that record (runs from older versions, or a complete review whose plan
  was never handed over) Medium-or-worse counts as posted, the reviewer's rule. An
  incomplete review posts nothing.
- The run's `findings` count is the posted count, the number the `Zuse Review` check reports.
- `headline` is the summary's first sentence, at most 120 characters.

Whether a posted finding is resolved comes from the PR's GitHub review threads. The engine
parses each thread's first comment for its marker (`finding_marker`, IDs `[A-Za-z0-9_-]`)
into `ChangeRequestReviewThread.zuseFinding`; clients match on that field, never on comment
text. Triage happens on GitHub (resolve or reply). Opening a finding passes its `side` along
(desktop `OpenFinding`, web `DiffFocus`); the diff views don't use it yet.

## Process and account boundary

The AGPL Zuse application does not link the proprietary review crates. The engine runs
the separately installed `zuse-review` binary (0.3.0+): `ZUSE_REVIEW_EXECUTABLE`, then
`$HOME/.cargo/bin/zuse-review`, then PATH. The setup probe disables the button when it is
missing.

The engine runs `zuse-review pr <url> --publish-plan <file> --format json --account-home
<profile>`. Saved accounts resolve through Zuse's account authority into the same isolated
provider homes chats use; requests carry account IDs, never paths or credentials. Only
subscription backends are accepted. The reviewer reads the PR with the device's `gh` login
and never writes to GitHub in this mode. Model-runtime children never receive GitHub tokens.

## Posting as the Zuse GitHub App

After a complete review the reviewer re-verifies it against the pinned Git objects and
writes the exact GitHub review to the plan file (owner-only; deleted once handed over):
`{version:1, repository, number, head, key, review:{commit_id, event, body, comments},
check:{title, summary, findings}}`. The engine reads it as a typed `ReviewPlan`, checks it
against the contract (a plan that doesn't parse or validate is reported as "the reviewer
didn't hand over a review to post"), records the finding IDs in its comments on the run,
then posts it to Zuse Cloud,
`POST /v1/cloud/github/reviews` (`crates/cloud/src/github/native/reviews.rs`), using the
device's Cloud sign-in.

- **Authority is the user's.** Their scoped GitHub grant must reach the repository through
  the owner's App installation (the same check Git pushes use), and they must have push
  access. Reviewing needs only read access, but having the App speak needs write.
- **Identity is the App's.** Cloud mints an installation token narrowed to that repository
  (pull requests write, plus checks write when granted) and posts the review and check run
  with it, so they appear as Zuse, not as the person.
- **Only Zuse Review shapes are accepted:** `COMMENT` reviews pinned to the PR head, with
  the `zuse-review:<key>` marker in the body and a `zuse-finding:` marker in every comment
  (one comment per finding), bounded sizes, at most 50 comments. Never approvals or change
  requests.
- **Idempotent:** an existing App review with the same key is returned instead of posting
  again. The PR must still be open at the reviewed head.
- **Check run** `Zuse Review`: `success` with no findings, `neutral` with findings (it
  informs, it doesn't block merges). It needs the App's **Checks: write** permission; until
  an installation grants it, the review still posts and the check is skipped.

### The plan contract

`crates/protocol/src/code_review/plan.rs` owns the plan: the serde types (`ReviewPlan`,
`PlanReview`, `PlanComment`, `PlanCheck`, unknown fields rejected), the invariants
(`ReviewPlan::validate`, a typed `PlanError`; Cloud answers any of them with
`invalid_code_review`) and `ReviewPlan::posted_findings`. The marker writers
(`review_marker_tag`, `finding_marker_tag`) sit next to the one parser (`finding_marker`) in
`code_review.rs`. The engine and Cloud both use it.

The reviewer doesn't link Zuse crates (and Zuse doesn't link the reviewer's), so the format
is pinned by a golden example instead: `crates/protocol/tests/fixtures/review-plan-v1.json`
here and a byte-identical twin at `apps/cli/tests/fixtures/review-plan-v1.json` in the
reviewer. Zuse's test validates and round-trips it; the reviewer's test builds a plan from a
fixture report and requires the fixture's exact shape (keys at every level, value types,
markers). A format change updates both files and both sides, or a test fails.

Without a Cloud sign-in or an App installation on the repository, the run still completes
locally (findings and rows work) and says why it wasn't posted.

`crates/engine/src/code_reviews/publish.rs` owns posting: the Cloud sign-in requirement, the
org-scoped `POST` (through `CloudApi::request_unmapped`, which leaves refusals as a typed
`CloudHttpFailure` with status and error code instead of a path-specific sentence), what
each Cloud error code means, the check on the returned link
(`zuse_protocol::github::https_url`, bounded) and the sentence the run shows. A `Publisher`
answers with the review URL or a `NotPosted` reason; `execute` only records it. The runner's own `--post`
(as the `gh` user) remains for command-line use only.

Progress contract on the reviewer's stderr, one event per line:

- `review-stage: fetching|reviewing|verifying|posting`
- `review-step: <short text>` (single line, at most 200 chars, never source code)
- `review-posted: https://github.com/...` (only github.com URLs are accepted)
- `error: <message>` (shown when the run fails)

A review is complete when every candidate finding was either verified or dropped.
Findings the verifier couldn't back with quotes from the source are dropped, not fatal;
near-miss quotes (indentation, a few lines off) are re-anchored to the exact source.
Files left out (too large, binary) are listed in the posted summary and don't block it.

Exit 0: complete, verified and the plan written. Exit 2: incomplete, nothing posted.
Other exits with a complete report mean the review finished but couldn't be prepared to
post; the run is Complete with an error explaining why. A failed App post is reported
the same way.

Device RPC: GetCodeReviewSetup, StartCodeReview, ListCodeReviews, GetCodeReview,
CancelCodeReview. Start takes a client UUID, so a retried start never runs twice. One
run executes at a time (up to eight queued); the 60 newest runs are kept and older
finished ones are pruned. Run metadata and the report JSON live under the engine's
`code-reviews` directory, owner-only.

## Not yet

Starting from the App's `synchronize` webhook (routed to the device that owns the PR, like PR
links) instead of the watch's poll, reviewing pull requests no chat follows, and reconciling
comments across review rounds (threads of fixed findings stay open on GitHub).

## Verification

- `cargo test -p zuse-protocol --lib code_review`: the plan contract (golden fixture valid and
  round-trips, only Zuse Review shapes), marker writers and parser.
- `cargo test -p zuse-cloud --lib reviews`: a plan is reposted as is; an invalid one is
  `invalid_code_review`.
- zuse-review `cargo test -p zuse-review the_plan_has_exactly`: the built plan matches the twin fixture.
- `cargo test -p zuse-engine --lib code_reviews::publish`: each Cloud error code and status as
  its sentence, the returned link check, no request without a sign-in, and the `POST` against
  a local fake Cloud.
- `cargo test -p zuse-engine code_reviews`: progress parsing, plan hand-off to the App publisher, an invalid plan refused, publish failure,
  idempotent start, cancellation and restart recovery, and the typed findings (posted IDs
  from the plan, Low not posted or counted, side, headline, the old-run fallback).
- `cargo test -p zuse-engine --lib pr_watch::auto_review`: the triggers, bounds, skips, rounds
  and restart behavior above, with a fixture reviewer.
- `apps/web-solid/e2e/capture-auto-pr-review.mjs`: settings to a clean pull request in the web
  client. Needs `zuse-cli` built with `--features local-acceptance`, which lets
  `ZUSE_LOCAL_GITHUB_ORIGIN` point GitHub reads at a loopback fixture. The reviewer, agent,
  GitHub and Cloud are fixtures; shipped builds have no such setting.
- Desktop screenshots: `crates/ui/examples/zuse-review-fixture.rs` (real engine seeded with a
  finished run, real PR through `gh`).
- Web: `bun run typecheck`.
